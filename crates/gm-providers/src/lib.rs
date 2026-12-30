//! Hosting services and storage backends known to gm.
//!
//! Every descriptor states what was actually checked. A capability that was only read about
//! is `Partial`, never `Yes`.

mod git_only;
mod github;
mod rest;
mod storage;
mod tools;

use gm_core::exec::{Cmd, Output, require};
use gm_core::provider::{Descriptor, Registry, Support};
use gm_core::{Ctx, ErrorCode, GmError, Result};
use serde::Serialize;
use std::sync::Arc;

pub fn registry() -> Registry {
    let mut all: Vec<Arc<dyn gm_core::provider::Provider>> = vec![Arc::new(github::GitHub)];
    all.extend(rest::all());
    all.extend(tools::all());
    all.extend(storage::all());
    all.extend(git_only::all());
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

const UNTESTED: Support =
    Support::Partial("written from the service's documentation and not tested against the service");

/// Runs an official tool. The caller decides what an unsuccessful exit means.
async fn tool(ctx: &Ctx, d: &'static Descriptor, args: &[&str]) -> Result<Output> {
    tool_cmd(ctx, d)?.args(args).output().await
}

fn tool_cmd(ctx: &Ctx, d: &'static Descriptor) -> Result<Cmd> {
    let t = d.tools.first().expect("tool providers name their tool");
    let cmd = Cmd::new(require(t.name, t.install)?).timeout(ctx.timeout());
    Ok(if t.name == "gh" {
        // The user's variables could send the request to another server or repository.
        cmd.env("GH_HOST", "github.com").env_remove("GH_REPO")
    } else {
        cmd
    })
}

fn tool_error(d: &Descriptor, what: &str, out: &Output) -> GmError {
    let stderr = if out.stderr.trim().is_empty() {
        out.text()
    } else {
        out.stderr.clone()
    };
    let lower = stderr.to_ascii_lowercase();
    let code = if [
        "not logged in",
        "unauthorized",
        "authentication",
        "profile not found",
        "no identity",
    ]
    .iter()
    .any(|n| lower.contains(n))
    {
        ErrorCode::AuthRequired
    } else if lower.contains("already exists") {
        ErrorCode::Rejected
    } else if lower.contains("not found") {
        ErrorCode::NotFound
    } else {
        ErrorCode::ExternalToolFailed
    };
    GmError::new(code, format!("{} could not {what}", d.name))
        .cause(stderr)
        .target(d.id)
}

fn tool_json(d: &Descriptor, out: &Output) -> Result<serde_json::Value> {
    serde_json::from_slice(&out.stdout).map_err(|_| {
        GmError::new(
            ErrorCode::ExternalToolFailed,
            format!("{} printed an unknown format", d.name),
        )
        .target(d.id)
        .hint("the tool may be older or newer than the version gm was tested with; see `gm provider info`")
    })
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
    use gm_core::provider::{Capability, Evidence, Maturity};
    use gm_core::remote_url::RemoteUrl;

    #[test]
    fn descriptors_are_consistent() {
        let r = registry();
        let mut ids = std::collections::BTreeSet::new();
        for p in &r.0 {
            let d = p.descriptor();
            assert!(ids.insert(d.id), "duplicate {}", d.id);
            gm_core::paths::validate_name("provider", d.id).unwrap();
            for c in Capability::ALL {
                assert!(
                    d.capabilities.iter().filter(|(x, _)| x == c).count() == 1,
                    "{}: {} must be stated once",
                    d.id,
                    c.as_str()
                );
            }
            if d.default_enabled {
                assert!(!d.public_only, "{}", d.id);
                assert_eq!(d.maturity, Maturity::Stable, "{}", d.id);
                assert_ne!(d.evidence, Evidence::DocsOnly, "{}", d.id);
            }
            if d.evidence == Evidence::DocsOnly {
                assert!(
                    d.capabilities.iter().all(|(_, s)| *s != Support::Yes),
                    "{} claims untested features",
                    d.id
                );
            }
            if d.public_only {
                assert!(
                    matches!(d.support(Capability::PrivateRepos), Support::No(_)),
                    "{}",
                    d.id
                );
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
            ("rclone::enc:a", "rclone-git"),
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
