//! Rules that stop private or purged data from reaching the wrong place.

use crate::config::{RepoConfig, Visibility};
use crate::ctx::Ctx;
use crate::error::{ErrorCode, GmError, Result};
use crate::fsutil::{read_json, write_json};
use crate::git::{Refs, Repo};
use crate::provider::{Capability, Descriptor, Provider, Registry, Support};
use crate::remote_url::RemoteUrl;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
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

/// Some services cannot keep a private repository private.
pub fn refuse_private(d: &Descriptor, seen: Visibility, name: &str) -> Result<()> {
    match d.support(Capability::PrivateRepos) {
        Support::No(why) if seen == Visibility::Private && !d.public_only => Err(GmError::new(
            ErrorCode::VisibilityPolicy,
            format!("gm does not send private repositories to {}", d.name),
        )
        .cause(why)
        .target(name)
        .hint("use another provider, or wait for a fixed release of the service's software")),
        _ => Ok(()),
    }
}

/// Some services overwrite another repository with what they receive. gm refuses to write to
/// both of them, because each synchronisation would then undo the other one.
pub fn refuse_replication(
    registry: &Registry,
    target: (&str, &RemoteUrl),
    primary: Option<&RemoteUrl>,
    others: &[(String, RemoteUrl)],
) -> Result<()> {
    let overwrites = |url: &RemoteUrl| registry.for_url(url).ok().and_then(|p| p.replicates_to(url));
    let (name, url) = target;
    let conflict = match overwrites(url) {
        Some(o) => primary
            .filter(|p| p.identity().as_ref() == Some(&o))
            .map(|_| "the primary".to_owned())
            .or_else(|| {
                others
                    .iter()
                    .find(|(_, u)| u.identity().as_ref() == Some(&o))
                    .map(|(n, _)| format!("the backup {n}"))
            })
            .map(|other| format!("{name} copies everything it receives to {o}, which is {other}")),
        None => primary
            .and_then(overwrites)
            .filter(|o| url.identity().as_ref() == Some(o))
            .map(|o| format!("the primary already copies everything it receives to {o}, which is {name}")),
    };
    match conflict {
        None => Ok(()),
        Some(why) => Err(GmError::new(
            ErrorCode::Rejected,
            "two destinations would overwrite each other; nothing was sent",
        )
        .cause(why)
        .target(name)
        .hint("remove one of the two with `gm backup remove`, or use a repository with another owner or name")),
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

/// What was removed from a remote on purpose, by the operation that removed it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Taint {
    /// Commits.
    pub operations: BTreeMap<String, BTreeSet<String>>,
    /// Files that only the removed commits had, as `object -> path`. They catch a secret that
    /// comes back in a new commit, for example after a cherry-pick.
    #[serde(default)]
    pub objects: BTreeMap<String, BTreeMap<String, String>>,
    #[serde(default)]
    pub released: Vec<Released>,
}

/// Something that a person allowed again.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Released {
    /// An operation or an object.
    pub id: String,
    pub reason: String,
    pub at: String,
}

fn taint_path(ctx: &Ctx, repo: &Repo) -> PathBuf {
    repo.state_dir(&ctx.paths).join("purged-commits.json")
}

impl Taint {
    pub fn load(ctx: &Ctx, repo: &Repo) -> Result<Self> {
        let path = taint_path(ctx, repo);
        let main = read_json(&path);
        if let Ok(Some(t)) = main {
            return Ok(t);
        }
        // Without the record nothing would stop the purged history, so a second copy exists.
        match (main, read_json(&copy_path(&path))) {
            (_, Ok(Some(t))) => {
                tracing::warn!("the record of purged commits is missing or damaged; using its copy");
                Ok(t)
            }
            (Ok(_), Ok(None)) => Ok(Self::default()),
            (Err(e), _) | (_, Err(e)) => Err(GmError::new(
                ErrorCode::InvalidConfig,
                format!("the record of purged commits is damaged: {}", path.display()),
            )
            .cause(e.cause.unwrap_or_default())
            .hint("do not delete it: without it gm would send the purged history again. Restore both purged-commits files from a backup of your state directory; `gm history` still lists the purge operations")),
        }
    }

    fn save(&self, ctx: &Ctx, repo: &Repo) -> Result<()> {
        let path = taint_path(ctx, repo);
        write_json(&copy_path(&path), self)?;
        write_json(&path, self)
    }

    pub fn add(ctx: &Ctx, repo: &Repo, op: &str, commits: &[String], objects: BTreeMap<String, String>) -> Result<()> {
        let mut t = Self::load(ctx, repo)?;
        t.operations.insert(op.into(), commits.iter().cloned().collect());
        t.objects.insert(op.into(), objects);
        t.save(ctx, repo)
    }

    /// Forgets an operation that did not happen.
    pub fn remove(ctx: &Ctx, repo: &Repo, op: &str) -> Result<()> {
        let mut t = Self::load(ctx, repo)?;
        t.operations.remove(op);
        t.objects.remove(op);
        t.save(ctx, repo)
    }

    /// Lists show shortened IDs, so a unique beginning is enough.
    fn full_id(&self, id: &str) -> Result<String> {
        let ids: BTreeSet<&String> = self
            .operations
            .iter()
            .flat_map(|(op, c)| std::iter::once(op).chain(c))
            .chain(
                self.objects
                    .iter()
                    .flat_map(|(op, o)| std::iter::once(op).chain(o.keys())),
            )
            .collect();
        if ids.iter().any(|i| *i == id) || id.len() < 7 {
            return Ok(id.into());
        }
        let mut matching = ids.into_iter().filter(|i| i.starts_with(id));
        match (matching.next(), matching.next()) {
            (Some(_), Some(_)) => {
                Err(GmError::new(ErrorCode::Usage, format!("{id} is not unique")).hint("write more characters"))
            }
            (Some(one), None) => Ok(one.clone()),
            _ => Ok(id.into()),
        }
    }

    /// Allows an operation's commits and files, or one object, again. The caller holds the lock.
    pub fn release(ctx: &Ctx, repo: &Repo, id: &str, reason: &str) -> Result<usize> {
        let mut t = Self::load(ctx, repo)?;
        let id = &t.full_id(id)?;
        let mut count = t.operations.remove(id).map_or(0, |c| c.len());
        count += t.objects.remove(id).map_or(0, |o| o.len());
        for commits in t.operations.values_mut() {
            count += usize::from(commits.remove(id));
        }
        for objects in t.objects.values_mut() {
            count += usize::from(objects.remove(id).is_some());
        }
        if count == 0 {
            return Err(
                GmError::new(ErrorCode::NotFound, format!("nothing is blocked under {id}"))
                    .hint("`gm history purged` lists the operations and objects"),
            );
        }
        t.released.push(Released {
            id: id.into(),
            reason: reason.into(),
            at: crate::journal::now(),
        });
        t.save(ctx, repo)?;
        Ok(count)
    }

    pub fn is_empty(&self) -> bool {
        self.operations.values().all(BTreeSet::is_empty) && self.objects.values().all(BTreeMap::is_empty)
    }

    /// Blocked object to `(operation, path)`.
    fn all(&self) -> HashMap<&str, (&str, &str)> {
        let commits = self
            .operations
            .iter()
            .flat_map(|(op, c)| c.iter().map(move |c| (c.as_str(), (op.as_str(), ""))));
        let files = self
            .objects
            .iter()
            .flat_map(|(op, o)| o.iter().map(move |(o, p)| (o.as_str(), (op.as_str(), p.as_str()))));
        files.chain(commits).collect()
    }

    /// Blocked objects for each ref, and the refs whose commit is not available locally.
    async fn search(&self, repo: &Repo, refs: &Refs) -> Result<(BTreeMap<String, Vec<String>>, Vec<String>)> {
        if self.is_empty() {
            return Ok(Default::default());
        }
        let bad = self.all();
        let known: BTreeSet<String> = repo.git.existing(refs.values()).await?.into_iter().collect();
        let unknown = refs
            .iter()
            .filter(|(_, o)| !known.contains(*o))
            .map(|(n, _)| n.clone())
            .collect();
        let blocked = async |tips: &[String]| -> Result<Vec<String>> {
            let objects = repo.git.new_objects(tips, &[]).await?;
            Ok(objects
                .into_iter()
                .map(|(o, _)| o)
                .filter(|o| bad.contains_key(o.as_str()))
                .collect())
        };
        let mut hits = BTreeMap::new();
        let tips: Vec<String> = known.into_iter().collect();
        // Usually nothing is found, and one walk over everything is enough.
        if !tips.is_empty() && !blocked(&tips).await?.is_empty() {
            for tip in tips {
                let found = blocked(std::slice::from_ref(&tip)).await?;
                if !found.is_empty() {
                    for (name, _) in refs.iter().filter(|(_, o)| **o == tip) {
                        hits.insert(name.clone(), found.clone());
                    }
                }
            }
        }
        Ok((hits, unknown))
    }

    /// Names of the refs whose history contains something that was purged. Refs whose commit is
    /// not available locally are returned separately.
    pub async fn affected(&self, repo: &Repo, refs: &Refs) -> Result<(Vec<String>, Vec<String>)> {
        let (hits, unknown) = self.search(repo, refs).await?;
        Ok((hits.into_keys().collect(), unknown))
    }

    pub async fn refuse(&self, repo: &Repo, refs: &Refs, what: &str) -> Result<()> {
        let (hits, _) = self.search(repo, refs).await?;
        if hits.is_empty() {
            return Ok(());
        }
        let bad = self.all();
        let objects: BTreeSet<&String> = hits.values().flatten().collect();
        let shown: Vec<_> = objects
            .iter()
            .take(20)
            .map(|o| {
                let (operation, path) = bad.get(o.as_str()).copied().unwrap_or_default();
                serde_json::json!({ "object": o, "operation": operation, "path": path })
            })
            .collect();
        Err(GmError::new(
            ErrorCode::TaintedHistory,
            format!("{what} contains commits or files that were purged because they held sensitive data; nothing was sent"),
        )
        .details(serde_json::json!({
            "refs": hits.keys().collect::<Vec<_>>(),
            "objects": shown,
            "object_count": objects.len(),
        }))
        .hint("rebase the branch onto the cleaned history. To clean this remote, push the cleaned branch to it with --purge-sensitive. For content that is not sensitive, run `gm history release <operation or object> --reason <text>`"))
    }
}

fn copy_path(path: &std::path::Path) -> PathBuf {
    path.with_file_name("purged-commits.copy.json")
}
