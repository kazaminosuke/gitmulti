//! Commands that belong to Git. gm adds safe credentials, URL checks and JSON.

use crate::App;
use crate::output::Reply;
use gm_core::error::{ErrorCode, GmError, Result};
use gm_core::git::{Git, classify};
use gm_core::provider::require_enabled;
use gm_core::remote_url::RemoteUrl;
use serde_json::{Value, json};

/// Takes gm's own flags out of arguments that otherwise go to Git.
/// Stops at `--` and leaves the value after a message option alone.
pub fn split_flags(args: &mut Vec<String>, global: &mut crate::args::Global) {
    let mut keep = vec![];
    let mut literal = false;
    let mut value = false;
    for a in args.drain(..) {
        if literal || value {
            value = false;
            keep.push(a);
            continue;
        }
        match a.as_str() {
            "--json" => global.json = true,
            "--non-interactive" => global.non_interactive = true,
            "--dry-run" => global.dry_run = true,
            _ => {
                literal = a == "--";
                value = matches!(
                    a.as_str(),
                    "-m" | "--message" | "-F" | "--file" | "--author" | "--date" | "--trailer" | "--grep" | "-S" | "-G"
                );
                keep.push(a);
            }
        }
    }
    *args = keep;
}

pub async fn run(app: &App, command: &str, mut args: Vec<String>) -> Result<Reply> {
    if args
        .iter()
        .take_while(|a| *a != "--")
        .any(|a| a == "--help" || a == "-h")
    {
        return help(app, command).await;
    }
    let ctx = &app.ctx;
    match command {
        "clone" => check_clone(app, &args)?,
        "remote" => check_remote(app, &args)?,
        _ => {}
    }
    if app.global.dry_run {
        if matches!(command, "add" | "commit" | "fetch" | "pull") {
            args.insert(0, "--dry-run".into());
        } else if !matches!(command, "status" | "log") {
            return Ok(Reply::planned(format!("run git {command} {}", args.join(" "))));
        }
    }
    let git = Git::new(ctx, &app.cwd)?;
    if app.global.json {
        if let Some(reply) = structured(&git, command, &args).await? {
            return Ok(reply);
        }
        let mut full = vec![command.to_owned()];
        full.extend(args);
        let mut cmd = git.delegate(&full).env("LC_ALL", "C").env("GIT_TERMINAL_PROMPT", "0");
        if command == "commit" {
            // An editor would wait for a person.
            cmd = cmd.env("GIT_EDITOR", "false");
        }
        let out = cmd.output().await?;
        let data = json!({ "argv": full, "exit_code": out.code, "stdout": out.text(), "stderr": out.stderr });
        let mut reply = Reply::new(data, "");
        if !out.ok() {
            let text = if out.stderr.is_empty() {
                out.text()
            } else {
                out.stderr.clone()
            };
            let (code, hint) = classify(&text);
            let mut e = GmError::new(code, format!("git {command} failed")).cause(text);
            if let Some(h) = hint {
                e = e.hint(h);
            }
            reply.error = Some(e);
        }
        return Ok(reply);
    }
    let mut full = vec![command.to_owned()];
    full.extend(args);
    let mut cmd = git.delegate(&full);
    if ctx.non_interactive && command == "commit" {
        cmd = cmd.env("GIT_EDITOR", "false");
    }
    let code = cmd.interactive().await?;
    Ok(Reply {
        exit: Some(u8::try_from(code).unwrap_or(1)),
        ..Default::default()
    })
}

async fn help(app: &App, command: &str) -> Result<Reply> {
    let git = Git::new(&app.ctx, &app.cwd)?;
    let out = git.output([command, "-h"]).await?;
    let usage = format!("{}{}", out.text(), out.stderr);
    let text = format!(
        "gm {command} runs git {command} and accepts its options.\n\
         gm's own options: --json, --non-interactive, --dry-run, -C <path>.\n\
         `git help {command}` shows the full manual.\n\n{usage}"
    );
    Ok(Reply::new(
        json!({ "delegates_to": format!("git {command}"), "usage": usage }),
        text,
    ))
}

fn checked_url(app: &App, raw: &str) -> Result<RemoteUrl> {
    let url = RemoteUrl::parse(raw, &app.ctx.config.security.allowed_schemes)?;
    let provider = app.registry.for_url(&url)?;
    require_enabled(&app.ctx, provider.descriptor())?;
    Ok(url)
}

/// Options of `git clone` that take a separate value.
const CLONE_VALUES: &[&str] = &[
    "-o",
    "--origin",
    "-b",
    "--branch",
    "-u",
    "--upload-pack",
    "--reference",
    "--reference-if-able",
    "-c",
    "--config",
    "--depth",
    "--shallow-since",
    "--shallow-exclude",
    "--template",
    "--separate-git-dir",
    "-j",
    "--jobs",
    "--filter",
    "--server-option",
    "--bundle-uri",
    "--ref-format",
    "--revision",
];

fn check_clone(app: &App, args: &[String]) -> Result<()> {
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "-u" || a.starts_with("--upload-pack") {
            return Err(GmError::new(
                ErrorCode::Unsupported,
                "gm does not run a custom upload-pack program",
            ));
        }
        if a == "--" {
            i += 1;
            break;
        }
        if !a.starts_with('-') || a == "-" {
            break;
        }
        i += if CLONE_VALUES.contains(&a) { 2 } else { 1 };
    }
    let Some(raw) = args.get(i) else {
        return Err(GmError::new(ErrorCode::Usage, "gm clone needs a repository URL"));
    };
    let url = checked_url(app, raw)?;
    if url.scheme == gm_core::bundle_remote::SCHEME {
        return Err(
            GmError::new(ErrorCode::Unsupported, "a bundle backup is not a Git remote")
                .hint(format!("run `gm restore --from-remote {raw} --to <directory>`")),
        );
    }
    Ok(())
}

fn check_remote(app: &App, args: &[String]) -> Result<()> {
    let verb = args.iter().find(|a| !a.starts_with('-')).map(String::as_str);
    if !matches!(verb, Some("add" | "set-url")) {
        return Ok(());
    }
    let mut plain = vec![];
    let mut skip = false;
    for a in args {
        if skip {
            skip = false;
        } else if matches!(a.as_str(), "-t" | "-m") {
            skip = true;
        } else if !a.starts_with('-') {
            plain.push(a.as_str());
        }
    }
    // `add <name> <url>`, `set-url <name> <new> [<old>]`
    if let (Some(url), false) = (plain.get(2), args.iter().any(|a| a == "--delete")) {
        checked_url(app, url)?;
    }
    Ok(())
}

async fn structured(git: &Git, command: &str, args: &[String]) -> Result<Option<Reply>> {
    match command {
        "status" if args.is_empty() => {
            let out = git.ok(["status", "--porcelain=v2", "--branch", "-z"]).await?;
            Ok(Some(Reply::new(parse_status(&out), "")))
        }
        "log" if args.iter().all(|a| log_filter(a)) => {
            let mut full: Vec<String> = vec![
                "log".into(),
                "-z".into(),
                "--format=%H%x1f%P%x1f%an%x1f%ae%x1f%aI%x1f%cI%x1f%s%x1f%b".into(),
            ];
            let limited = |a: &String| {
                a.starts_with("-n")
                    || a.starts_with("--max-count")
                    || a.strip_prefix('-').is_some_and(|n| n.parse::<u32>().is_ok())
            };
            if !args.iter().any(limited) {
                full.push("--max-count=50".into());
            }
            full.extend(args.iter().cloned());
            let text = git.ok(full).await?;
            let commits: Vec<Value> = text
                .split('\0')
                .filter(|c| !c.is_empty())
                .map(|c| {
                    let f: Vec<&str> = c.splitn(8, '\u{1f}').collect();
                    let g = |i: usize| f.get(i).copied().unwrap_or("");
                    json!({
                        "commit": g(0), "parents": g(1).split_whitespace().collect::<Vec<_>>(),
                        "author": { "name": g(2), "email": g(3), "date": g(4) },
                        "commit_date": g(5), "subject": g(6), "body": g(7).trim_end(),
                    })
                })
                .collect();
            Ok(Some(Reply::new(json!({ "commits": commits }), "")))
        }
        "branch"
            if args.iter().all(|a| {
                matches!(
                    a.as_str(),
                    "-a" | "--all" | "-r" | "--remotes" | "--list" | "-l" | "-v" | "-vv"
                )
            }) =>
        {
            let remotes = args.iter().any(|a| matches!(a.as_str(), "-r" | "--remotes"));
            let all = args.iter().any(|a| matches!(a.as_str(), "-a" | "--all"));
            let mut full = vec![
                "for-each-ref",
                "--format=%(HEAD)%1f%(refname)%1f%(objectname)%1f%(upstream)%1f%(upstream:track,nobracket)%1f%(contents:subject)",
            ];
            if !remotes || all {
                full.push("refs/heads/");
            }
            if remotes || all {
                full.push("refs/remotes/");
            }
            let list: Vec<Value> = git
                .ok(full)
                .await?
                .lines()
                .map(|l| {
                    let f: Vec<&str> = l.splitn(6, '\u{1f}').collect();
                    let g = |i: usize| f.get(i).copied().unwrap_or("");
                    json!({ "name": g(1).trim_start_matches("refs/heads/").trim_start_matches("refs/remotes/"), "ref": g(1),
                            "commit": g(2), "current": g(0) == "*", "upstream": (!g(3).is_empty()).then(|| g(3)),
                            "tracking": (!g(4).is_empty()).then(|| g(4)), "subject": g(5) })
                })
                .collect();
            Ok(Some(Reply::new(json!({ "branches": list }), "")))
        }
        "remote" if args.iter().all(|a| matches!(a.as_str(), "-v" | "--verbose")) => {
            let mut list = vec![];
            for name in git.ok(["remote"]).await?.lines() {
                let get = |push: bool| {
                    let mut a = vec!["remote", "get-url", "--all"];
                    if push {
                        a.push("--push");
                    }
                    a.extend(["--", name]);
                    git.ok(a)
                };
                let (fetch, push) = (get(false).await?, get(true).await?);
                list.push(
                    json!({ "name": name, "fetch": fetch.lines().next(), "push": push.lines().collect::<Vec<_>>() }),
                );
            }
            Ok(Some(Reply::new(json!({ "remotes": list }), "")))
        }
        _ => Ok(None),
    }
}

/// Log arguments that select commits. Anything that changes the format goes to Git as is.
fn log_filter(a: &str) -> bool {
    !a.starts_with('-')
        || a == "-n"
        || a.strip_prefix("-n")
            .or(a.strip_prefix('-'))
            .is_some_and(|n| n.parse::<u32>().is_ok())
        || [
            "--max-count=",
            "--skip=",
            "--since=",
            "--until=",
            "--after=",
            "--before=",
            "--author=",
            "--grep=",
        ]
        .iter()
        .any(|p| a.starts_with(p))
        || matches!(
            a,
            "--all" | "--no-merges" | "--merges" | "--first-parent" | "--reverse" | "--"
        )
}

fn parse_status(text: &str) -> Value {
    let mut branch = json!({ "head": null, "commit": null, "upstream": null, "ahead": null, "behind": null });
    let mut files = vec![];
    let mut parts = text.split('\0');
    while let Some(l) = parts.next() {
        if let Some(h) = l.strip_prefix("# branch.") {
            match h.split_once(' ') {
                Some(("oid", v)) if v != "(initial)" => branch["commit"] = json!(v),
                Some(("head", v)) => branch["head"] = json!((v != "(detached)").then_some(v)),
                Some(("upstream", v)) => branch["upstream"] = json!(v),
                Some(("ab", v)) => {
                    let mut n = v.split(' ').map(|x| x[1..].parse::<u64>().ok());
                    branch["ahead"] = json!(n.next().flatten());
                    branch["behind"] = json!(n.next().flatten());
                }
                _ => {}
            }
            continue;
        }
        let kind = l.chars().next();
        let entry = match kind {
            Some('1') => l.splitn(9, ' ').collect::<Vec<_>>(),
            Some('2') => l.splitn(10, ' ').collect(),
            Some('u') => l.splitn(11, ' ').collect(),
            Some('?') | Some('!') => l.splitn(2, ' ').collect(),
            _ => continue,
        };
        let path = entry.last().copied().unwrap_or("");
        let state = match kind {
            Some('?') => "untracked",
            Some('!') => "ignored",
            Some('u') => "unmerged",
            Some('2') => "renamed",
            _ => "changed",
        };
        let xy = if matches!(kind, Some('?' | '!')) {
            ""
        } else {
            entry.get(1).copied().unwrap_or("")
        };
        let mut f = json!({ "path": path, "state": state, "index": xy.get(0..1).filter(|c| *c != "."), "worktree": xy.get(1..2).filter(|c| *c != ".") });
        if kind == Some('2') {
            f["original_path"] = json!(parts.next());
        }
        files.push(f);
    }
    json!({ "branch": branch, "clean": files.is_empty(), "files": files })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_with_renames_and_spaces() {
        let text = "# branch.oid abc\0# branch.head main\0# branch.ab +1 -2\x001 .M N... 100644 100644 100644 a a file with space\x002 R. N... 100644 100644 100644 a a R100 new\0old\0? x";
        let v = parse_status(text);
        assert_eq!(v["branch"]["behind"], 2);
        assert_eq!(v["files"][0]["path"], "file with space");
        assert_eq!(v["files"][1]["original_path"], "old");
        assert_eq!(v["files"][2]["state"], "untracked");
    }

    #[test]
    fn gm_flags_leave_messages_alone() {
        let mut g = crate::args::Global {
            json: false,
            non_interactive: false,
            dry_run: false,
            directory: None,
            verbose: 0,
        };
        let mut a: Vec<String> = ["-m", "--json", "--dry-run", "--", "--json"].map(Into::into).into();
        split_flags(&mut a, &mut g);
        assert_eq!(a, ["-m", "--json", "--", "--json"]);
        assert!(g.dry_run && !g.json);
    }
}
