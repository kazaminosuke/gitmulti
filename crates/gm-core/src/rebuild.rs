//! Fills a new, empty primary repository from a backup, after the old primary was lost.

use crate::ctx::Ctx;
use crate::error::{ErrorCode, GmError, Result};
use crate::git::{Refs, Repo, heads_and_tags};
use crate::journal::{self, Journal, Operation, RefChange, Status};
use crate::lfs;
use crate::policy::{self, Taint};
use crate::provider::{Capability, Provider, Registry, Support, require_enabled};
use crate::push;
use crate::remote_url::RemoteUrl;
use crate::restore::{self, LfsSource};
use crate::scan::{self, LfsMode};
use crate::stage::{self, Stage};
use crate::transfer::{self, Options, is_rescue_ref};
use serde::Serialize;
use std::sync::Arc;

pub struct RebuildRequest {
    pub source: RemoteUrl,
    pub source_provider: Arc<dyn Provider>,
    pub source_name: String,
    pub allow_public: bool,
    pub dry_run: bool,
}

#[derive(Debug, Serialize)]
pub struct Rebuilt {
    pub source: String,
    pub destination: String,
    pub url: String,
    pub dry_run: bool,
    pub changes: Vec<RefChange>,
    /// Rescue refs of the backup. They stay there.
    pub left_out: Vec<String>,
    pub verified: bool,
    pub operation: Option<Operation>,
    pub warnings: Vec<String>,
}

const PLACE: &str = "refs/gm/rebuild/";

pub async fn run(ctx: &Ctx, registry: &Registry, repo: &Repo, r: &RebuildRequest) -> Result<Rebuilt> {
    let _lock = repo.lock(&ctx.paths).await?;
    let mut warnings: Vec<String> = journal::recover(ctx, repo)
        .await?
        .into_iter()
        .map(|id| format!("operation {id} was interrupted earlier; see `gm history show {id}`"))
        .collect();
    let result = rebuild(ctx, registry, repo, r, &mut warnings).await;
    for name in repo.git.local_refs(PLACE).await?.keys() {
        repo.git.delete_ref(name).await?;
    }
    result.map(|mut done| {
        done.warnings = warnings;
        done
    })
}

async fn rebuild(
    ctx: &Ctx,
    registry: &Registry,
    repo: &Repo,
    r: &RebuildRequest,
    warnings: &mut Vec<String>,
) -> Result<Rebuilt> {
    let config = repo.config()?;
    let (dest, declared, _) = push::resolve_destination(ctx, registry, repo, Some(&config.primary)).await?;
    let d = dest.provider.descriptor();
    require_enabled(ctx, d)?;
    d.require(Capability::Push)?;
    if dest.url.as_str() == r.source.as_str() {
        return Err(GmError::new(
            ErrorCode::Rejected,
            format!("{} still points to this backup", config.primary),
        )
        .hint(format!(
            "create an empty repository for the new primary, then run `gm remote set-url {} <new URL>`",
            config.primary
        )));
    }
    policy::refuse_replication(
        registry,
        (&dest.name, &dest.url),
        None,
        &[(r.source_name.clone(), r.source.clone())],
    )?;
    let stage = if stage::is_stored(&dest.url) {
        let objects = repo.common_dir.join("objects");
        Some(Stage::open(ctx, &repo.git, Some(&objects), &dest.url).await?)
    } else {
        None
    };
    let via = &stage.as_ref().map_or_else(|| repo.clone(), |s| s.redirect_repo(repo));
    let remote = heads_and_tags(&transfer::read_refs(via, &dest).await?)?;

    let prefix = &ctx.config.backup.rescue_prefix;
    r.source_provider.before_read(ctx, &r.source).await?;
    let (left_out, source): (Refs, Refs) = fetch_source(ctx, repo, &r.source)
        .await?
        .into_iter()
        .partition(|(n, _)| is_rescue_ref(prefix, n));
    if source.is_empty() {
        return Err(GmError::new(ErrorCode::NotFound, "the backup has no branches or tags").target(&r.source_name));
    }
    let changes = transfer::diff(repo, &source, &remote).await?.changes;
    let taken: Vec<&str> = changes
        .iter()
        .filter(|c| c.old.is_some())
        .map(|c| c.name.as_str())
        .collect();
    if !taken.is_empty() {
        return Err(GmError::new(
            ErrorCode::Rejected,
            format!("the new primary already has other commits for: {}", taken.join(", ")),
        )
        .target(&dest.name)
        .hint("this command only adds branches and tags. Use an empty repository, or restore single branches with `gm restore`"));
    }

    let from = policy::visibility(
        ctx,
        r.source_provider.as_ref(),
        &r.source,
        config.primary_visibility,
        warnings,
    )
    .await
    .visibility;
    let to = policy::visibility(ctx, dest.provider.as_ref(), &dest.url, declared, warnings).await;
    policy::refuse_private(d, to.visibility, &dest.name)?;
    let exposes = to.visibility.exposes();
    push::exposure(from, to, r.allow_public, &dest.name, warnings)?;
    Taint::load(ctx, repo)?.refuse(repo, &source, "the backup").await?;
    let tips: Vec<String> = changes.iter().filter_map(|c| c.new.clone()).collect();
    let names: Vec<String> = changes.iter().map(|c| c.name.clone()).collect();
    let known = repo.git.existing(remote.values()).await?;
    let copies_lfs = !matches!(d.support(Capability::Lfs), Support::No(_));
    if copies_lfs {
        let store = lfs::store(repo).await?;
        let storage;
        let from = if stage::is_stored(&r.source) {
            storage = stage::Storage::new(ctx, &r.source).await?;
            LfsSource::Storage(&storage)
        } else {
            LfsSource::Git(&r.source)
        };
        warnings.extend(restore::fetch_lfs(&repo.git, &store, &tips, &from).await?.1);
    }
    let request = scan::ScanRequest {
        include: &tips,
        exclude: &known,
        ref_names: &names,
        exposes,
        lfs: if copies_lfs {
            LfsMode::Files { fetch_from: None }
        } else {
            LfsMode::Pointers
        },
    };
    let mut report = scan::scan(ctx, repo, &request).await?;
    warnings.append(&mut report.warnings);
    if report.lfs_pointers > 0 && !copies_lfs {
        warnings.push(format!(
            "{} Git LFS file(s) stay behind, because {} cannot store them",
            report.lfs_pointers, d.name
        ));
    }
    scan::verdict(ctx, &report).map_err(|e| e.target(&dest.name))?;

    let mut done = Rebuilt {
        source: r.source_name.clone(),
        destination: dest.name.clone(),
        url: dest.url.display(),
        dry_run: r.dry_run,
        changes: changes.clone(),
        left_out: left_out.into_keys().collect(),
        verified: changes.is_empty(),
        operation: None,
        warnings: vec![],
    };
    if r.dry_run || changes.is_empty() {
        return Ok(done);
    }
    let mut journal = Journal::begin(ctx, repo, "rebuild", &dest.name, &done.url, changes.clone())?;
    let sent = match &stage {
        Some(s) => s.upload_lfs(repo, &report.lfs_files).await,
        None => lfs::push(&repo.git, lfs::Server::Url(&dest.url), &report.lfs_files).await,
    };
    if let Err(e) = sent {
        journal.finish(Status::Failed, Some(&e))?;
        return Err(e.target(&dest.name));
    }
    let applied = transfer::apply(ctx, via, &dest, &remote, &changes, &Options::default(), &mut journal).await;
    let applied = match applied {
        Ok(a) => push::store(ctx, stage.as_ref(), None, a, &mut journal).await,
        Err(e) => Err(e),
    };
    match applied {
        Ok(applied) => {
            done.verified = applied.verified;
            warnings.extend(applied.warnings);
            let status = if applied.verified {
                Status::Succeeded
            } else {
                Status::Partial
            };
            done.operation = Some(journal.finish(status, None)?);
            Ok(done)
        }
        Err(e) => {
            journal.finish(transfer::failed_status(&e), Some(&e))?;
            Err(e)
        }
    }
}

/// Brings the backup's objects here and returns its branches and tags.
async fn fetch_source(ctx: &Ctx, repo: &Repo, url: &RemoteUrl) -> Result<Refs> {
    let objects = repo.common_dir.join("objects");
    let stage = if stage::is_stored(url) {
        Some(Stage::open(ctx, &repo.git, Some(&objects), url).await?)
    } else {
        None
    };
    let at = stage.as_ref().map_or(url, |s| s.at());
    repo.git
        .ok([
            "fetch",
            "--quiet",
            "--prune",
            "--no-tags",
            "--no-write-fetch-head",
            "--refmap=",
            "--no-recurse-submodules",
            "--",
            at.as_str(),
            "+refs/heads/*:refs/gm/rebuild/heads/*",
            "+refs/tags/*:refs/gm/rebuild/tags/*",
        ])
        .await?;
    let refs = repo.git.local_refs(PLACE).await?;
    Ok(refs
        .into_iter()
        .map(|(n, o)| (n.replacen(PLACE, "refs/", 1), o))
        .collect())
}
