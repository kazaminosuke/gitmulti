//! Commands that belong to Git. gm adds safe credentials, URL checks and JSON.

use crate::App;
use crate::output::Reply;
use gm_core::error::{ErrorCode, GmError, Result};
use gm_core::git::{Git, classify};
use gm_core::provider::require_enabled;
use gm_core::remote_url::RemoteUrl;
use gm_core::stage::{self, Stage};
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
    let mut used = vec![];
    match command {
        "clone" => used.push(check_clone(app, &args)?),
        "remote" => check_remote(app, &args)?,
        "fetch" | "pull" => check_fetch(app, &args).await?,
        _ => {}
    }
    if app.global.dry_run {
        if matches!(command, "add" | "commit" | "fetch" | "pull") {
            args.insert(0, "--dry-run".into());
        } else if !matches!(command, "status" | "log") {
            return Ok(Reply::planned(format!("run git {command} {}", args.join(" "))));
        }
    }
    let mut git = Git::new(ctx, &app.cwd)?;
    let lfs = LfsTarget::of(command, &args);
    if matches!(command, "fetch" | "pull" | "remote") {
        used = used_remotes(app, &git, command, &args).await?;
    }
    for url in &used {
        app.registry.for_url(url)?.before_read(ctx, url).await?;
    }
    // Storage without a Git server: Git talks to a private copy of what is stored there.
    let mut stages = vec![];
    for url in used.into_iter().filter(stage::is_stored) {
        let objects = match lfs {
            LfsTarget::Here => Some(
                gm_core::git::Repo::discover(ctx, &app.cwd)
                    .await?
                    .common_dir
                    .join("objects"),
            ),
            _ => None,
        };
        let stage = Stage::open(ctx, &git, objects.as_deref(), &url).await?;
        git = stage.redirect(git).with_env("GIT_LFS_SKIP_SMUDGE", "1");
        stages.push(stage);
    }
    let mut reply = execute(app, &git, command, args).await?;
    let done = reply.error.is_none() && reply.exit.is_none_or(|c| c == 0);
    for stage in stages.iter().filter(|_| done) {
        reply.warnings.extend(stage.notes.iter().cloned());
        reply.warnings.extend(finish_lfs(app, stage, &lfs).await?);
    }
    Ok(reply)
}

/// The repository that receives the files of Git LFS.
enum LfsTarget {
    Here,
    Clone(String),
    Nowhere,
}

impl LfsTarget {
    fn of(command: &str, args: &[String]) -> Self {
        match command {
            "fetch" | "pull" => Self::Here,
            "clone" => match parse(&CLONE, args) {
                Ok((_, rest)) => Self::Clone(rest.get(1).cloned().unwrap_or_else(|| {
                    // The same name that Git derives.
                    let url = rest.first().map_or("", |u| u.trim_end_matches('/'));
                    let last = url.rsplit(['/', ':']).next().unwrap_or("");
                    last.strip_suffix(".git").unwrap_or(last).to_owned()
                })),
                Err(_) => Self::Nowhere,
            },
            _ => Self::Nowhere,
        }
    }
}

async fn finish_lfs(app: &App, stage: &Stage, target: &LfsTarget) -> Result<Vec<String>> {
    let dir = match target {
        LfsTarget::Here => app.cwd.clone(),
        LfsTarget::Clone(d) => app.cwd.join(d),
        LfsTarget::Nowhere => return Ok(vec![]),
    };
    let Ok(repo) = gm_core::git::Repo::discover(&app.ctx, &dir).await else {
        return Ok(vec![]);
    };
    let store = gm_core::lfs::store(&repo).await?;
    let mut notes = gm_core::restore::stage_lfs(stage, &repo.git, &store).await?;
    if store.exists()
        && notes.is_empty()
        && repo.git.ok(["rev-parse", "--is-bare-repository"]).await? == "false"
        && !repo.git.output(["lfs", "checkout"]).await?.ok()
    {
        notes.push("the work tree has Git LFS pointers; run `git lfs install` and `git lfs checkout` in it".into());
    }
    Ok(notes)
}

/// The addresses that this command reads.
async fn used_remotes(app: &App, git: &Git, command: &str, args: &[String]) -> Result<Vec<RemoteUrl>> {
    let out = git
        .output(["config", "--null", "--get-regexp", r"^remote\..*\.url$"])
        .await?
        .text();
    let schemes = &app.ctx.config.security.allowed_schemes;
    let parsed = |raw: &str| RemoteUrl::parse(raw, schemes).ok();
    // `main:main` is a refspec and not an address.
    let address = |raw: &str| parsed(raw).filter(|u| stage::is_stored(u) || raw.contains("://"));
    let all: Vec<(String, RemoteUrl)> = out
        .split('\0')
        .filter_map(|e| e.split_once('\n'))
        .filter_map(|(k, v)| {
            let name = k.strip_prefix("remote.")?.strip_suffix(".url")?;
            Some((name.to_owned(), parsed(v)?))
        })
        .collect();
    let mut words: Vec<&str> = args
        .iter()
        .filter(|a| !a.starts_with('-'))
        .map(String::as_str)
        .collect();
    let every = args.iter().any(|a| a == "--all" || a == "--multiple") || words.first() == Some(&"update");
    if command == "remote" {
        if !every && words.first() != Some(&"show") {
            return Ok(vec![]);
        }
        words.remove(0);
    }
    if every {
        return Ok(all.into_iter().map(|(_, u)| u).collect());
    }
    let mut chosen: Vec<RemoteUrl> = words.iter().filter_map(|w| address(w)).collect();
    let named = |n: &str| all.iter().find(|(name, _)| name == n).map(|(_, u)| u.clone());
    chosen.extend(words.iter().filter_map(|w| named(w)));
    if words.is_empty() {
        let head = git.output(["symbolic-ref", "--quiet", "--short", "HEAD"]).await?.text();
        let remote = git.config_get(&format!("branch.{}.remote", head.trim())).await?;
        chosen.extend(named(remote.as_deref().unwrap_or("origin")));
    }
    for url in &chosen {
        checked_url(app, url.as_str())?;
    }
    Ok(chosen)
}

async fn execute(app: &App, git: &Git, command: &str, args: Vec<String>) -> Result<Reply> {
    let ctx = &app.ctx;
    if app.global.json {
        if let Some(reply) = structured(git, command, &args).await? {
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

/// What gm must know about the options of a Git command to find the URL in its arguments.
struct Syntax {
    /// Short options with a value.
    short: &'static str,
    /// Long options with a value.
    long: &'static [&'static str],
    /// Long options without a value, or with an optional one after `=`.
    flags: &'static [&'static str],
}

const CLONE: Syntax = Syntax {
    short: "obucj",
    long: &[
        "origin",
        "branch",
        "upload-pack",
        "reference",
        "reference-if-able",
        "config",
        "depth",
        "shallow-since",
        "shallow-exclude",
        "template",
        "separate-git-dir",
        "jobs",
        "filter",
        "server-option",
        "bundle-uri",
        "ref-format",
        "revision",
    ],
    flags: &[
        "verbose",
        "quiet",
        "progress",
        "checkout",
        "bare",
        "mirror",
        "local",
        "hardlinks",
        "shared",
        "recursive",
        "recurse-submodules",
        "single-branch",
        "tags",
        "shallow-submodules",
        "remote-submodules",
        "dissociate",
        "reject-shallow",
        "sparse",
        "also-filter-submodules",
        "ipv4",
        "ipv6",
    ],
};

type Options = Vec<(String, Option<String>)>;

/// Splits arguments into options and other arguments, in the same way as Git.
fn parse(syntax: &Syntax, args: &[String]) -> Result<(Options, Vec<String>)> {
    let (mut options, mut rest) = (vec![], vec![]);
    let mut args = args.iter();
    while let Some(a) = args.next() {
        if a == "--" {
            rest.extend(args.cloned());
            break;
        }
        if let Some(long) = a.strip_prefix("--") {
            let (name, value) = match long.split_once('=') {
                Some((n, v)) => (n, Some(v.to_owned())),
                None => (long, None),
            };
            let plain = name.strip_prefix("no-").unwrap_or(name);
            if syntax.long.contains(&name) {
                let value = value.or_else(|| args.next().cloned());
                options.push((name.to_owned(), value));
            } else if syntax.flags.contains(&plain) || syntax.long.contains(&plain) {
                options.push((name.to_owned(), value));
            } else {
                // Git accepts shortened names, which could hide an option that gm checks.
                return Err(
                    GmError::new(ErrorCode::Usage, format!("gm does not know the option --{name}"))
                        .hint("write the option in full, or run git itself"),
                );
            }
        } else if a.len() > 1 && a.starts_with('-') {
            let letters = &a[1..];
            for (i, c) in letters.char_indices() {
                if !syntax.short.contains(c) {
                    options.push((c.to_string(), None));
                    continue;
                }
                let attached = &letters[i + c.len_utf8()..];
                let value = if attached.is_empty() {
                    args.next().cloned()
                } else {
                    Some(attached.to_owned())
                };
                options.push((c.to_string(), value));
                break;
            }
        } else {
            rest.push(a.clone());
        }
    }
    Ok((options, rest))
}

fn no_custom_program(what: &str) -> GmError {
    GmError::new(ErrorCode::Unsupported, format!("gm does not run {what}")).hint("if you trust it, run git itself")
}

/// Settings that `git clone -c` may set. Many others name a program that Git would run.
fn harmless_setting(entry: &str) -> bool {
    let key = entry.split('=').next().unwrap_or("").to_ascii_lowercase();
    const SECTIONS: &[&str] = &[
        "user", "branch", "fetch", "pull", "push", "gc", "pack", "index", "feature", "checkout", "advice", "rebase",
        "merge", "color", "column", "status", "log",
    ];
    const KEYS: &[&str] = &[
        "core.autocrlf",
        "core.eol",
        "core.safecrlf",
        "core.symlinks",
        "core.filemode",
        "core.ignorecase",
        "core.longpaths",
        "core.sparsecheckout",
        "core.sparsecheckoutcone",
        "core.compression",
        "core.precomposeunicode",
        "core.quotepath",
        "commit.gpgsign",
        "tag.gpgsign",
        "http.postbuffer",
        "http.version",
        "http.lowspeedlimit",
        "http.lowspeedtime",
        "submodule.recurse",
    ];
    // `merge.<driver>.driver` is a program.
    let parts = key.split('.').count();
    KEYS.contains(&key.as_str())
        || key
            .split_once('.')
            .is_some_and(|(s, _)| SECTIONS.contains(&s) && (parts == 2 || s == "branch"))
}

/// Returns the address when it is file storage.
fn check_clone(app: &App, args: &[String]) -> Result<RemoteUrl> {
    let (options, rest) = parse(&CLONE, args)?;
    for (name, value) in &options {
        let value = value.as_deref().unwrap_or("");
        match name.as_str() {
            "u" | "upload-pack" => return Err(no_custom_program("a custom upload-pack program")),
            "c" | "config" if !harmless_setting(value) => {
                return Err(GmError::new(
                    ErrorCode::Unsupported,
                    "gm does not pass this setting to a clone, because it could run a program or weaken a check",
                )
                .target(value.split('=').next().unwrap_or(""))
                .hint("set it with `git config` after the clone"));
            }
            "template" if !value.is_empty() => {
                return Err(no_custom_program("hooks from a template directory"));
            }
            "bundle-uri" => {
                checked_url(app, value)?;
            }
            _ => {}
        }
    }
    let Some(raw) = rest.first() else {
        return Err(GmError::new(ErrorCode::Usage, "gm clone needs a repository URL"));
    };
    checked_url(app, raw)
}

/// Options of `git fetch` and `git pull` that take a separate value.
const FETCH_VALUES: &[&str] = &[
    "--depth",
    "--deepen",
    "--shallow-since",
    "--shallow-exclude",
    "--jobs",
    "-j",
    "--refmap",
    "--server-option",
    "-o",
    "--negotiation-tip",
    "--filter",
    "--strategy",
    "-s",
    "--strategy-option",
    "-X",
    "--cleanup",
];

/// A fetch may name a URL instead of a remote.
async fn check_fetch(app: &App, args: &[String]) -> Result<()> {
    let mut plain = vec![];
    let mut options = true;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        i += 1;
        if options && a == "--" {
            options = false;
        } else if options && a.starts_with("--upl") {
            return Err(no_custom_program("a custom upload-pack program"));
        } else if options && a.len() > 1 && a.starts_with('-') {
            i += usize::from(FETCH_VALUES.contains(&a));
        } else {
            plain.push(a);
        }
    }
    let Some(first) = plain.first() else { return Ok(()) };
    let git = Git::new(&app.ctx, &app.cwd)?;
    let remotes = git.output(["remote"]).await?.text();
    // A plain word is a remote, a group of remotes or a directory below this one.
    if remotes.lines().any(|r| r == *first) || !first.contains(['/', ':']) {
        return Ok(());
    }
    checked_url(app, first).map(drop)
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
    fn clone_options_are_read_like_git_reads_them() {
        let read = |args: &[&str]| parse(&CLONE, &args.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>());
        let has = |args: &[&str], name: &str, value: &str| {
            read(args)
                .unwrap()
                .0
                .contains(&(name.to_owned(), Some(value.to_owned())))
        };
        assert!(has(&["-qutouch x", "url"], "u", "touch x"));
        assert!(has(&["-u", "prog", "url"], "u", "prog"));
        assert!(has(&["url", "--upload-pack=prog"], "upload-pack", "prog"));
        assert!(has(&["-ccore.sshCommand=x", "url"], "c", "core.sshCommand=x"));
        assert!(read(&["--upload-p=prog", "url"]).is_err());
        assert_eq!(
            read(&["--depth", "1", "-b", "main", "url", "dir"]).unwrap().1,
            ["url", "dir"]
        );
        assert_eq!(read(&["--no-tags", "--", "-odd"]).unwrap().1, ["-odd"]);
    }

    #[test]
    fn only_harmless_settings_reach_a_clone() {
        for ok in ["core.autocrlf=input", "user.name=x", "branch.main.rebase=true"] {
            assert!(harmless_setting(ok), "{ok}");
        }
        for bad in [
            "core.sshCommand=x",
            "Core.SSHCommand=x",
            "credential.helper=!x",
            "remote.origin.uploadpack=x",
            "merge.ours.driver=x",
            "filter.lfs.smudge=x",
            "protocol.ext.allow=always",
            "",
        ] {
            assert!(!harmless_setting(bad), "{bad}");
        }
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
