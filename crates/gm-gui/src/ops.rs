//! What the window asks of the core. Everything here only combines functions of `gm-core`.

use crate::desktop;
use gm_core::backup::{self, Meta};
use gm_core::config::{RepoConfig, Visibility};
use gm_core::doctor::{self, Check};
use gm_core::git::{Refs, Repo};
use gm_core::journal::{self, Operation};
use gm_core::known::{self, Found};
use gm_core::policy::Taint;
use gm_core::provider::*;
use gm_core::restore::{self, Restored, RestoredDir};
use gm_core::scan::{self, Allowed, LfsMode, ScanReport, ScanRequest};
use gm_core::secretstore::Secret;
use gm_core::setup::{self, Setup};
use gm_core::sync::{self, CompareRequest, Comparison, SyncReport, SyncRequest, TargetState};
use gm_core::targets::{self, NewTarget};
use gm_core::{Ctx, GmError, Result, accounts, bundle_remote};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// What the window shows about one provider.
#[derive(Clone)]
pub struct Account {
    pub setup: Setup,
    /// The login, if there is one. It also says who keeps the credential.
    pub login: Option<AuthStatus>,
    pub identities: Vec<Identity>,
}

/// `online` also asks the service whether the login still works.
pub async fn account(ctx: &Ctx, reg: &Registry, id: &str, online: bool) -> Result<Account> {
    let p = reg.get(id)?;
    let d = p.descriptor();
    let setup = setup::inspect(ctx, p.as_ref(), online).await;
    let has = |c| d.feature(c).implementation == Implementation::Implemented;
    let usable = setup.installed && (online || p.auth_is_local());
    let login = if usable && setup.authenticated == Some(true) {
        p.auth_status(ctx).await.ok()
    } else {
        None
    };
    let identities = if usable && setup.authenticated != Some(false) && has(Capability::Identities) {
        p.identities(ctx).await.unwrap_or_default()
    } else {
        vec![]
    };
    Ok(Account {
        setup,
        login,
        identities,
    })
}

/// Finishes a login or a new identity. An official program may need a terminal for that.
async fn finish(outcome: LoginOutcome) -> Result<Option<String>> {
    match outcome {
        LoginOutcome::Done(s) => Ok(s.account),
        LoginOutcome::RunInteractive(cmd) => desktop::in_terminal(cmd).await.map(|()| None),
    }
}

pub async fn login(
    ctx: &Ctx,
    reg: &Registry,
    id: &str,
    account: Option<String>,
    token: Option<Secret>,
) -> Result<Option<String>> {
    let p = reg.get(id)?;
    finish(accounts::login(ctx, p.as_ref(), account.as_deref(), token).await?).await
}

/// `node` also starts the program of the network, which wants the same passphrase.
pub async fn unlock(ctx: &Ctx, reg: &Registry, id: &str, phrase: Secret, node: bool) -> Result<Option<String>> {
    let p = reg.get(id)?;
    let who = p.unlock(ctx, &phrase).await?.account;
    if node {
        p.start_node(ctx, Some(&phrase)).await?;
    }
    Ok(who)
}

pub async fn logout(ctx: &Ctx, reg: &Registry, id: &str) -> Result<Option<String>> {
    let out = accounts::logout(ctx, reg.get(id)?.as_ref()).await?;
    Ok(out.detail)
}

pub async fn create_identity(ctx: &Ctx, reg: &Registry, id: &str, new: NewIdentity) -> Result<Option<String>> {
    let p = reg.get(id)?;
    p.descriptor().require(Capability::IdentityCreate)?;
    p.check_identity(ctx, &new, None).await?;
    finish(p.create_identity(ctx, &new).await?).await
}

pub async fn import_identity(
    ctx: &Ctx,
    reg: &Registry,
    id: &str,
    from: &Path,
    new: NewIdentity,
) -> Result<Option<String>> {
    let p = reg.get(id)?;
    p.descriptor().require(Capability::IdentityImport)?;
    p.check_identity(ctx, &new, Some(from)).await?;
    finish(p.import_identity(ctx, from, &new).await?).await
}

pub async fn list_repositories(ctx: &Ctx, reg: &Registry, id: &str) -> Result<Vec<RepoInfo>> {
    let p = reg.get(id)?;
    p.descriptor().require(Capability::RepoList)?;
    p.list_repos(ctx, 1000).await
}

/// Creates a repository, and makes it a backup target of `local` under the given name.
pub async fn create_repository(
    ctx: &Ctx,
    reg: &Registry,
    id: &str,
    name: String,
    visibility: Visibility,
    local: Option<(PathBuf, String)>,
) -> Result<(RepoInfo, Vec<String>)> {
    let p = reg.get(id)?;
    let d = p.descriptor();
    require_enabled(ctx, d)?;
    d.require(Capability::RepoCreate)?;
    let repo = match &local {
        Some((dir, target)) => {
            gm_core::paths::validate_name("backup", target)?;
            Some(Repo::discover(ctx, dir).await?)
        }
        None => None,
    };
    let request = CreateRepo {
        name,
        visibility,
        description: None,
        repo_dir: local.as_ref().map(|(dir, _)| dir.clone()),
    };
    p.check_create(&request)?;
    let info = p.create_repo(ctx, &request).await?;
    let mut warnings = vec![];
    if let (Some(repo), Some((_, target))) = (&repo, &local) {
        warnings = targets::add_created(ctx, reg, repo, target, id, &info).await?.1;
    }
    Ok((info, warnings))
}

/// Looks below the home directory unless another one is given.
pub fn search(ctx: &Ctx, root: Option<PathBuf>) -> Result<Vec<Found>> {
    let root = root.or_else(std::env::home_dir).unwrap_or_else(|| "/".into());
    known::search(&ctx.paths, &root)
}

/// Lists the repositories that the command has used before there was a list.
pub fn first_search(ctx: &Ctx) -> Result<usize> {
    let used: Vec<_> = search(ctx, None)?
        .into_iter()
        .filter(|f| f.used)
        .map(|f| f.path)
        .collect();
    let added = known::add(&ctx.paths, &used)?;
    known::searched(&ctx.paths)?;
    Ok(added)
}

/// Returns what was added, and why the last one of the others was not.
pub async fn register(ctx: &Ctx, paths: Vec<PathBuf>) -> Result<(Vec<PathBuf>, Option<GmError>)> {
    let (mut added, mut refused) = (vec![], None);
    for p in paths {
        match known::register(ctx, &p).await {
            Ok(top) => added.push(top),
            Err(e) if e.target.is_none() => refused = Some(e.target(p.display().to_string())),
            Err(e) => refused = Some(e),
        }
    }
    Ok((added, refused))
}

/// What the window shows about one repository. Reading it asks nobody.
#[derive(Clone)]
pub struct RepoData {
    pub path: PathBuf,
    pub config: RepoConfig,
    /// Names and addresses. Addresses hide a password if one is in there.
    pub remotes: Vec<(String, String)>,
    pub states: BTreeMap<String, TargetState>,
    pub operations: Vec<Operation>,
    pub backups: Vec<Meta>,
    pub allowed: Vec<Allowed>,
    /// Whether commits that were purged on purpose are kept away from every remote.
    pub purged: bool,
    pub can_back_up: bool,
}

pub async fn repository(ctx: &Ctx, path: &Path) -> Result<RepoData> {
    let repo = Repo::discover(ctx, path).await?;
    let config = repo.config()?;
    let mut remotes = vec![];
    for name in repo.git.ok(["remote"]).await?.lines() {
        // A remote without an address is still a remote.
        let url = repo.remote_url(name).await.unwrap_or_default();
        remotes.push((name.to_owned(), gm_core::redact::redact(&url)));
    }
    let mut states = BTreeMap::new();
    for b in &config.backups {
        if let Some(s) = sync::load_state(ctx, &repo, &b.name)? {
            states.insert(b.name.clone(), s);
        }
    }
    let mut operations = journal::list(ctx, &repo)?;
    operations.sort_by(|a, b| b.started_at.cmp(&a.started_at));
    let mut backups = backup::list(ctx, &repo)?;
    backups.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    Ok(RepoData {
        path: path.into(),
        config,
        remotes,
        states,
        operations,
        backups,
        allowed: scan::load_allowed(&repo)?.into_values().collect(),
        purged: !Taint::load(ctx, &repo)?.is_empty(),
        can_back_up: !ctx.config.backup.recipients.is_empty(),
    })
}

pub async fn synchronise(
    ctx: &Ctx,
    reg: &Registry,
    path: &Path,
    targets: Vec<String>,
    retry_failed: bool,
) -> Result<SyncReport> {
    let repo = Repo::discover(ctx, path).await?;
    let request = SyncRequest {
        targets,
        retry_failed,
        ..Default::default()
    };
    sync::run(ctx, reg, &repo, &request).await
}

/// Compares the targets with the primary remote. `verify` also reads them back from outside.
pub async fn compare(
    ctx: &Ctx,
    reg: &Registry,
    path: &Path,
    targets: Vec<String>,
    verify: bool,
) -> Result<Vec<Comparison>> {
    let repo = Repo::discover(ctx, path).await?;
    let request = CompareRequest {
        targets,
        offline: false,
        verify,
    };
    sync::compare(ctx, reg, &repo, &request).await
}

pub async fn add_target(ctx: &Ctx, reg: &Registry, path: &Path, new: NewTarget) -> Result<Vec<String>> {
    let repo = Repo::discover(ctx, path).await?;
    Ok(targets::add(ctx, reg, &repo, new, false).await?.1)
}

pub async fn scan(ctx: &Ctx, path: &Path) -> Result<ScanReport> {
    let repo = Repo::discover(ctx, path).await?;
    let request = ScanRequest {
        include: &scan::tips(&repo, &[]).await?,
        lfs: LfsMode::Local,
        ..Default::default()
    };
    scan::scan(ctx, &repo, &request).await
}

pub async fn back_up(ctx: &Ctx, path: &Path) -> Result<Meta> {
    let repo = Repo::discover(ctx, path).await?;
    let _lock = repo.lock(&ctx.paths).await?;
    backup::create(ctx, &repo, &Refs::new(), "manual", false).await
}

/// Where a restored history comes from.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    Operation(String),
    Backup(String),
    /// A backup target, and for storage one of its versions.
    Target(String, Option<String>),
}

/// Puts one branch of the source into the repository under a new name. No branch changes.
pub async fn restore_branch(
    ctx: &Ctx,
    reg: &Registry,
    path: &Path,
    from: Source,
    branch: Option<String>,
) -> Result<Restored> {
    let repo = Repo::discover(ctx, path).await?;
    let branch = branch.as_deref();
    match from {
        Source::Operation(id) => restore::from_operation(ctx, &repo, &id, None, branch, None).await,
        Source::Backup(id) => restore::from_backup(ctx, &repo, &id, None, branch, None).await,
        Source::Target(name, _) => {
            let (url, p) = targets::locate(ctx, reg, Some(&repo), path, &name).await?;
            p.before_read(ctx, &url).await?;
            restore::from_remote(ctx, &repo, &url, &name, None, branch).await
        }
    }
}

/// Restores everything into a new directory.
pub async fn restore_all(ctx: &Ctx, reg: &Registry, path: &Path, from: Source, to: &Path) -> Result<RestoredDir> {
    let repo = Repo::discover(ctx, path).await?;
    match from {
        Source::Operation(id) => {
            let op = journal::get(ctx, &repo, &id)?;
            let id = op.backup.ok_or_else(|| {
                gm_core::GmError::new(
                    gm_core::ErrorCode::NotFound,
                    "this operation has no backup of the whole repository",
                )
            })?;
            restore::backup_to_dir(ctx, &backup::get(ctx, &repo, &id)?, None, to).await
        }
        Source::Backup(id) => restore::backup_to_dir(ctx, &backup::get(ctx, &repo, &id)?, None, to).await,
        Source::Target(name, version) => {
            let (url, p) = targets::locate(ctx, reg, Some(&repo), path, &name).await?;
            if url.scheme == bundle_remote::SCHEME {
                return restore::remote_bundle_to_dir(ctx, &url, version.as_deref(), to).await;
            }
            p.before_read(ctx, &url).await?;
            restore::remote_to_dir(ctx, &url, to).await
        }
    }
}

/// The versions that a storage target keeps, newest first. Other targets have none.
pub async fn versions(ctx: &Ctx, reg: &Registry, path: &Path, target: &str) -> Result<Vec<bundle_remote::Entry>> {
    let repo = Repo::discover(ctx, path).await?;
    let (url, _) = targets::locate(ctx, reg, Some(&repo), path, target).await?;
    let mut all = restore::versions(ctx, &url).await?.0;
    all.reverse();
    Ok(all)
}

pub async fn diagnose(ctx: &Ctx, reg: &Registry, path: Option<&Path>, online: bool) -> Result<Vec<Check>> {
    let home = std::env::home_dir().unwrap_or_else(|| "/".into());
    doctor::run(ctx, reg, path.unwrap_or(&home), online).await
}

/// The state of the store of the system, and of the key for local backups.
#[derive(Clone)]
pub struct Safe {
    pub store: Result<()>,
    /// The public half. `None`: there is no key yet.
    pub key: Option<String>,
    /// Says so when no copy of the key exists outside of this computer.
    pub notice: Option<String>,
    pub scanner: std::result::Result<String, String>,
}

pub async fn safe(ctx: &Ctx) -> Result<Safe> {
    let store = ctx.secrets.available();
    Ok(Safe {
        key: match &store {
            Ok(()) => backup::key_public(ctx)?,
            Err(_) => None,
        },
        notice: backup::key_notice(ctx),
        scanner: scan::external_scanner(ctx).await?,
        store,
    })
}
