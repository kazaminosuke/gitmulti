//! Rules that stop private or purged data from reaching the wrong place.

use crate::config::{RepoConfig, Visibility};
use crate::ctx::Ctx;
use crate::error::{ErrorCode, GmError, Result};
use crate::fsutil::{read_json, write_json};
use crate::git::{Refs, Repo};
use crate::provider::{Provider, Registry};
use crate::remote_url::RemoteUrl;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::PathBuf;

/// What is known about who can read a repository.
pub struct Seen {
    pub visibility: Visibility,
    /// Why the service could not be asked. The declared value is used in that case.
    pub lookup_error: Option<GmError>,
}

/// Visibility from the service when it can tell, otherwise the declared value.
pub async fn visibility(
    ctx: &Ctx,
    provider: &dyn Provider,
    url: &RemoteUrl,
    declared: Visibility,
    warnings: &mut Vec<String>,
) -> Seen {
    let known = |visibility| Seen {
        visibility,
        lookup_error: None,
    };
    if url.is_local() {
        return known(if declared == Visibility::Unknown {
            Visibility::Private
        } else {
            declared
        });
    }
    match provider.visibility(ctx, url).await {
        Ok(Visibility::Unknown) => known(declared),
        Ok(v) => {
            if declared == Visibility::Private && v.exposes() {
                warnings.push(format!(
                    "{} is declared private, but the service reports {}",
                    url.display(),
                    v.as_str()
                ));
            }
            known(v)
        }
        Err(e) => {
            warnings.push(format!(
                "the visibility of {} could not be checked ({}); using the declared value `{}`",
                url.display(),
                e.code.as_str(),
                declared.as_str()
            ));
            Seen {
                visibility: declared,
                lookup_error: Some(e),
            }
        }
    }
}

pub async fn primary_visibility(
    ctx: &Ctx,
    registry: &Registry,
    repo: &Repo,
    config: &RepoConfig,
    warnings: &mut Vec<String>,
) -> Result<Visibility> {
    let Ok(raw) = repo.remote_url(&config.primary).await else {
        return Ok(config.primary_visibility);
    };
    let url = RemoteUrl::parse(&raw, &ctx.config.security.allowed_schemes)?;
    let provider = registry.for_url(&url)?;
    Ok(
        visibility(ctx, provider.as_ref(), &url, config.primary_visibility, warnings)
            .await
            .visibility,
    )
}

/// Refuses to copy a repository that is not known to be public to a target that is not private.
pub fn check_exposure(primary: Visibility, target: Seen, allowed: bool, name: &str) -> Result<Visibility> {
    let seen = target.visibility;
    if !seen.exposes() || primary == Visibility::Public || allowed {
        return Ok(seen);
    }
    // The real problem is that the service could not be asked.
    if let Some(e) = target.lookup_error {
        return Err(e.target(name));
    }
    Err(GmError::new(
        ErrorCode::VisibilityPolicy,
        format!("the primary repository is {}, but {name} is {}; nothing was sent", primary.as_str(), seen.as_str()),
    )
    .target(name)
    .hint("make the target private, declare visibility with `gm config set primary_visibility public`, or accept publication with --allow-public"))
}

/// Commits that were removed from a remote on purpose, by the operation that removed them.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Taint {
    pub operations: BTreeMap<String, BTreeSet<String>>,
}

fn taint_path(ctx: &Ctx, repo: &Repo) -> PathBuf {
    repo.state_dir(&ctx.paths).join("purged-commits.json")
}

impl Taint {
    pub fn load(ctx: &Ctx, repo: &Repo) -> Result<Self> {
        Ok(read_json(&taint_path(ctx, repo))?.unwrap_or_default())
    }
    pub fn add(ctx: &Ctx, repo: &Repo, op: &str, commits: &[String]) -> Result<()> {
        let mut t = Self::load(ctx, repo)?;
        t.operations.insert(op.into(), commits.iter().cloned().collect());
        write_json(&taint_path(ctx, repo), &t)
    }
    pub fn remove(ctx: &Ctx, repo: &Repo, op: &str) -> Result<()> {
        let mut t = Self::load(ctx, repo)?;
        t.operations.remove(op);
        write_json(&taint_path(ctx, repo), &t)
    }
    pub fn is_empty(&self) -> bool {
        self.operations.values().all(BTreeSet::is_empty)
    }
    fn all(&self) -> HashSet<&str> {
        self.operations.values().flatten().map(String::as_str).collect()
    }

    /// Names of the refs whose history contains a purged commit. Refs whose commit is not
    /// available locally are returned separately.
    pub async fn affected(&self, repo: &Repo, refs: &Refs) -> Result<(Vec<String>, Vec<String>)> {
        let (mut hit, mut unknown) = (vec![], vec![]);
        if self.is_empty() {
            return Ok((hit, unknown));
        }
        let bad = self.all();
        for (name, oid) in refs {
            if bad.contains(oid.as_str()) {
                hit.push(name.clone());
            } else if !repo.git.has_object(oid).await? {
                unknown.push(name.clone());
            } else if repo
                .git
                .commits(std::slice::from_ref(oid), &[])
                .await
                .is_ok_and(|c| c.iter().any(|c| bad.contains(c.as_str())))
            {
                hit.push(name.clone());
            }
        }
        Ok((hit, unknown))
    }

    pub async fn refuse(&self, repo: &Repo, refs: &Refs, what: &str) -> Result<()> {
        let (hit, _) = self.affected(repo, refs).await?;
        if hit.is_empty() {
            return Ok(());
        }
        Err(GmError::new(
            ErrorCode::TaintedHistory,
            format!("{what} contains commits that were purged because they held sensitive data; nothing was sent"),
        )
        .details(serde_json::json!({ "refs": hit }))
        .hint("rebase the branch onto the cleaned history. To clean this remote, push the cleaned branch to it with --purge-sensitive"))
    }
}
