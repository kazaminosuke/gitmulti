//! Providers that gm no longer has. Settings that still name them stay readable, so nothing
//! breaks after an update, and gm never deletes a repository, a key or a token on its own.

use crate::config::{self, BackupTarget, GlobalConfig, RepoConfig};
use crate::ctx::Ctx;
use crate::error::{ErrorCode, GmError, Result};
use crate::git::Repo;
use crate::journal;
use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Retired {
    pub id: &'static str,
    pub name: &'static str,
    /// Addresses that only this provider had.
    pub schemes: &'static [&'static str],
    pub hosts: &'static [&'static str],
    /// How to get old data back without gm.
    pub read_with: &'static str,
    /// Whether an older gm may have stored a token.
    pub had_token: bool,
}

/// The two ways for rclone and IPFS were tried with data that the last version with them wrote.
pub const RETIRED: &[Retired] = &[
    Retired {
        id: "gerrithub",
        name: "GerritHub",
        schemes: &[],
        hosts: &["review.gerrithub.io"],
        read_with: "`git clone <URL>` still works",
        had_token: true,
    },
    Retired {
        id: "rclone-git",
        name: "git-remote-rclone format",
        schemes: &["rclone"],
        hosts: &[],
        read_with: "run `rclone copy <remote>:/<path> old`, unpack old/repo-*.tar.gz and run `git clone repo`; new copies belong into `rclone-bundle://<remote>/<path>`",
        had_token: false,
    },
    Retired {
        id: "gosh",
        name: "GOSH",
        schemes: &["gosh"],
        hosts: &[],
        read_with: "`git clone <URL>` works with git-remote-gosh",
        had_token: false,
    },
    Retired {
        id: "gitopia",
        name: "Gitopia",
        schemes: &["gitopia"],
        hosts: &[],
        read_with: "`git clone <URL>` works with git-remote-gitopia",
        had_token: false,
    },
    Retired {
        id: "ipfs",
        name: "IPFS Bridge",
        schemes: &["ipfs"],
        hosts: &[],
        read_with: "run `ipfs get -o old /ipns/<name>`, then `git clone old`",
        had_token: false,
    },
    Retired {
        id: "reticulum",
        name: "Reticulum Git",
        schemes: &["rns"],
        hosts: &[],
        read_with: "`git clone <URL>` works with git-remote-rns",
        had_token: false,
    },
];

pub fn by_id(id: &str) -> Option<&'static Retired> {
    RETIRED.iter().find(|r| r.id == id)
}

pub fn by_scheme(scheme: &str) -> Option<&'static Retired> {
    RETIRED.iter().find(|r| r.schemes.contains(&scheme))
}

pub fn by_host(host: &str) -> Option<&'static Retired> {
    let host = host.split(':').next().unwrap_or(host);
    RETIRED.iter().find(|r| r.hosts.contains(&host))
}

impl Retired {
    pub fn error(&self) -> GmError {
        GmError::new(
            ErrorCode::Unsupported,
            format!(
                "gm no longer supports {}; your repository and keys there were not touched",
                self.name
            ),
        )
        .target(self.id)
        .hint(format!(
            "to read old data: {}. `gm config migrate` takes the provider out of the settings",
            self.read_with
        ))
        .details(serde_json::json!({ "retired_provider": self.id, "read_with": self.read_with }))
    }
}

/// The retired provider that a backup target needs, by its name or its address.
pub fn of_target(t: &BackupTarget) -> Option<&'static Retired> {
    by_id(&t.provider).or_else(|| {
        let e = crate::remote_url::RemoteUrl::parse(&t.url, &[]).err()?;
        by_id(e.details?["retired_provider"].as_str()?)
    })
}

/// What is left of retired providers in the settings.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Leftovers {
    /// Sections `providers.<id>` that can go.
    pub sections: Vec<String>,
    /// Sections that stay because they name the account of a stored token.
    pub with_token: Vec<String>,
    /// `defaults.provider`, when it names a retired one.
    pub default_provider: Option<String>,
    /// Backup targets of this repository that are still on.
    pub targets: Vec<String>,
}

impl Leftovers {
    pub fn is_empty(&self) -> bool {
        self.sections.is_empty()
            && self.with_token.is_empty()
            && self.default_provider.is_none()
            && self.targets.is_empty()
    }
}

/// Reads the settings only. It does not ask the credential store, which could open a dialog.
pub fn leftovers(global: &GlobalConfig, repo: Option<&RepoConfig>) -> Leftovers {
    let mut found = Leftovers::default();
    for (id, p) in &global.providers {
        match by_id(id) {
            Some(r) if r.had_token && p.account.is_some() => found.with_token.push(id.clone()),
            Some(_) => found.sections.push(id.clone()),
            None => {}
        }
    }
    found.default_provider = by_id(&global.defaults.provider).map(|r| r.id.into());
    found.targets = repo
        .into_iter()
        .flat_map(|c| &c.backups)
        .filter(|b| b.enabled && of_target(b).is_some())
        .map(|b| b.name.clone())
        .collect();
    found
}

#[derive(Debug, Clone, Serialize)]
pub struct Migrated {
    pub changed: Leftovers,
    /// Copies of the files as they were before.
    pub copies: Vec<PathBuf>,
}

/// Takes the leftovers out of the settings. Backup targets are only turned off, so their
/// addresses stay known.
pub async fn migrate(ctx: &Ctx, repo: Option<&Repo>) -> Result<Migrated> {
    let path = ctx.paths.global_config();
    let _lock = match repo {
        Some(r) => Some(r.lock(&ctx.paths).await?),
        None => None,
    };
    let global: GlobalConfig = config::load(&path)?;
    let local = repo.map(Repo::config).transpose()?;
    let changed = leftovers(&global, local.as_ref());
    let mut copies = vec![];
    if !changed.sections.is_empty() || changed.default_provider.is_some() {
        copies.push(keep_copy(&path)?);
        config::update::<GlobalConfig, _>(&path, |c| {
            c.providers.retain(|id, _| !changed.sections.contains(id));
            if changed.default_provider.is_some() {
                c.defaults.provider = config::Defaults::default().provider;
            }
            Ok(())
        })?;
    }
    if let (Some(r), false) = (repo, changed.targets.is_empty()) {
        copies.push(keep_copy(&r.config_path())?);
        config::update::<RepoConfig, _>(&r.config_path(), |c| {
            for b in c.backups.iter_mut().filter(|b| changed.targets.contains(&b.name)) {
                b.enabled = false;
            }
            Ok(())
        })?;
    }
    Ok(Migrated { changed, copies })
}

/// Saves a settings file under a name with the time.
pub fn keep_copy(path: &Path) -> Result<PathBuf> {
    use std::io::Write;
    let to = path.with_extension(format!("toml.{}.bak", journal::now().replace(':', "")));
    crate::fsutil::create_private(&to)?.write_all(&std::fs::read(path)?)?;
    Ok(to)
}
