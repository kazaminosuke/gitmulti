//! What a provider needs before it works, and how to get it. Reads only.

use crate::ctx::Ctx;
use crate::error::{ErrorCode, GmError};
use crate::exec::{Cmd, which};
use crate::provider::{Capability, Implementation, Provider, Step, StepStatus, Tool, is_enabled};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct ToolState {
    pub name: &'static str,
    pub install: &'static str,
    pub installed: bool,
    /// What the program prints, if it can tell.
    pub version: Option<String>,
    pub minimum: Option<&'static str>,
    pub tested: Option<&'static str>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Setup {
    pub provider: &'static str,
    pub enabled: bool,
    /// Nothing is left to do, as far as this check can see.
    pub ready: bool,
    pub tools: Vec<ToolState>,
    pub steps: Vec<Step>,
}

/// The first number like `1.2.3` in a text.
fn version_in(text: &str) -> Option<&str> {
    text.split(|c: char| !(c.is_ascii_digit() || c == '.'))
        .map(|w| w.trim_matches('.'))
        .find(|w| w.contains('.'))
}

fn numbers(v: &str) -> Vec<u64> {
    v.split('.').map(|p| p.parse().unwrap_or(0)).collect()
}

fn older(a: &str, b: &str) -> bool {
    let (mut a, mut b) = (numbers(a), numbers(b));
    let n = a.len().max(b.len());
    a.resize(n, 0);
    b.resize(n, 0);
    a < b
}

pub async fn tool_state(ctx: &Ctx, t: &Tool) -> ToolState {
    let program = which(t.name);
    let mut version = None;
    if let (Some(p), false) = (&program, t.version_args.is_empty()) {
        let cmd = Cmd::new(p).args(t.version_args).timeout(ctx.timeout());
        if let Ok(out) = cmd.output().await {
            // Some programs print it on standard error.
            version = version_in(&out.text()).or(version_in(&out.stderr)).map(Into::into);
        }
    }
    let known = |v: &'static str| Some(v).filter(|v| !v.is_empty());
    ToolState {
        name: t.name,
        install: t.install,
        installed: program.is_some(),
        version,
        minimum: known(t.minimum),
        tested: known(t.tested),
    }
}

fn tool_step(t: &ToolState) -> Step {
    if !t.installed {
        return Step::todo(t.name, "not installed", format!("install it: {}", t.install));
    }
    match (&t.version, t.minimum, t.tested) {
        (Some(v), Some(min), _) if older(v, min) => Step::todo(
            t.name,
            format!("version {v} is older than {min}, which gm needs"),
            format!("update it: {}", t.install),
        ),
        // A new first number usually means that commands have changed.
        (Some(v), _, Some(tested)) if numbers(v).first() > numbers(tested).first() => Step::note(
            t.name,
            format!("version {v}; gm was tested with {tested}"),
            "if something fails, compare with that version",
        ),
        (Some(v), ..) => Step::ok(t.name, format!("version {v}")),
        (None, ..) => Step::ok(t.name, "installed"),
    }
}

fn failure(name: &str, e: &GmError, fix: &str) -> Step {
    let mut text = e.message.clone();
    if let Some(c) = e.cause.as_ref().and_then(|c| c.lines().find(|l| !l.trim().is_empty())) {
        text = format!("{text}: {c}");
    }
    Step::todo(name, text, e.hint.clone().unwrap_or_else(|| fix.into()))
}

/// How a person gets an account, in the words of the command line.
fn account_fix(p: &dyn Provider) -> String {
    let d = p.descriptor();
    let can = |c| d.feature(c).implementation == Implementation::Implemented;
    match d.token {
        Some(t) => format!("run `gm auth login {}`. Token: {}", d.id, t.help),
        None if can(Capability::IdentityCreate) => {
            format!(
                "run `gm account create {0}`, or `gm account import {0} --from <file>` for an existing one",
                d.id
            )
        }
        None if can(Capability::Login) => format!("run `gm auth login {}`", d.id),
        None => format!("run `gm account import {} --from <file>`", d.id),
    }
}

/// `online` allows questions to the service. Without it nothing leaves this computer.
pub async fn inspect(ctx: &Ctx, p: &dyn Provider, online: bool) -> Setup {
    let d = p.descriptor();
    let enabled = is_enabled(ctx, d);
    let mut steps = vec![];
    if enabled {
        steps.push(Step::ok("enabled", "yes"));
    } else {
        let why = if d.public_only {
            "no, because everything sent there is public and may be permanent"
        } else {
            "no, because it is experimental or was not tested with the service"
        };
        steps.push(Step::todo("enabled", why, format!("run `gm provider enable {}`", d.id)));
    }
    let mut tools = vec![];
    for t in d.tools {
        let state = tool_state(ctx, t).await;
        steps.push(tool_step(&state));
        tools.push(state);
    }
    let usable = tools.iter().all(|t| t.installed);
    let has_accounts = d.feature(Capability::AuthStatus).implementation == Implementation::Implemented;
    if usable && has_accounts {
        if online || p.auth_is_local() {
            steps.push(match p.auth_status(ctx).await {
                Ok(s) if s.authenticated => Step::ok(
                    "account",
                    [s.account, s.detail]
                        .into_iter()
                        .flatten()
                        .collect::<Vec<_>>()
                        .join(", "),
                ),
                Ok(s) => Step::todo(
                    "account",
                    s.detail.unwrap_or_else(|| "not logged in".into()),
                    account_fix(p),
                ),
                Err(e) if e.code == ErrorCode::AuthRequired => failure("account", &e, &account_fix(p)),
                Err(e) => failure("account", &e, "solve this problem first"),
            });
        } else {
            steps.push(Step::note(
                "account",
                "not checked, because that asks the service",
                format!("run `gm provider setup {} --online`", d.id),
            ));
        }
    }
    if usable {
        match p.diagnose(ctx, online).await {
            Ok(more) => steps.extend(more),
            Err(e) => steps.push(failure("settings", &e, "solve this problem first")),
        }
    }
    Setup {
        provider: d.id,
        enabled,
        ready: steps.iter().all(|s| s.status != StepStatus::Todo),
        tools,
        steps,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_found_and_compared() {
        assert_eq!(version_in("rad 1.12.0 (abc1234)"), Some("1.12.0"));
        assert_eq!(version_in("rclone v1.76.1\n- os/version: arch"), Some("1.76.1"));
        assert_eq!(version_in("no number 7"), None);
        assert!(older("1.9.3", "1.68"));
        assert!(!older("1.68.0", "1.68"));
        assert!(!older("2", "1.99.1"));
    }

    #[test]
    fn an_old_program_is_a_problem_and_a_new_one_a_remark() {
        let state = |v: &str| ToolState {
            name: "x",
            install: "somewhere",
            installed: true,
            version: Some(v.into()),
            minimum: Some("1.2"),
            tested: Some("1.4"),
        };
        assert_eq!(tool_step(&state("1.1.9")).status, StepStatus::Todo);
        assert_eq!(tool_step(&state("1.9")).status, StepStatus::Ok);
        assert_eq!(tool_step(&state("2.0")).status, StepStatus::Note);
    }
}
