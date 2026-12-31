//! `gm doctor`: read-only checks with a concrete next step for each problem.

use crate::App;
use crate::output::{Reply, row, table};
use gm_core::copies::CopyState;
use gm_core::exec::which;
use gm_core::git::{Git, MIN_VERSION, Repo};
use gm_core::journal::{self, Status};
use gm_core::provider::{StepStatus, is_enabled};
use gm_core::sync::{TargetStatus, load_state};
use gm_core::{ErrorCode, GmError, Result};
use serde::Serialize;
use serde_json::json;

#[derive(Serialize)]
struct Check {
    name: String,
    /// `ok`, `warning` or `error`.
    status: &'static str,
    detail: String,
    hint: Option<String>,
}

#[derive(Default)]
struct Report(Vec<Check>);
impl Report {
    fn add(&mut self, status: &'static str, name: &str, detail: impl Into<String>, hint: Option<&str>) {
        self.0.push(Check {
            name: name.into(),
            status,
            detail: detail.into(),
            hint: hint.map(Into::into),
        });
    }
    fn failed(&mut self, status: &'static str, name: &str, e: &GmError) {
        let detail = match &e.cause {
            Some(c) => format!("{} ({})", e.message, c.lines().next().unwrap_or("")),
            None => e.message.clone(),
        };
        self.add(status, name, detail, e.hint.as_deref());
    }
    fn reply(self) -> Reply {
        let rows: Vec<Vec<String>> = self
            .0
            .iter()
            .flat_map(|c| {
                let mut r = vec![row([c.status, &c.name, &c.detail])];
                r.extend(c.hint.iter().map(|h| row(["", "", &format!("-> {h}")])));
                r
            })
            .collect();
        let errors = self.0.iter().filter(|c| c.status == "error").count();
        let mut reply = Reply::new(json!({ "healthy": errors == 0, "checks": self.0 }), table(&rows));
        if errors > 0 {
            reply.error = Some(
                GmError::new(ErrorCode::DependencyMissing, format!("{errors} check(s) failed"))
                    .hint("see `data.checks`, or the lines marked error"),
            );
        }
        reply
    }
}

pub fn broken_config(e: GmError) -> Reply {
    let mut r = Report::default();
    r.failed("error", "configuration", &e);
    let mut reply = r.reply();
    reply.error = Some(e);
    reply
}

/// Oh My Zsh and similar setups define `gm` as `git merge`. An alias wins over a program on PATH.
fn shell_alias() -> Option<String> {
    let home = std::path::PathBuf::from(std::env::var_os("HOME")?);
    let zdot = std::env::var_os("ZDOTDIR").map_or_else(|| home.clone(), Into::into);
    [
        zdot.join(".zshrc"),
        zdot.join(".zsh_aliases"),
        home.join(".bashrc"),
        home.join(".bash_aliases"),
        home.join(".aliases"),
        home.join(".config/fish/config.fish"),
    ]
    .into_iter()
    .find(|f| std::fs::read_to_string(f).is_ok_and(|t| defines_gm(&t)))
    .map(|f| f.display().to_string())
}

fn defines_gm(setup: &str) -> bool {
    setup.lines().map(str::trim_start).any(|l| {
        let alias = l
            .strip_prefix("alias ")
            .or_else(|| l.strip_prefix("abbr -a "))
            .map(|a| a.trim_start_matches("-g ").trim_start());
        alias.is_some_and(|a| a.starts_with("gm=") || a.starts_with("gm "))
            // The alias comes from the `git` plugin that these lines load.
            || !l.starts_with('#') && (l.contains("oh-my-zsh") || l.contains("cachyos-config.zsh"))
    })
}

/// Git configuration keys that may hold a secret in plain text. Only names are read.
fn suspicious(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    [
        "nsec",
        "password",
        "passwd",
        "secret",
        "token",
        "nbunksec",
        "privatekey",
    ]
    .iter()
    .any(|n| k.rsplit('.').next().is_some_and(|l| l.contains(n)))
}

pub async fn run(app: &App, online: bool) -> Result<Reply> {
    let ctx = &app.ctx;
    let mut r = Report::default();
    let mut git = None;
    match Git::new(ctx, &app.cwd) {
        Ok(g) => {
            let (major, minor, text) = g.version().await?;
            if (major, minor) >= MIN_VERSION {
                r.add("ok", "git", text, None);
            } else {
                r.add(
                    "error",
                    "git",
                    format!("{text} is older than {}.{}", MIN_VERSION.0, MIN_VERSION.1),
                    Some("update Git"),
                );
            }
            git = Some(g);
        }
        Err(e) => r.failed("error", "git", &e),
    }

    let scanners: Vec<&str> = ["gitleaks", "betterleaks"]
        .into_iter()
        .filter(|t| which(t).is_some())
        .collect();
    if scanners.is_empty() {
        r.add(
            "warning",
            "secret scanner",
            "neither gitleaks nor betterleaks is installed; pushes to targets that are not private are refused",
            Some("pacman -S gitleaks"),
        );
    } else {
        r.add("ok", "secret scanner", scanners.join(", "), None);
    }

    match ctx.secrets.available() {
        Ok(()) => r.add("ok", "credential store", "reachable", None),
        Err(e) => r.failed("warning", "credential store", &e),
    }
    if ctx.config.backup.recipients.is_empty() {
        r.add(
            "warning",
            "local backup key",
            "not configured; --purge-sensitive will refuse to run",
            Some("run `gm backup key init`"),
        );
    } else {
        r.add(
            "ok",
            "local backup key",
            format!("{} recipient(s)", ctx.config.backup.recipients.len()),
            None,
        );
    }
    r.add(
        "ok",
        "configuration",
        ctx.paths.global_config().display().to_string(),
        None,
    );

    #[cfg(unix)]
    for (name, dir) in [
        ("config", &ctx.paths.config),
        ("state", &ctx.paths.state),
        ("data", &ctx.paths.data),
        ("cache", &ctx.paths.cache),
    ] {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(m) = dir.metadata()
            && m.permissions().mode() & 0o077 != 0
        {
            r.add(
                "warning",
                "permissions",
                format!("the {name} directory is open to other users"),
                Some(&format!("chmod 700 {}", dir.display())),
            );
        }
    }

    if let Some(first) = which("gm")
        && let (Ok(a), Some(b)) = (
            first.canonicalize(),
            std::env::current_exe().ok().and_then(|p| p.canonicalize().ok()),
        )
        && a != b
        && a.parent() != b.parent()
    {
        r.add(
            "warning",
            "command name",
            format!("`gm` on PATH is another program ({})", first.display()),
            Some("GraphicsMagick also installs `gm`; use the command `gmulti`"),
        );
    }

    if let Some(file) = shell_alias() {
        r.add(
            "warning",
            "command name",
            format!("the shell setup in {file} may define `gm` as an alias of `git merge`"),
            Some("`gm push` would then run `git merge push`; use the command `gmulti`"),
        );
    }

    if let Some(g) = &git {
        let out = g
            .output(["config", "--list", "--name-only", "--show-scope", "-z"])
            .await?;
        let text = out.text();
        let mut parts = text.split('\0');
        let mut keys = std::collections::BTreeSet::new();
        while let (Some(scope), Some(key)) = (parts.next(), parts.next()) {
            if suspicious(key) && !matches!(scope, "command") {
                keys.insert(format!("{key} ({scope})"));
            }
        }
        for k in keys {
            let hint = if k.starts_with("nostr.") {
                "docs/AUTH.md explains how to move the key into the credential store with `ngit account login`, without showing it"
            } else {
                "move the value into a credential store with the tool that owns it; gm does not change it"
            };
            r.add(
                "warning",
                "plain-text secret",
                format!("the Git configuration has the key {k}"),
                Some(hint),
            );
        }
    }

    for p in &app.registry.0 {
        let d = p.descriptor();
        if !is_enabled(ctx, d) {
            continue;
        }
        let name = format!("provider {}", d.id);
        let s = gm_core::setup::inspect(ctx, p.as_ref(), online).await;
        // What is fine fits on one line, and every problem gets its own.
        let fine: Vec<String> = s
            .steps
            .iter()
            .filter(|x| x.status != StepStatus::Todo && x.name != "enabled")
            .map(|x| format!("{}: {}", x.name, x.detail))
            .collect();
        if s.ready {
            let text = if fine.is_empty() {
                "ready".into()
            } else {
                fine.join("; ")
            };
            r.add("ok", &name, text, None);
        }
        for x in s.steps.iter().filter(|x| x.status == StepStatus::Todo) {
            r.add("warning", &name, format!("{}: {}", x.name, x.detail), x.fix.as_deref());
        }
    }

    let repo = Repo::discover(ctx, &app.cwd).await.ok();
    let local = repo.as_ref().and_then(|x| x.config().ok());
    let old = gm_core::retired::leftovers(&ctx.config, local.as_ref());
    if !old.is_empty() {
        let mut what: Vec<String> = [&old.sections, &old.with_token]
            .into_iter()
            .flatten()
            .map(|id| format!("provider {id}"))
            .collect();
        what.extend(old.default_provider.iter().map(|id| format!("default provider {id}")));
        what.extend(old.targets.iter().map(|t| format!("backup {t}")));
        r.add(
            "warning",
            "old settings",
            format!("gm no longer supports what these name: {}", what.join(", ")),
            Some("`gm config migrate` cleans them up; `--dry-run` shows what it would change"),
        );
    }
    if let Some(repo) = repo {
        repository(app, &repo, &mut r).await;
    }
    Ok(r.reply())
}

async fn repository(app: &App, repo: &Repo, r: &mut Report) {
    let ctx = &app.ctx;
    let config = match repo.config() {
        Ok(c) => c,
        Err(e) => return r.failed("error", "repository settings", &e),
    };
    match repo.remote_url(&config.primary).await {
        Ok(_) => r.add("ok", "primary", config.primary.clone(), None),
        Err(e) => r.failed("warning", "primary", &e),
    }
    if config.backups.is_empty() {
        r.add(
            "warning",
            "backups",
            "no backup target is configured",
            Some("`gm backup add <name> <url>`"),
        );
    }
    for b in config.backups.iter().filter(|b| b.enabled) {
        let name = format!("backup {}", b.name);
        match load_state(ctx, repo, &b.name) {
            Ok(Some(s)) if matches!(s.status, TargetStatus::Synced | TargetStatus::UpToDate) => {
                let mut text = format!("last success {}", s.last_attempt);
                if let Some(c) = s.replication.as_ref().filter(|c| c.state == CopyState::Unknown) {
                    text.push_str(&format!("; whether it left this computer is unknown: {}", c.detail));
                }
                r.add("ok", &name, text, None)
            }
            Ok(Some(s)) if s.status == TargetStatus::Deferred => r.add(
                "warning",
                &name,
                format!("not synchronised since the push of {}", s.last_attempt),
                Some("`gm sync` updates it now"),
            ),
            Ok(Some(s)) if s.status == TargetStatus::Waiting => r.add(
                "warning",
                &name,
                format!(
                    "saved on this computer, but not confirmed outside: {}",
                    s.replication.as_ref().map_or("no answer", |r| r.detail.as_str())
                ),
                Some("`gm sync --status` asks again"),
            ),
            Ok(Some(s)) => r.add(
                "warning",
                &name,
                format!(
                    "last attempt {} did not succeed: {}",
                    s.last_attempt,
                    s.error
                        .as_ref()
                        .and_then(|e| e["message"].as_str())
                        .unwrap_or("interrupted")
                ),
                Some("`gm sync --retry-failed`"),
            ),
            Ok(None) => r.add("warning", &name, "never synchronised", Some("`gm sync`")),
            Err(e) => r.failed("warning", &name, &e),
        }
    }
    let unfinished = journal::list(ctx, repo)
        .unwrap_or_default()
        .into_iter()
        .filter(|o| matches!(o.status, Status::Running | Status::Interrupted | Status::Unknown))
        .count();
    if unfinished > 0 {
        r.add(
            "warning",
            "history",
            format!("{unfinished} operation(s) did not finish"),
            Some("`gm history` shows them"),
        );
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_gm_alias_is_noticed() {
        for yes in [
            "alias gm='git merge'",
            "  alias -g gm=x",
            "source $ZSH/oh-my-zsh.sh",
            "alias gm 'git merge'",
        ] {
            assert!(super::defines_gm(yes), "{yes}");
        }
        for no in ["alias gmt='x'", "# source oh-my-zsh.sh", "export PATH=gm"] {
            assert!(!super::defines_gm(no), "{no}");
        }
    }

    #[test]
    fn only_secret_like_keys_are_reported() {
        for k in [
            "nostr.nsec",
            "github.token",
            "sendemail.smtppass.password",
            "x.clientSecret",
        ] {
            assert!(super::suspicious(k), "{k}");
        }
        for k in ["nostr.npub", "user.name", "credential.helper", "remote.secret.url"] {
            assert!(!super::suspicious(k), "{k}");
        }
    }
}
