//! Hosting services and storage backends known to gm.
//!
//! Every descriptor says for each feature whether gm has it, and separately how it was tested.

mod freenet;
mod generic;
mod github;
mod iris;
mod keybase;
mod nostr;
mod radicle;
pub mod rclone;
mod rest;
mod smolforge;
mod storage;
mod tangled;
mod twigpine;

use gm_core::config::Visibility;
use gm_core::copies::{CopyState, ReadBack, Replication};
use gm_core::exec::{Cmd, Output, require};
use gm_core::provider::*;
use gm_core::remote_url::RemoteUrl;
use gm_core::secretstore::Secret;
use gm_core::{Ctx, ErrorCode, GmError, Result};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub fn registry() -> Registry {
    let mut all: Vec<Arc<dyn gm_core::provider::Provider>> = vec![Arc::new(github::GitHub)];
    all.extend(rest::all());
    all.push(Arc::new(smolforge::SmolForge));
    all.push(Arc::new(tangled::Tangled));
    all.push(Arc::new(nostr::Nostr));
    all.push(Arc::new(radicle::Radicle));
    all.push(Arc::new(twigpine::Twigpine));
    all.push(Arc::new(iris::Iris));
    all.push(Arc::new(freenet::Freenet));
    all.push(Arc::new(keybase::Keybase));
    all.extend(storage::all());
    all.push(Arc::new(generic::GitFlow));
    all.push(Arc::new(generic::Generic));
    Registry(all)
}

/// Things that were considered and are deliberately not providers.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct NotIncluded {
    pub name: &'static str,
    pub reason: &'static str,
}

pub const NOT_INCLUDED: &[NotIncluded] = &[
    NotIncluded {
        name: "gittr",
        reason: "uses the same Nostr protocol (NIP-34 and GRASP) as ngit; use the `nostr` provider",
    },
    NotIncluded {
        name: "gnostr-git-helpers",
        reason: "no maintained upstream repository was found; Nostr repositories are covered by the `nostr` provider",
    },
    NotIncluded {
        name: "git-remote-gcrypt, -annex, -object-store, -pqcrypt, -restic",
        reason: "encrypted storage is unified in the `rclone` provider. An installed helper can still be used through `generic` after adding its scheme to security.allowed_schemes",
    },
    NotIncluded {
        name: "Codeberg, ForkMesh, Protocol.Land, Entire",
        reason: "outside the scope of gm; a plain Git URL still works through `generic`",
    },
];

/// Where nobody publishes a fixed limit.
const NO_LIMITS: Limits = Limits {
    max_push_bytes: None,
    max_object_bytes: None,
    max_repo_bytes: None,
    note: "no fixed limit is documented",
};
const fn limits(note: &'static str) -> Limits {
    Limits { note, ..NO_LIMITS }
}

const SERVER_ACCOUNT: Feature = Feature::impossible(
    "the service keeps the account; it has no private key that could be created, moved or exported",
);
const KEY_IS_ACCOUNT: Feature = Feature::impossible(
    "there is no session to end: the key is the identity, and removing it would destroy the account",
);
const NO_LFS: Feature = Feature::impossible(
    "Git LFS needs an HTTPS, SSH or file server next to the repository, and this network carries only Git objects",
);
const PUBLIC_ONLY: Feature =
    Feature::impossible("everything on this network can be read by anyone, and it has no access control");

/// The command for one of the provider's own programs.
fn program(ctx: &Ctx, d: &'static Descriptor, name: &str) -> Result<Cmd> {
    let install = d.tools.iter().find(|t| t.name == name).map_or("", |t| t.install);
    Ok(Cmd::new(require(name, install)?).timeout(ctx.timeout()))
}

/// Runs the first program of the provider. The caller decides what an unsuccessful exit means.
async fn tool(ctx: &Ctx, d: &'static Descriptor, args: &[&str]) -> Result<Output> {
    tool_cmd(ctx, d)?.args(args).output().await
}

fn tool_cmd(ctx: &Ctx, d: &'static Descriptor) -> Result<Cmd> {
    let cmd = program(ctx, d, d.tools.first().expect("tool providers name their tool").name)?;
    Ok(if d.id == "github" {
        // The user's variables could send the request to another server or repository.
        cmd.env("GH_HOST", "github.com").env_remove("GH_REPO")
    } else {
        cmd
    })
}

/// Runs a command that has to succeed.
async fn done(d: &'static Descriptor, what: &str, cmd: Cmd) -> Result<Output> {
    let out = cmd.output().await?;
    if out.ok() {
        Ok(out)
    } else {
        Err(tool_error(d, what, &out))
    }
}

fn tool_error(d: &Descriptor, what: &str, out: &Output) -> GmError {
    let stderr = if out.stderr.trim().is_empty() {
        out.text()
    } else {
        out.stderr.clone()
    };
    failure(d, what, stderr)
}

fn failure(d: &Descriptor, what: &str, stderr: String) -> GmError {
    let lower = stderr.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|n| lower.contains(n));
    let locked = gm_core::git::key_is_locked(&stderr);
    let wrong_phrase = has(&["invalid passphrase"]);
    let code = if wrong_phrase {
        ErrorCode::AuthFailed
    } else if locked {
        ErrorCode::AuthRequired
    } else if gm_core::http::out_of_reach(&stderr) || has(&["timed out", "must be running"]) {
        // First, because a tool that reaches nobody often also says that it is not logged in.
        ErrorCode::Network
    } else if has(&[
        "not logged in",
        "unauthorized",
        "http 401",
        "bad credentials",
        "authentication",
        "profile not found",
        "no identity",
        "no default identity",
    ]) {
        ErrorCode::AuthRequired
    } else if has(&["already exists", "refusing to overwrite"]) {
        ErrorCode::Rejected
    } else if has(&["not found", "does not exist"]) {
        ErrorCode::NotFound
    } else {
        ErrorCode::ExternalToolFailed
    };
    let e = GmError::new(code, format!("{} could not {what}", d.name))
        .cause(stderr)
        .target(d.id);
    match code {
        ErrorCode::AuthFailed if wrong_phrase => e.hint("the passphrase is wrong; nothing was changed, so try again"),
        ErrorCode::AuthRequired if locked => e.hint(gm_core::git::KEY_LOCKED),
        ErrorCode::AuthRequired => e.hint(format!("`gm provider setup {}` shows what is missing", d.id)),
        // Many of these tools talk to a program on the same computer.
        ErrorCode::Network => e.hint(format!(
            "the network, the service or its local node did not answer, which says nothing about your account; `gm provider setup {}` shows more",
            d.id
        )),
        _ => e,
    }
}

fn unknown_format(d: &Descriptor) -> GmError {
    GmError::new(
        ErrorCode::ExternalToolFailed,
        format!("{} printed an unknown format", d.name),
    )
    .target(d.id)
    .hint(format!(
        "compare the installed version with the tested one in `gm provider setup {}`",
        d.id
    ))
}

fn tool_json(d: &Descriptor, out: &Output) -> Result<serde_json::Value> {
    serde_json::from_slice(&out.stdout).map_err(|_| unknown_format(d))
}

fn identity(id: impl Into<String>, label: Option<String>, active: bool) -> Identity {
    Identity {
        id: id.into(),
        label,
        active,
    }
}

/// The login state of a network where a key is the account.
fn key_status(d: &Descriptor, ids: &[Identity]) -> AuthStatus {
    let active = ids.iter().find(|i| i.active);
    AuthStatus {
        authenticated: active.is_some(),
        account: active.map(|i| i.id.clone()),
        managed_by: d.tools[0].name.into(),
        detail: match active {
            Some(i) => i.label.clone(),
            None if ids.is_empty() => Some("there is no identity yet".into()),
            None => Some("identities exist, but none is active".into()),
        },
    }
}

/// For services whose Git server wants the user name together with the token.
fn need_account(ctx: &Ctx, d: &Descriptor) -> Result<()> {
    if ctx.account(d.id) != "default" {
        return Ok(());
    }
    Err(GmError::new(ErrorCode::Usage, "Git over HTTPS needs your user name")
        .target(d.id)
        .hint(format!(
            "pass --account <user name>. Token: {}",
            d.token.map_or("", |t| t.help)
        )))
}

fn refuse_token(d: &Descriptor, token: Option<&Secret>) -> Result<()> {
    match token {
        None => Ok(()),
        Some(_) => Err(GmError::new(
            ErrorCode::Usage,
            format!("{} does not use a token through gm", d.name),
        )),
    }
}

fn need_name(new: &NewIdentity) -> Result<&str> {
    let n = new.name.as_str();
    if n.is_empty() || n.starts_with('-') || n.contains(char::is_control) {
        return Err(
            GmError::new(ErrorCode::Usage, "this needs a valid name for the identity")
                .hint("pass --name <name>; on public networks everyone can read it"),
        );
    }
    Ok(n)
}

fn export_command(d: &Descriptor) -> String {
    format!("gm account export {} --to <file> --confirm-secret-export", d.id)
}

/// The start of a key file. Never the whole file in a message: it is a secret.
fn key_file(from: &Path, what: &str, good: impl Fn(&[u8]) -> bool) -> Result<()> {
    let content = std::fs::read(from).map_err(|e| {
        GmError::new(ErrorCode::NotFound, "cannot read the file")
            .cause(e)
            .target(from.display().to_string())
    })?;
    if good(&content) {
        return Ok(());
    }
    Err(GmError::new(ErrorCode::Usage, format!("this is not {what}"))
        .target(from.display().to_string())
        .hint("use the file that `gm account export` or the official tool wrote"))
}

fn has_nsec(content: &[u8]) -> bool {
    String::from_utf8_lossy(content)
        .split_whitespace()
        .any(|w| w.len() == 63 && w.starts_with("nsec1") && w.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// A new identity must never replace one, whatever the official tool would do.
fn refuse_second(d: &Descriptor, ids: &[Identity]) -> Result<()> {
    match ids.first() {
        None => Ok(()),
        Some(i) => Err(GmError::new(
            ErrorCode::Rejected,
            format!(
                "{} already has an identity on this computer, and holds only one",
                d.name
            ),
        )
        .target(&i.id)
        .hint(format!("it was not changed; `{}` saves it", export_command(d)))),
    }
}

fn need_public(d: &Descriptor, r: &CreateRepo) -> Result<()> {
    if r.visibility == Visibility::Public {
        return Ok(());
    }
    Err(GmError::new(
        ErrorCode::VisibilityPolicy,
        format!("{} can only hold public repositories", d.name),
    )
    .hint("pass --public if everything in the repository may be published permanently"))
}

/// Whether the new repository is private. For services that know only these two kinds.
fn is_private(d: &Descriptor, r: &CreateRepo) -> Result<bool> {
    match r.visibility {
        Visibility::Public => Ok(false),
        Visibility::Private => Ok(true),
        v => Err(GmError::new(
            ErrorCode::Unsupported,
            format!("{} has no repositories of the kind `{}`", d.name, v.as_str()),
        )
        .hint("use --private or --public")),
    }
}

fn need_dir(d: &Descriptor, r: &CreateRepo) -> Result<std::path::PathBuf> {
    r.repo_dir.clone().ok_or_else(|| {
        GmError::new(
            ErrorCode::NotARepository,
            format!("{} creates a repository from a local one", d.name),
        )
        .hint("run this inside a Git repository that has a commit")
    })
}

fn repo(name: impl Into<String>, clone_url: Option<String>, visibility: Visibility) -> RepoInfo {
    RepoInfo {
        name: name.into(),
        clone_url,
        web_url: None,
        visibility,
        default_branch: None,
        size_bytes: None,
    }
}

fn no_such_repo(d: &Descriptor, name: &str) -> GmError {
    GmError::new(ErrorCode::NotFound, format!("{} has no such repository", d.name)).target(name)
}

/// Writes a secret to a file that nobody else can read, and never over another one.
fn write_secret(to: &Path, content: &[u8]) -> Result<()> {
    let mut file = gm_core::fsutil::create_private(to)?;
    std::io::Write::write_all(&mut file, content)?;
    file.sync_all()?;
    Ok(())
}

fn home() -> Result<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| GmError::new(ErrorCode::InvalidConfig, "HOME is not set"))
}

/// What Git itself can say about a repository on any server.
async fn git_info(ctx: &Ctx, d: &'static Descriptor, url: &RemoteUrl) -> Result<RepoInfo> {
    let (_work, git) = gm_core::git::Git::scratch(ctx).await?;
    let out = git
        .output(["ls-remote", "--symref", "--", url.as_str(), "HEAD"])
        .await?;
    if !out.ok() {
        return Err(gm_core::git::git_error("git ls-remote", &out.stderr).target(d.id));
    }
    let mut info = repo(
        url.path.clone(),
        Some(url.as_str().into()),
        if d.public_only {
            Visibility::Public
        } else {
            anonymous_visibility(ctx, url).await?
        },
    );
    info.default_branch = out
        .text()
        .lines()
        .find_map(|l| l.strip_prefix("ref: refs/heads/")?.split_once('\t'))
        .map(|(b, _)| b.to_owned());
    Ok(info)
}

/// Names go to other programs and into URLs.
fn check_repo_name(name: &str) -> Result<(Option<&str>, &str)> {
    let ok = !name.is_empty()
        && name.split('/').all(|p| {
            !p.is_empty()
                && !p.starts_with(['-', '.'])
                && p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        });
    if !ok {
        return Err(GmError::new(ErrorCode::Usage, "invalid repository name")
            .target(name)
            .hint("use NAME or OWNER/NAME with letters, digits, '-', '_' and '.'"));
    }
    Ok(match name.rsplit_once('/') {
        Some((o, n)) => (Some(o), n),
        None => (None, name),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Printed by `rad init` 1.12.0. The warning alone looks like a network failure.
    #[test]
    fn a_locked_key_is_no_network_failure() {
        let warning = "! Warning: Failed to connect to ssh-agent: Unable to read environment variable 'SSH_AUTH_SOCK': environment variable not found. Falling back to passphrase prompt.";
        let error = "\u{2717} Error: A passphrase is required to read your Radicle key. Unable to continue.";
        assert!(gm_core::http::out_of_reach(warning));
        let all = registry();
        let d = all
            .0
            .iter()
            .map(|p| p.descriptor())
            .find(|d| d.id == "radicle")
            .unwrap();
        let e = failure(d, "create the repository", format!("{warning}\n{error}"));
        assert_eq!(e.code, ErrorCode::AuthRequired);
        assert!(e.hint.unwrap().contains("auth login radicle"));
    }

    #[test]
    fn descriptors_are_consistent() {
        let r = registry();
        let mut ids = std::collections::BTreeSet::new();
        for p in &r.0 {
            let d = p.descriptor();
            assert!(ids.insert(d.id), "duplicate {}", d.id);
            gm_core::paths::validate_name("provider", d.id).unwrap();
            for c in Capability::ALL {
                let f = d.feature(*c);
                let at = format!("{}: {}", d.id, c.as_str());
                match f.implementation {
                    Implementation::Implemented => assert_ne!(f.verification, Verification::None, "{at} has no test"),
                    Implementation::Unsupported => {
                        assert!(f.note.len() > 30, "{at} must say why it is impossible");
                        assert_eq!(f.verification, Verification::None, "{at}");
                    }
                    // The enum has these values so that unfinished work can be named. None is left.
                    Implementation::Partial | Implementation::Missing => panic!("{at} is unfinished"),
                }
            }
            if d.default_enabled {
                assert!(!d.public_only, "{}", d.id);
                assert_eq!(d.maturity, Maturity::Stable, "{}", d.id);
                assert_ne!(d.evidence, Evidence::DocsOnly, "{}", d.id);
            }
            if d.public_only {
                assert!(
                    matches!(d.support(Capability::PrivateRepos), Support::No(_)),
                    "{}",
                    d.id
                );
            }
            for t in d.tools {
                assert!(!t.install.is_empty(), "{} does not say how to install {}", d.id, t.name);
            }
        }
        assert!(ids.contains("generic"));
    }

    #[test]
    fn urls_find_their_provider() {
        let r = registry();
        for (url, id) in [
            ("https://github.com/a/b", "github"),
            ("git@github.com:a/b.git", "github"),
            ("git@ssh.gitgud.io:a/b.git", "gitgud"),
            ("https://rebasely.com/a/b", "rebasely"),
            ("nostr://npub1x/relay/repo", "nostr"),
            ("rad://z2B7snsijC3ZUsFjBx5jzAafwZasd", "radicle"),
            ("keybase://private/a/b", "keybase"),
            ("rclone-bundle://enc/a", "rclone"),
            ("freenet::abc/repo", "freenet"),
            ("https://git.example.org/a/b", "generic"),
            ("https://github.com.evil.example/a/b", "generic"),
            ("/tmp/x.git", "generic"),
        ] {
            let u = RemoteUrl::parse(url, &[]).unwrap();
            assert_eq!(r.for_url(&u).unwrap().descriptor().id, id, "{url}");
        }
    }

    #[test]
    fn repository_names_cannot_be_options_or_paths() {
        for bad in ["", "-x", "a/../b", "a//b", "a b", "--private", "a/-b", "x;id"] {
            assert!(check_repo_name(bad).is_err(), "{bad}");
        }
        assert_eq!(check_repo_name("o/n").unwrap(), (Some("o"), "n"));
    }
}
