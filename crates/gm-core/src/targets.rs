//! The backup targets of a repository, and the addresses that a user can name.

use crate::config::{self, BackupTarget, RepoConfig, Visibility};
use crate::ctx::Ctx;
use crate::error::{ErrorCode, GmError, Result, err};
use crate::git::{Git, Repo};
use crate::paths::validate_name;
use crate::policy;
use crate::provider::{Capability, Provider, Registry, RepoInfo, require_enabled};
use crate::remote_url::RemoteUrl;
use crate::stage;
use crate::sync;
use std::path::Path;
use std::sync::Arc;

#[derive(Debug, Clone, Default)]
pub struct NewTarget {
    pub name: String,
    pub url: String,
    /// `None`: the address decides.
    pub provider: Option<String>,
    pub visibility: Visibility,
    pub allow_public: bool,
    pub after_push: Option<bool>,
    pub lfs: Option<bool>,
}

/// Checks a target and saves it, unless `dry_run` is set. Nothing is sent.
pub async fn add(
    ctx: &Ctx,
    registry: &Registry,
    repo: &Repo,
    new: NewTarget,
    dry_run: bool,
) -> Result<(BackupTarget, Vec<String>)> {
    validate_name("backup", &new.name)?;
    let url = RemoteUrl::parse(&new.url, &ctx.config.security.allowed_schemes)?;
    let p = match &new.provider {
        Some(id) => registry.get(id)?,
        None => registry.for_url(&url)?,
    };
    let d = p.descriptor();
    require_enabled(ctx, d)?;
    d.require(Capability::Push)?;
    let config = repo.config()?;
    let mut warnings = vec![];
    if repo.remote_url(&config.primary).await.is_ok_and(|p| p == new.url) {
        return err(
            ErrorCode::Rejected,
            "this is the primary repository itself, not a backup",
        );
    }
    if let Some(b) = config.backups.iter().find(|b| b.url == new.url) {
        return err(
            ErrorCode::Rejected,
            format!("the backup target {} already uses this URL", b.name),
        );
    }
    let actual = policy::visibility(ctx, p.as_ref(), &url, new.visibility, &mut warnings).await;
    let primary = policy::primary_visibility(ctx, registry, repo, &config, &mut warnings).await?;
    policy::refuse_private(d, actual.visibility, &new.name)?;
    policy::check_exposure(primary, actual, new.allow_public, &new.name)?;
    warnings.extend(foreign_jobs(repo, p.as_ref()).await);
    let target = BackupTarget {
        name: new.name,
        url: new.url,
        provider: d.id.into(),
        visibility: new.visibility,
        enabled: true,
        allow_public: new.allow_public,
        after_push: new.after_push,
        lfs: new.lfs,
    };
    if !dry_run {
        let _lock = repo.lock(&ctx.paths).await?;
        config::update::<RepoConfig, _>(&repo.config_path(), |c| {
            if c.backups.iter().any(|b| b.name == target.name) {
                return Err(GmError::new(
                    ErrorCode::Rejected,
                    format!("the backup target {} already exists", target.name),
                ));
            }
            c.backups.push(target.clone());
            Ok(())
        })?;
    }
    Ok((target, warnings))
}

/// Says when a copy of the current commit would start CI jobs that belong to another service.
pub async fn foreign_jobs(repo: &Repo, provider: &dyn Provider) -> Option<String> {
    let dirs = provider.shared_jobs();
    if dirs.is_empty() {
        return None;
    }
    let args = ["ls-tree", "-r", "-z", "--name-only", "--full-tree", "HEAD", "--"];
    let list = repo.git.output(args.iter().chain(dirs)).await.ok()?.text();
    let files: Vec<&str> = list.split('\0').collect();
    let is_in = |f: &str, dir: &str| f.strip_prefix(dir).is_some_and(|rest| rest.starts_with('/'));
    let read = dirs.iter().find(|d| files.iter().any(|f| is_in(f, d)))?;
    let is_job = |f: &str| is_in(f, read) && (f.ends_with(".yml") || f.ends_with(".yaml"));
    files.iter().any(|f| is_job(f)).then(|| {
        let name = provider.descriptor().name;
        let way_out = match dirs.first() {
            Some(own) if own != read => format!("a directory `{own}` with only a README stops that"),
            _ => format!("the settings of the repository at {name} can switch that off"),
        };
        format!("{name} runs the workflows in `{read}` of a copy too; {way_out}")
    })
}

/// Makes a repository that was just created a backup target.
pub async fn add_created(
    ctx: &Ctx,
    registry: &Registry,
    repo: &Repo,
    name: &str,
    provider: &str,
    info: &RepoInfo,
) -> Result<(BackupTarget, Vec<String>)> {
    let new = NewTarget {
        name: name.into(),
        url: clone_url(info)?,
        provider: Some(provider.into()),
        visibility: info.visibility,
        ..Default::default()
    };
    add(ctx, registry, repo, new, false).await
}

pub fn clone_url(info: &RepoInfo) -> Result<String> {
    info.clone_url.clone().ok_or_else(|| {
        GmError::new(ErrorCode::ExternalToolFailed, "the service did not report a clone URL")
            .hint("add the remote by hand")
    })
}

pub async fn edit(
    ctx: &Ctx,
    repo: &Repo,
    name: &str,
    dry_run: bool,
    change: impl FnOnce(&mut BackupTarget),
) -> Result<()> {
    on_target(ctx, repo, name, dry_run, |all, i| change(&mut all[i])).await
}

/// The target is forgotten here. Its data stays where it is.
pub async fn remove(ctx: &Ctx, repo: &Repo, name: &str, dry_run: bool) -> Result<()> {
    on_target(ctx, repo, name, dry_run, |all, i| {
        all.remove(i);
    })
    .await?;
    if !dry_run {
        sync::forget_state(ctx, repo, name);
    }
    Ok(())
}

async fn on_target(
    ctx: &Ctx,
    repo: &Repo,
    name: &str,
    dry_run: bool,
    change: impl FnOnce(&mut Vec<BackupTarget>, usize),
) -> Result<()> {
    let find = |c: &RepoConfig| {
        c.backups
            .iter()
            .position(|b| b.name == name)
            .ok_or_else(|| GmError::new(ErrorCode::NotFound, format!("no such backup target: {name}")))
    };
    if dry_run {
        return find(&repo.config()?).map(drop);
    }
    let _lock = repo.lock(&ctx.paths).await?;
    config::update::<RepoConfig, _>(&repo.config_path(), |c| {
        let i = find(c)?;
        change(&mut c.backups, i);
        Ok(())
    })
}

/// Selects the remote that the backups copy.
pub async fn set_primary(ctx: &Ctx, repo: &Repo, remote: &str) -> Result<()> {
    repo.remote_url(remote).await?;
    let _lock = repo.lock(&ctx.paths).await?;
    config::update::<RepoConfig, _>(&repo.config_path(), |c| {
        c.primary = remote.into();
        Ok(())
    })
}

/// The address and the provider of a remote, a backup target or a URL.
pub async fn locate(
    ctx: &Ctx,
    registry: &Registry,
    repo: Option<&Repo>,
    dir: &Path,
    name: &str,
) -> Result<(RemoteUrl, Arc<dyn Provider>)> {
    let mut chosen = None;
    let raw = match repo {
        Some(r) => {
            let config = r.config()?;
            if let Some(b) = config.backups.iter().find(|b| b.name == name) {
                chosen = Some(b.provider.clone());
                b.url.clone()
            } else if !name.contains(['/', ':']) {
                r.remote_url(name).await?
            } else {
                name.to_owned()
            }
        }
        None => name.to_owned(),
    };
    let schemes = &ctx.config.security.allowed_schemes;
    let mut url = RemoteUrl::parse(&raw, schemes)?;
    if !stage::is_stored(&url) {
        let git = match repo {
            Some(r) => r.git.clone(),
            None => Git::new(ctx, dir)?,
        };
        url = RemoteUrl::parse(&git.resolve_url(&raw).await?, schemes)?;
    }
    let provider = match chosen {
        Some(id) => registry.get(&id)?,
        None => registry.for_url(&url)?,
    };
    require_enabled(ctx, provider.descriptor())?;
    Ok((url, provider))
}
