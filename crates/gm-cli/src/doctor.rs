//! `gm doctor`: read-only checks with a concrete next step for each problem.

use crate::App;
use crate::output::{Reply, row, table};
use gm_core::exec::which;
use gm_core::git::{Git, MIN_VERSION, Repo};
use gm_core::journal::{self, Status};
use gm_core::provider::is_enabled;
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
            r.add(
                "warning",
                "plain-text secret",
                format!("the Git configuration has the key {k}"),
                Some("move the value into a credential store with the tool that owns it; gm does not change it"),
            );
        }
    }

    for p in &app.registry.0 {
        let d = p.descriptor();
        if !is_enabled(ctx, d) {
            continue;
        }
        let missing: Vec<&str> = d
            .tools
            .iter()
            .filter(|t| which(t.name).is_none())
            .map(|t| t.name)
            .collect();
        let name = format!("provider {}", d.id);
        if !missing.is_empty() {
            r.add(
                "warning",
                &name,
                format!("not installed: {}", missing.join(", ")),
                Some(d.tools[0].install),
            );
        } else if online {
            match p.check(ctx).await {
                Ok(lines) => r.add("ok", &name, lines.join("; "), None),
                Err(e) => r.failed("warning", &name, &e),
            }
        } else {
            r.add("ok", &name, "ready (use --online to test the connection)", None);
        }
    }

    if let Ok(repo) = Repo::discover(ctx, &app.cwd).await {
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
                r.add("ok", &name, format!("last success {}", s.last_attempt), None)
            }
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
        .filter(|o| matches!(o.status, Status::Running | Status::Interrupted))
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
