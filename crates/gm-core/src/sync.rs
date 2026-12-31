//! Copies the primary remote to every backup target. Targets are independent: one failure
//! never stops the others, and nothing is ever deleted from a target.

use crate::bundle_remote;
use crate::config::{BackupTarget, Visibility};
use crate::cooldown::Cooldown;
use crate::copies::{self, CopyState, Replication};
use crate::ctx::Ctx;
use crate::error::{ErrorCode, GmError, Result, err};
use crate::fsutil::{read_json, write_json};
use crate::git::{Refs, Repo, heads_and_tags};
use crate::journal::{self, Journal, RefChange, Status, now};
use crate::lfs::{self, LfsFile};
use crate::policy::{self, Taint};
use crate::provider::{Capability, Kind, Provider, Registry, Support, require_enabled};
use crate::push;
use crate::remote_url::RemoteUrl;
use crate::scan::{self, LfsMode};
use crate::stage::{self, Stage};
use crate::transfer::{self, Dest, Options, is_rescue_ref};
use crate::watch::Phase;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::{Mutex, Semaphore};

#[derive(Debug, Clone, Default)]
pub struct SyncRequest {
    /// Empty means every enabled target.
    pub targets: Vec<String>,
    /// Only targets whose last synchronisation did not succeed.
    pub retry_failed: bool,
    /// This follows a push. The user can exclude targets from these or set a shortest interval.
    pub after_push: bool,
    pub dry_run: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetStatus {
    Synced,
    UpToDate,
    Planned,
    Failed,
    /// A synchronisation started and never finished.
    Running,
    /// Not started, because of the user's own settings. The next `gm sync` does it.
    Deferred,
    /// Saved on this computer and offered to others, but none has said that it has it. Not a
    /// success: the next `gm sync` looks again.
    Waiting,
    /// Reserved. A target without a record has no state at all.
    Never,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TargetState {
    pub target: String,
    pub status: TargetStatus,
    pub last_attempt: String,
    pub last_success: Option<String>,
    /// Refs on the target after the last success.
    #[serde(default)]
    pub refs: Refs,
    pub error: Option<serde_json::Value>,
    /// Whether the copy exists outside of this computer.
    #[serde(default)]
    pub replication: Option<Replication>,
    /// When gm last got everything back from outside of this computer.
    #[serde(default)]
    pub last_confirmed: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TargetReport {
    pub target: String,
    pub provider: String,
    pub url: String,
    pub status: TargetStatus,
    pub changes: Vec<RefChange>,
    /// Refs that the primary does not have. Kept on purpose.
    pub extra_refs: Vec<String>,
    pub operation: Option<String>,
    pub attempts: u32,
    pub warnings: Vec<String>,
    pub error: Option<GmError>,
    /// Whether the copy exists outside of this computer. Absent if nothing was sent or compared.
    pub replication: Option<Replication>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SyncReport {
    pub primary: String,
    pub primary_refs: usize,
    pub dry_run: bool,
    pub targets: Vec<TargetReport>,
    pub warnings: Vec<String>,
}

impl SyncReport {
    pub fn failed(&self) -> Vec<&TargetReport> {
        self.targets
            .iter()
            .filter(|t| t.status == TargetStatus::Failed)
            .collect()
    }
}

fn state_path(ctx: &Ctx, repo: &Repo, target: &str) -> PathBuf {
    repo.state_dir(&ctx.paths).join("sync").join(format!("{target}.json"))
}
pub fn load_state(ctx: &Ctx, repo: &Repo, target: &str) -> Result<Option<TargetState>> {
    read_json(&state_path(ctx, repo, target))
}
pub fn forget_state(ctx: &Ctx, repo: &Repo, target: &str) {
    let _ = std::fs::remove_file(state_path(ctx, repo, target));
}

/// Fetches the primary's branches and tags into `refs/gm/primary/`.
async fn snapshot(ctx: &Ctx, repo: &Repo, primary: &str) -> Result<Refs> {
    if repo.git.is_shallow().await? {
        return Err(GmError::new(
            ErrorCode::Rejected,
            "this is a shallow clone, so the backups would be incomplete; nothing was sent",
        )
        .hint("run `git fetch --unshallow`, then retry"));
    }
    let raw = repo.remote_url(primary).await?;
    RemoteUrl::parse(&raw, &ctx.config.security.allowed_schemes)?;
    // An empty answer must never look like "everything was deleted".
    let listed = repo.git.ls_remote(&raw).await.map_err(|e| e.target(primary))?;
    if listed.is_empty() {
        return Err(GmError::new(ErrorCode::Rejected, format!("the primary remote {primary} has no branches or tags"))
            .hint("the repository may have been deleted or recreated. Nothing was changed on the backups; restore from one with `gm restore`"));
    }
    let mut attempts = 0;
    transfer::with_retries(ctx, &mut attempts, || async {
        repo.git
            .fetch(
                &["--prune", "--refmap=", "--no-recurse-submodules"],
                &raw,
                &[
                    "+refs/heads/*:refs/gm/primary/heads/*",
                    "+refs/tags/*:refs/gm/primary/tags/*",
                ],
            )
            .await
    })
    .await
    .map_err(|e| e.target(primary))?;
    let prefix = &ctx.config.backup.rescue_prefix;
    let refs: Refs = repo
        .git
        .local_refs("refs/gm/primary/")
        .await?
        .into_iter()
        .map(|(n, o)| (n.replacen("refs/gm/primary/", "refs/", 1), o))
        .filter(|(n, _)| !is_rescue_ref(prefix, n))
        .collect();
    if refs.is_empty() {
        return err(ErrorCode::Rejected, "the primary remote has nothing to synchronise");
    }
    Ok(refs)
}

fn known(all: &[BackupTarget], names: &[String]) -> Result<()> {
    match names.iter().find(|n| all.iter().all(|b| b.name != **n)) {
        None => Ok(()),
        Some(n) => Err(GmError::new(ErrorCode::NotFound, format!("no such backup target: {n}"))
            .hint("`gm backup list` shows the targets")),
    }
}

fn select(ctx: &Ctx, repo: &Repo, all: &[BackupTarget], r: &SyncRequest) -> Result<Vec<BackupTarget>> {
    known(all, &r.targets)?;
    let mut chosen = vec![];
    for b in all {
        if !(r.targets.is_empty() && b.enabled || r.targets.contains(&b.name)) {
            continue;
        }
        if r.retry_failed {
            let state = load_state(ctx, repo, &b.name)?;
            if state.is_some_and(|s| matches!(s.status, TargetStatus::Synced | TargetStatus::UpToDate)) {
                continue;
            }
        }
        chosen.push(b.clone());
    }
    Ok(chosen)
}

pub async fn run(ctx: &Ctx, registry: &Registry, repo: &Repo, r: &SyncRequest) -> Result<SyncReport> {
    let _lock = repo.lock(&ctx.paths).await?;
    let mut warnings: Vec<String> = journal::recover(ctx, repo)
        .await?
        .into_iter()
        .map(|id| format!("operation {id} was interrupted earlier; see `gm history show {id}`"))
        .collect();
    let config = repo.config()?;
    let mut targets = select(ctx, repo, &config.backups, r)?;
    let mut deferred = vec![];
    if r.after_push {
        let mut now = vec![];
        for t in targets {
            match reason_to_wait(ctx, registry, repo, &t)? {
                Some(why) => {
                    record(ctx, repo, &t.name, TargetStatus::Deferred, None, None, None)?;
                    let mut report = empty_report(&t, TargetStatus::Deferred);
                    report.warnings.push(why);
                    deferred.push(report);
                }
                None => now.push(t),
            }
        }
        targets = now;
    }
    if targets.is_empty() {
        return Ok(SyncReport {
            primary: config.primary,
            primary_refs: 0,
            dry_run: r.dry_run,
            targets: deferred,
            warnings,
        });
    }
    ctx.watch.tell(&config.primary, Phase::Reading);
    let read = tokio::select! {
        r = prepare(ctx, repo, &config.primary) => r,
        () = ctx.watch.stopped() => Err(stopped()),
    };
    let source = match read {
        Ok(s) => s,
        Err(e) => {
            // Remembered, so that `--retry-failed` picks the targets up again.
            for t in &targets {
                record(ctx, repo, &t.name, TargetStatus::Failed, None, Some(&e), None)?;
            }
            return Err(e);
        }
    };
    let primary_visibility = policy::primary_visibility(ctx, registry, repo, &config, &mut warnings).await?;

    let slots = Arc::new(Semaphore::new(ctx.config.network.jobs));
    let scanning = Arc::new(Mutex::new(()));
    let mut tasks = tokio::task::JoinSet::new();
    for (index, target) in targets.iter().cloned().enumerate() {
        let job = Job {
            ctx: ctx.clone(),
            registry: registry.clone(),
            repo: repo.clone(),
            source: source.clone(),
            primary_visibility,
            scanning: scanning.clone(),
            dry_run: r.dry_run,
            target,
        };
        let slots = slots.clone();
        tasks.spawn(async move {
            let _slot = slots.acquire_owned().await;
            (index, job.run().await)
        });
    }
    let mut reports: Vec<Option<TargetReport>> = targets.iter().map(|_| None).collect();
    loop {
        let done = tokio::select! {
            d = tasks.join_next() => d,
            () = ctx.watch.stopped() => {
                // Every program ends before the lock is free again.
                tasks.shutdown().await;
                give_up(ctx, repo, &targets, &mut reports, r.dry_run).await?;
                break;
            }
        };
        let Some(done) = done else { break };
        let (index, report) =
            done.map_err(|e| GmError::new(ErrorCode::Internal, "a synchronisation task stopped").cause(e))?;
        ctx.watch.tell(&report.target, Phase::Finished(report.status));
        reports[index] = Some(report);
    }
    Ok(SyncReport {
        primary: config.primary,
        primary_refs: source.len(),
        dry_run: r.dry_run,
        targets: reports.into_iter().flatten().chain(deferred).collect(),
        warnings,
    })
}

fn stopped() -> GmError {
    GmError::new(ErrorCode::Cancelled, "stopped before it was finished")
        .hint("`gm sync --retry-failed` goes on; nothing on the target was lost")
}

/// Writes down which targets were not finished. A push that had arrived shows as up to date in
/// the next synchronisation.
async fn give_up(
    ctx: &Ctx,
    repo: &Repo,
    targets: &[BackupTarget],
    reports: &mut [Option<TargetReport>],
    dry_run: bool,
) -> Result<()> {
    for (t, r) in targets.iter().zip(reports).filter(|(_, r)| r.is_none()) {
        let e = stopped().target(&t.name);
        if !dry_run {
            record(ctx, repo, &t.name, TargetStatus::Failed, None, Some(&e), None)?;
        }
        ctx.watch.tell(&t.name, Phase::Finished(TargetStatus::Failed));
        let mut report = empty_report(t, TargetStatus::Failed);
        report.error = Some(e);
        *r = Some(report);
    }
    journal::recover(ctx, repo).await.map(drop)
}

fn empty_report(t: &BackupTarget, status: TargetStatus) -> TargetReport {
    TargetReport {
        target: t.name.clone(),
        provider: t.provider.clone(),
        url: t.url.clone(),
        status,
        changes: vec![],
        extra_refs: vec![],
        operation: None,
        attempts: 0,
        warnings: vec![],
        error: None,
        replication: None,
    }
}

/// Why a push should not synchronise this target right now.
fn reason_to_wait(ctx: &Ctx, registry: &Registry, repo: &Repo, t: &BackupTarget) -> Result<Option<String>> {
    let Ok(provider) = registry.get(&t.provider) else {
        // The synchronisation reports the problem.
        return Ok(None);
    };
    let pacing = provider.pacing();
    if !t.after_push.unwrap_or(pacing.after_push) {
        return Ok(Some(format!(
            "not synchronised after a push, because the target is set to manual; run `gm sync {}` when the copy should be updated",
            t.name
        )));
    }
    let interval = ctx
        .config
        .providers
        .get(&t.provider)
        .and_then(|p| p.min_sync_interval_secs)
        .unwrap_or(pacing.min_interval_secs);
    let last = load_state(ctx, repo, &t.name)
        .ok()
        .flatten()
        .and_then(|s| s.last_success)
        .and_then(|t| t.parse::<jiff::Timestamp>().ok());
    let Some(last) = last else { return Ok(None) };
    let age = jiff::Timestamp::now().as_second() - last.as_second();
    let interval = i64::try_from(interval).unwrap_or(i64::MAX);
    Ok((0..interval).contains(&age).then(|| {
        format!(
            "the last synchronisation was {age} second(s) ago and providers.{}.min_sync_interval_secs is {interval}; run `gm sync {}` to do it now",
            t.provider,
            t.name
        )
    }))
}

async fn prepare(ctx: &Ctx, repo: &Repo, primary: &str) -> Result<Refs> {
    let source = snapshot(ctx, repo, primary).await?;
    Taint::load(ctx, repo)?
        .refuse(repo, &source, "the primary remote")
        .await?;
    Ok(source)
}

fn record(
    ctx: &Ctx,
    repo: &Repo,
    name: &str,
    status: TargetStatus,
    refs: Option<Refs>,
    error: Option<&GmError>,
    replication: Option<&Replication>,
) -> Result<()> {
    let old = load_state(ctx, repo, name).ok().flatten();
    let time = now();
    let good = matches!(status, TargetStatus::Synced | TargetStatus::UpToDate);
    write_json(
        &state_path(ctx, repo, name),
        &TargetState {
            target: name.into(),
            status,
            last_success: if good {
                Some(time.clone())
            } else {
                old.as_ref().and_then(|o| o.last_success.clone())
            },
            last_attempt: time,
            // Without a new answer the last one stays, with the time when it was given.
            replication: replication
                .cloned()
                .or_else(|| old.as_ref().and_then(|o| o.replication.clone())),
            last_confirmed: old.as_ref().and_then(|o| o.last_confirmed.clone()),
            refs: refs.or_else(|| old.map(|o| o.refs)).unwrap_or_default(),
            error: error.and_then(|e| serde_json::to_value(e).ok()),
        },
    )
}

struct Job {
    ctx: Ctx,
    registry: Registry,
    repo: Repo,
    source: Refs,
    primary_visibility: Visibility,
    scanning: Arc<Mutex<()>>,
    dry_run: bool,
    target: BackupTarget,
}

impl Job {
    async fn run(self) -> TargetReport {
        let mut report = empty_report(&self.target, TargetStatus::Running);
        let name = self.target.name.clone();
        let result = if self.dry_run {
            self.attempt(&mut report).await
        } else {
            match record(&self.ctx, &self.repo, &name, TargetStatus::Running, None, None, None) {
                Ok(()) => self.attempt(&mut report).await,
                Err(e) => Err(e),
            }
        };
        let (mut status, refs, mut error) = match result {
            Ok((status, refs)) => (status, refs, None),
            Err(e) => (TargetStatus::Failed, None, Some(e.target(&name))),
        };
        if !self.dry_run
            && matches!(status, TargetStatus::Synced | TargetStatus::UpToDate)
            && let Some((r, elsewhere)) = self.replication().await
        {
            (status, error) = judge(&r, elsewhere, status, &name);
            report.replication = Some(r);
        }
        report.status = status;
        if !self.dry_run
            && let Err(e) = record(
                &self.ctx,
                &self.repo,
                &name,
                status,
                refs,
                error.as_ref(),
                report.replication.as_ref(),
            )
        {
            report.warnings.push(format!("the result could not be recorded: {e}"));
        }
        report.error = error;
        report
    }

    /// The state outside of this computer, and whether a copy there is the purpose of the target.
    async fn replication(&self) -> Option<(Replication, bool)> {
        let url = target_url(&self.ctx, &self.repo, &self.target).await.ok()?;
        let provider = self.registry.get(&self.target.provider).ok()?;
        // The user chose a directory of this computer on purpose, but not a node that keeps all.
        let elsewhere = provider.descriptor().kind == Kind::Decentralized;
        self.ctx.watch.tell(&self.target.name, Phase::Confirming);
        Some((copies::after_push(&self.ctx, provider.as_ref(), &url).await, elsewhere))
    }

    async fn attempt(&self, report: &mut TargetReport) -> Result<(TargetStatus, Option<Refs>)> {
        let (ctx, repo) = (&self.ctx, &self.repo);
        ctx.watch.tell(&self.target.name, Phase::Reading);
        let url = target_url(ctx, repo, &self.target).await?;
        let provider = self.registry.get(&self.target.provider)?;
        let d = provider.descriptor();
        require_enabled(ctx, d)?;
        d.require(Capability::Push)?;
        provider.check_address(&url)?;
        let cooldown = Cooldown::for_url(ctx, d, &url);
        cooldown.check()?;
        let result = self.send(url, provider, report).await;
        if let Err(e) = &result {
            cooldown.note(e);
        }
        result
    }

    async fn send(
        &self,
        url: RemoteUrl,
        provider: Arc<dyn Provider>,
        report: &mut TargetReport,
    ) -> Result<(TargetStatus, Option<Refs>)> {
        let (ctx, repo) = (&self.ctx, &self.repo);
        let d = provider.descriptor();
        let seen = policy::visibility(
            ctx,
            provider.as_ref(),
            &url,
            self.target.visibility,
            &mut report.warnings,
        )
        .await;
        policy::refuse_private(d, seen.visibility, &self.target.name)?;
        let visibility = policy::check_exposure(
            self.primary_visibility,
            seen,
            self.target.allow_public,
            &self.target.name,
        )?;

        if url.scheme == bundle_remote::SCHEME {
            return self.bundle(&url, visibility, report).await;
        }
        let stage = if stage::is_stored(&url) {
            let objects = repo.common_dir.join("objects");
            let mut s = Stage::open(ctx, &repo.git, Some(&objects), &url).await?;
            report.warnings.append(&mut s.notes);
            Some(s)
        } else {
            None
        };
        let via = &stage.as_ref().map_or_else(|| repo.clone(), |s| s.redirect_repo(repo));
        let dest = Dest {
            name: self.target.name.clone(),
            provider: provider.clone(),
            push_arg: url.as_str().into(),
            url,
        };
        let mut source = self.source.clone();
        if let Support::No(reason) = d.support(Capability::Tags) {
            let before = source.len();
            source.retain(|n, _| !n.starts_with("refs/tags/"));
            if source.len() != before {
                report.warnings.push(format!("tags were not copied: {reason}"));
            }
        }
        let all = transfer::with_retries(ctx, &mut report.attempts, || transfer::read_refs(via, &dest)).await?;
        let remote = heads_and_tags(&all)?;
        let mut diff = transfer::diff(repo, &source, &remote).await?;
        let prefix = &ctx.config.backup.rescue_prefix;
        report.extra_refs = diff
            .extra
            .keys()
            .filter(|n| !is_rescue_ref(prefix, n))
            .cloned()
            .collect();
        report.changes = diff.changes.clone();
        if diff.changes.is_empty() {
            return Ok((TargetStatus::UpToDate, Some(remote)));
        }
        if diff.changes.iter().any(|c| c.destructive) {
            d.require(Capability::ForcePush)?;
            let old: Refs = diff
                .changes
                .iter()
                .filter(|c| c.destructive)
                .filter_map(|c| Some((c.name.clone(), c.old.clone()?)))
                .collect();
            let (hit, _) = Taint::load(ctx, repo)?.affected(repo, &old).await?;
            if !hit.is_empty() {
                return Err(self.tainted(&hit));
            }
        }
        ctx.watch.tell(&self.target.name, Phase::Scanning);
        let files = self.scan(&diff.changes, &remote, visibility, d, report).await?;
        if self.dry_run {
            return Ok((TargetStatus::Planned, None));
        }

        let mut journal = Journal::begin(
            ctx,
            repo,
            "sync",
            &self.target.name,
            &dest.url.display(),
            diff.changes.clone(),
        )?;
        report.operation = Some(journal.op.id.clone());
        let options = Options {
            remote_rescue: true,
            no_verify: true,
            push_options: provider.pacing().push_options.iter().map(|o| (*o).to_owned()).collect(),
            ..Default::default()
        };
        ctx.watch.tell(&self.target.name, Phase::Sending);
        if let Err(e) = lfs::push(&repo.git, lfs::Server::Url(&dest.url), &files).await {
            journal.step("upload_lfs_files", false, Some(e.to_string()))?;
            journal.finish(Status::Failed, Some(&e))?;
            return Err(e);
        }
        if !files.is_empty() {
            journal.step("upload_lfs_files", true, Some(format!("{} file(s)", files.len())))?;
        }
        let mut current = remote;
        loop {
            match transfer::apply(ctx, via, &dest, &current, &diff.changes, &options, &mut journal).await {
                Ok(applied) => {
                    let applied = match push::store(ctx, stage.as_ref(), None, applied, &mut journal).await {
                        Ok(a) => a,
                        Err(e) => {
                            journal.finish(Status::Failed, Some(&e))?;
                            return Err(e);
                        }
                    };
                    report.warnings.extend(applied.warnings);
                    let after = via
                        .git
                        .ls_remote(dest.url.as_str())
                        .await
                        .unwrap_or_else(|_| source.clone());
                    if !applied.verified {
                        let e = GmError::new(
                            ErrorCode::PartialFailure,
                            "the target does not show the expected commits after the push",
                        );
                        journal.finish(Status::Partial, Some(&e))?;
                        return Err(e);
                    }
                    journal.finish(Status::Succeeded, None)?;
                    return Ok((TargetStatus::Synced, Some(after)));
                }
                Err(e) if e.code == ErrorCode::Network && report.attempts <= ctx.config.network.retries => {
                    report.attempts += 1;
                    tokio::time::sleep(std::time::Duration::from_secs(1 << report.attempts.min(5))).await;
                    // `apply` already looked for a hidden success. Something else may have changed.
                    match via.git.ls_remote(dest.url.as_str()).await {
                        Ok(r) => current = r,
                        Err(_) => {
                            journal.finish(transfer::failed_status(&e), Some(&e))?;
                            return Err(e);
                        }
                    }
                    diff = transfer::diff(repo, &source, &current).await?;
                }
                Err(e) => {
                    journal.finish(transfer::failed_status(&e), Some(&e))?;
                    return Err(e);
                }
            }
        }
    }

    fn tainted(&self, refs: &[String]) -> GmError {
        GmError::new(
            ErrorCode::TaintedHistory,
            "this backup still holds history that was purged from another remote",
        )
        .details(serde_json::json!({ "refs": refs }))
        .hint(format!(
            "clean it with `gm push {} --purge-sensitive <branch>`; a normal synchronisation would keep the old commits there",
            self.target.name
        ))
    }

    async fn scan(
        &self,
        changes: &[RefChange],
        remote: &Refs,
        visibility: Visibility,
        d: &crate::provider::Descriptor,
        report: &mut TargetReport,
    ) -> Result<Vec<LfsFile>> {
        // One at a time: the second target then finds most objects in the cache.
        let _turn = self.scanning.lock().await;
        let include: Vec<String> = changes.iter().filter_map(|c| c.new.clone()).collect();
        let names: Vec<String> = changes
            .iter()
            .filter(|c| c.new.is_some())
            .map(|c| c.name.clone())
            .collect();
        let exclude = self.repo.git.existing(remote.values()).await?;
        let mut result = scan::scan(
            &self.ctx,
            &self.repo,
            &scan::ScanRequest {
                include: &include,
                exclude: &exclude,
                ref_names: &names,
                exposes: visibility.exposes(),
                lfs: if self.copies_lfs(d).is_ok() {
                    LfsMode::Files {
                        fetch_from: Some(self.repo.config()?.primary),
                    }
                } else {
                    LfsMode::Pointers
                },
            },
        )
        .await?;
        report.warnings.append(&mut result.warnings);
        if result.lfs_pointers > 0
            && let Err(reason) = self.copies_lfs(d)
        {
            report.warnings.push(format!(
                "the contents of {} Git LFS file(s) are not in this backup: {reason}",
                result.lfs_pointers
            ));
        }
        scan::verdict(&self.ctx, &result)?;
        Ok(result.lfs_files)
    }

    /// Whether the files of Git LFS go to this target, or the reason why not.
    fn copies_lfs(&self, d: &crate::provider::Descriptor) -> std::result::Result<(), &'static str> {
        match d.support(Capability::Lfs) {
            _ if self.target.lfs == Some(false) => Err("the target is set to copy only the pointers"),
            Support::No(reason) => Err(reason),
            _ => Ok(()),
        }
    }

    async fn bundle(
        &self,
        url: &RemoteUrl,
        visibility: Visibility,
        report: &mut TargetReport,
    ) -> Result<(TargetStatus, Option<Refs>)> {
        let (ctx, repo) = (&self.ctx, &self.repo);
        let remote = bundle_remote::Remote::new(ctx, url)?;
        remote.kind().await?;
        let (manifest, notes) =
            transfer::with_retries(ctx, &mut report.attempts, || remote.manifest(ctx, &repo.git)).await?;
        report.warnings.extend(notes);
        let last = manifest.bundles.last().map(|b| b.refs.clone()).unwrap_or_default();
        let diff = transfer::diff(repo, &self.source, &last).await?;
        report.changes = diff.changes;
        if report.changes.is_empty() && diff.extra.is_empty() {
            return Ok((TargetStatus::UpToDate, Some(last)));
        }
        if !diff.extra.is_empty() {
            report.warnings.push(format!(
                "{} ref(s) are gone from the primary; older bundles keep them",
                diff.extra.len()
            ));
        }
        let (hit, _) = Taint::load(ctx, repo)?.affected(repo, &last).await?;
        if !hit.is_empty() {
            // The new bundle is clean, but nobody asked gm to delete the older ones.
            report.warnings.push(format!(
                "older bundles still contain history that was purged elsewhere ({}); `gm push {} --purge-sensitive <branch>` deletes them",
                hit.join(", "),
                self.target.name
            ));
        }
        let changes = report.changes.clone();
        let d = self.registry.get(&self.target.provider)?.descriptor();
        ctx.watch.tell(&self.target.name, Phase::Scanning);
        let files = self.scan(&changes, &Refs::new(), visibility, d, report).await?;
        if self.dry_run {
            return Ok((TargetStatus::Planned, None));
        }
        let mut journal = Journal::begin(ctx, repo, "sync", &self.target.name, &url.display(), changes)?;
        report.operation = Some(journal.op.id.clone());
        ctx.watch.tell(&self.target.name, Phase::Sending);
        let done = match remote.upload_lfs(repo, &files).await {
            Ok(()) => {
                let objects = repo.common_dir.join("objects");
                remote.upload(ctx, &repo.git, &objects, &self.source, &manifest).await
            }
            Err(e) => Err(e),
        };
        match done {
            Ok(w) => {
                report.warnings.extend(w);
                journal.step("upload_bundle", true, None)?;
                journal.finish(Status::Succeeded, None)?;
                Ok((TargetStatus::Synced, Some(self.source.clone())))
            }
            Err(e) => {
                journal.finish(Status::Failed, Some(&e))?;
                Err(e)
            }
        }
    }
}

/// What a target counts as when the push was accepted. Data that nobody else has is no backup.
fn judge(r: &Replication, elsewhere: bool, pushed: TargetStatus, name: &str) -> (TargetStatus, Option<GmError>) {
    let failed = |code, message: &str, hint: &str| {
        let e = GmError::new(code, message).cause(&r.detail).target(name).hint(hint);
        (TargetStatus::Failed, Some(e))
    };
    match r.state {
        CopyState::Waiting => (TargetStatus::Waiting, None),
        CopyState::LocalOnly if elsewhere => failed(
            ErrorCode::BackupFailed,
            "the commits are only on this computer",
            "start the program that passes them on, then run `gm sync --retry-failed`",
        ),
        CopyState::Failed => failed(
            ErrorCode::ExternalToolFailed,
            "the commits are saved, but it is not known that anybody else got them",
            "`gm sync --status` asks again; `gm sync --retry-failed` announces them again",
        ),
        _ => (pushed, None),
    }
}

async fn target_url(ctx: &Ctx, repo: &Repo, t: &BackupTarget) -> Result<RemoteUrl> {
    let schemes = &ctx.config.security.allowed_schemes;
    let url = RemoteUrl::parse(&t.url, schemes)?;
    if stage::is_stored(&url) {
        return Ok(url);
    }
    RemoteUrl::parse(&repo.git.resolve_url(&t.url).await?, schemes)
}

#[derive(Debug, Clone, Serialize)]
pub struct Comparison {
    pub target: String,
    pub enabled: bool,
    pub state: Option<TargetState>,
    /// `in_sync`, `behind`, `unreachable` or `not_checked`.
    pub live: &'static str,
    pub changes: Vec<RefChange>,
    pub extra_refs: Vec<String>,
    pub error: Option<GmError>,
    /// Asked just now. The answer of an earlier synchronisation is in `state`.
    pub replication: Option<Replication>,
}

#[derive(Debug, Clone, Default)]
pub struct CompareRequest {
    /// Empty: all.
    pub targets: Vec<String>,
    pub offline: bool,
    /// Also gets each copy from outside of this computer into an empty directory.
    pub verify: bool,
}

/// Compares recorded state with the refs that the remotes have right now. Changes nothing remote.
pub async fn compare(ctx: &Ctx, registry: &Registry, repo: &Repo, r: &CompareRequest) -> Result<Vec<Comparison>> {
    let _lock = repo.lock(&ctx.paths).await?;
    journal::recover(ctx, repo).await?;
    let config = repo.config()?;
    known(&config.backups, &r.targets)?;
    let source = if r.offline || config.backups.is_empty() {
        None
    } else {
        Some(snapshot(ctx, repo, &config.primary).await?)
    };
    let mut out = vec![];
    for b in &config.backups {
        if !(r.targets.is_empty() || r.targets.contains(&b.name)) {
            continue;
        }
        let mut c = Comparison {
            target: b.name.clone(),
            enabled: b.enabled,
            state: load_state(ctx, repo, &b.name)?,
            live: "not_checked",
            changes: vec![],
            extra_refs: vec![],
            error: None,
            replication: None,
        };
        if let Some(source) = &source {
            match remote_refs(ctx, registry, repo, b).await {
                Ok(remote) => {
                    let diff = transfer::diff(repo, source, &remote).await?;
                    c.live = if diff.changes.is_empty() { "in_sync" } else { "behind" };
                    c.changes = diff.changes;
                    c.extra_refs = diff
                        .extra
                        .into_keys()
                        .filter(|n| !is_rescue_ref(&ctx.config.backup.rescue_prefix, n))
                        .collect();
                }
                Err(e) => {
                    c.live = "unreachable";
                    c.error = Some(e);
                }
            }
            if c.error.is_none() {
                c.replication = ask(ctx, registry, repo, b, source, r.verify).await;
            }
            if let (Some(found), Some(state)) = (&c.replication, &mut c.state)
                && found.state != CopyState::Failed
            {
                let outside = matches!(found.state, CopyState::Sent | CopyState::Confirmed);
                if found.state == CopyState::Confirmed {
                    state.last_confirmed = Some(found.checked_at.clone());
                }
                // Others took it after gm had stopped to look.
                if outside && c.live == "in_sync" && state.status == TargetStatus::Waiting {
                    state.status = TargetStatus::UpToDate;
                    state.last_success = Some(found.checked_at.clone());
                }
                state.replication = Some(found.clone());
                write_json(&state_path(ctx, repo, &b.name), state)?;
            }
        }
        out.push(c);
    }
    Ok(out)
}

async fn ask(
    ctx: &Ctx,
    registry: &Registry,
    repo: &Repo,
    b: &BackupTarget,
    source: &Refs,
    verify: bool,
) -> Option<Replication> {
    let provider = registry.get(&b.provider).ok()?;
    let url = target_url(ctx, repo, b).await.ok()?;
    if !verify {
        return Some(copies::ask(ctx, provider.as_ref(), &url, false).await);
    }
    let mut expected = source.clone();
    if let Support::No(_) = provider.descriptor().support(Capability::Tags) {
        expected.retain(|n, _| !n.starts_with("refs/tags/"));
    }
    Some(copies::confirm(ctx, provider.as_ref(), &url, &expected).await)
}

async fn remote_refs(ctx: &Ctx, registry: &Registry, repo: &Repo, b: &BackupTarget) -> Result<Refs> {
    require_enabled(ctx, registry.get(&b.provider)?.descriptor())?;
    let url = target_url(ctx, repo, b).await?;
    if stage::is_stored(&url) {
        return stage::refs(ctx, &repo.git, &url).await;
    }
    repo.git.ls_remote(url.as_str()).await
}
