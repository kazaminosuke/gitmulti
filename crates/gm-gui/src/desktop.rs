//! What the window asks the desktop for: its colours, a directory, a browser and a terminal.

use crate::theme::Desktop;
use gm_core::exec::{Cmd, which};
use gm_core::{ErrorCode, GmError, Result};
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";

/// What the desktop says about its colours, as far as it does.
pub fn colours() -> Desktop {
    let read = |key: &str| -> Option<OwnedValue> {
        let bus = Connection::session().ok()?;
        let settings = Proxy::new(&bus, PORTAL, PORTAL_PATH, "org.freedesktop.portal.Settings").ok()?;
        settings.call("ReadOne", &("org.freedesktop.appearance", key)).ok()
    };
    Desktop {
        dark: match read("color-scheme").and_then(|v| u32::try_from(v).ok()) {
            Some(1) => Some(true),
            Some(2) => Some(false),
            _ => None,
        },
        accent: read("accent-color")
            .and_then(|v| <(f64, f64, f64)>::try_from(v).ok())
            .and_then(accent),
    }
}

/// Values outside of 0 to 1 mean that no colour is set.
fn accent((r, g, b): (f64, f64, f64)) -> Option<u32> {
    let all = [r, g, b];
    all.iter()
        .all(|v| (0.0..=1.0).contains(v))
        .then(|| all.iter().fold(0, |sum, v| sum << 8 | (v * 255.0).round() as u32))
}

/// Hyprland can make every window transparent, which mixes the wallpaper into the colours. Returns
/// how opaque it makes windows with and without the focus, if it does so at all.
pub async fn hyprland_opacity() -> Option<(f32, f32)> {
    std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")?;
    let hyprctl = which("hyprctl")?;
    let read = async |option: &str| -> Option<f32> {
        let out = Cmd::new(&hyprctl)
            .args(["-j", "getoption", option])
            .output()
            .await
            .ok()?;
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
        Some(v["float"].as_f64()? as f32)
    };
    let both = (
        read("decoration:active_opacity").await?,
        read("decoration:inactive_opacity").await?,
    );
    (both.0 < 1.0 || both.1 < 1.0).then_some(both)
}

/// The rule that keeps only this window opaque. Hyprland 0.57.2 accepted it with `--verify-config`.
/// Its older kind of configuration has another syntax, which is not guessed here.
pub fn hyprland_rule(config: &Path) -> Option<&'static str> {
    config
        .join("hypr/hyprland.lua")
        .exists()
        .then_some(r#"hl.window_rule({ match = { class = "^(gmulti-gui)$" }, opacity = "1.0 override" })"#)
}

/// Lets the user choose with the dialog of the desktop. `None`: nothing was chosen.
pub fn choose(title: &str, directory: bool) -> Result<Option<PathBuf>> {
    let failed = |e: zbus::Error| {
        GmError::new(ErrorCode::ExternalToolFailed, "the desktop has no file dialog")
            .cause(e)
            .hint("type the path instead, or install a portal such as xdg-desktop-portal-gtk")
    };
    let bus = Connection::session().map_err(failed)?;
    let dialog = Proxy::new(&bus, PORTAL, PORTAL_PATH, "org.freedesktop.portal.FileChooser").map_err(failed)?;
    // The answer can come before the call returns, so the listener has to exist first.
    let token = format!("gmulti{}", gm_core::paths::random_hex(8)?);
    let me = bus
        .unique_name()
        .map(|n| n.trim_start_matches(':').replace('.', "_"))
        .unwrap_or_default();
    let path = format!("{PORTAL_PATH}/request/{me}/{token}");
    let request = Proxy::new(&bus, PORTAL, path, "org.freedesktop.portal.Request").map_err(failed)?;
    let mut answers = request.receive_signal("Response").map_err(failed)?;
    let options = HashMap::from([
        ("handle_token", Value::from(token.as_str())),
        ("directory", Value::from(directory)),
    ]);
    let _: OwnedObjectPath = dialog.call("OpenFile", &("", title, options)).map_err(failed)?;
    let Some(answer) = answers.next() else {
        return Ok(None);
    };
    let (code, mut results): (u32, HashMap<String, OwnedValue>) = answer.body().deserialize().map_err(failed)?;
    if code != 0 {
        return Ok(None);
    }
    let uris: Vec<String> = results
        .remove("uris")
        .and_then(|v| v.try_into().ok())
        .unwrap_or_default();
    Ok(uris.first().and_then(|u| from_uri(u)))
}

/// The path of a `file://` address.
fn from_uri(uri: &str) -> Option<PathBuf> {
    let text = uri.strip_prefix("file://")?.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < text.len() {
        if text[i] == b'%' {
            let hex = std::str::from_utf8(text.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(text[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok().map(PathBuf::from)
}

/// Opens a page of a service in the user's browser.
pub async fn browse(url: &str) -> Result<()> {
    if !url.starts_with("https://") {
        return Err(GmError::new(ErrorCode::InvalidUrl, "this is no web page"));
    }
    let open = gm_core::exec::require("xdg-open", "the package xdg-utils of your system")?;
    let out = Cmd::new(open).arg(url).output().await?;
    if out.ok() {
        return Ok(());
    }
    Err(GmError::new(ErrorCode::ExternalToolFailed, "the browser did not start")
        .cause(out.stderr)
        .hint(format!("open {url} by hand")))
}

/// A desktop starts programs without the PATH of the shell, so the usual places of official programs
/// are missing. Returns nothing when `path` already has all that exist.
pub fn complete_path(path: &OsStr, home: &Path) -> Option<OsString> {
    let mut all: Vec<PathBuf> = std::env::split_paths(path).collect();
    let before = all.len();
    for d in [".local/bin", ".cargo/bin", ".radicle/bin"].map(|d| home.join(d)) {
        if d.is_dir() && !all.contains(&d) {
            all.push(d);
        }
    }
    (all.len() > before).then(|| std::env::join_paths(all).ok()).flatten()
}

/// Terminal programs, and what stands before the command that they run.
const TERMINALS: &[(&str, &[&str])] = &[
    ("xdg-terminal-exec", &[]),
    ("foot", &[]),
    ("kitty", &[]),
    ("ghostty", &["-e"]),
    ("alacritty", &["-e"]),
    ("wezterm", &["start", "--always-new-process", "--"]),
    ("konsole", &["-e"]),
    ("gnome-terminal", &["--wait", "--"]),
    ("xfce4-terminal", &["--disable-server", "-x"]),
    ("xterm", &["-e"]),
];

/// Runs an official program where a person can answer its questions, and waits for its end.
pub async fn in_terminal(cmd: Cmd) -> Result<()> {
    let own = std::env::var("TERMINAL").ok();
    let known = |name: &str| TERMINALS.iter().find(|(n, _)| *n == name);
    let chosen = own.as_deref().and_then(known).into_iter().chain(TERMINALS);
    let Some((terminal, before)) = chosen.filter_map(|(n, a)| Some((which(n)?, a))).next() else {
        return Err(
            GmError::new(ErrorCode::DependencyMissing, "no terminal program was found")
                .hint(format!("run `{}` in a terminal, then check again", cmd.display())),
        );
    };
    match cmd.inside(terminal, before).interactive().await? {
        0 => Ok(()),
        code => Err(GmError::new(
            ErrorCode::ExternalToolFailed,
            format!("the official program ended with code {code}"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_path_gets_only_directories_that_exist() {
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(home.path().join(".radicle/bin")).unwrap();
        let path = complete_path(OsStr::new("/usr/bin"), home.path()).unwrap();
        let rad = home.path().join(".radicle/bin");
        assert_eq!(path, OsString::from(format!("/usr/bin:{}", rad.display())));
        assert_eq!(complete_path(&path, home.path()), None);
    }

    #[test]
    fn an_accent_colour_may_be_missing() {
        assert_eq!(accent((1.0, 0.5, 0.0)), Some(0xff8000));
        assert_eq!(accent((-1.0, -1.0, -1.0)), None);
        assert_eq!(accent((0.0, 2.0, 0.0)), None);
    }

    #[test]
    fn a_chosen_path_may_have_any_character() {
        assert_eq!(
            from_uri("file:///home/a%20b/%E8%A8%AD%E8%A8%88"),
            Some("/home/a b/設計".into())
        );
        for bad in ["https://x", "file:///a%", "file:///a%zz", "file:///%ff"] {
            assert_eq!(from_uri(bad), None);
        }
    }
}
