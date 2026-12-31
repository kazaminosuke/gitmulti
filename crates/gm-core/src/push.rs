//! `gm push`: plan, check, confirm, protect, push, record.

use crate::config::Visibility;
use crate::copies::{self, CopyState, Replication};
use crate::ctx::Ctx;
use crate::error::{ErrorCode, GmError, Result, err};
use crate::git::{Refs, Repo, check_ref_name, git_error};
use crate::journal::{self, Journal, Operation, RefChange, Status};
use crate::lfs;
use crate::policy::{self, Taint};
use crate::provider::{Capability, Kind, Registry, Support, require_enabled};
use crate::remote_url::RemoteUrl;
use crate::scan::{self, LfsMode, ScanReport};
use crate::stage::{self, Stage};
use crate::transfer::{self, Dest, Options, is_destructive};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};

#[derive(Debug, Clone, Default)]
pub struct PushRequest {
    /// Remote name, backup target name or URL.
    pub destination: Option<String>,
    pub refspecs: Vec<String>,
    pub force: bool,
    /// Values of `--force-with-lease`; an empty string is the bare option.
    pub force_with_lease: Vec<String>,
    pub delete: bool,
    pub all: bool,
    pub tags: bool,
    pub follow_tags: bool,
    pub set_upstream: bool,
    pub no_verify: bool,
    pub atomic: bool,
    pub push_options: Vec<String>,
    pub dry_run: bool,
    /// Plan ID that the user accepted.
    pub confirm: Option<String>,
    /// Keep replaced commits only in this clone.
    pub local_rescue_only: bool,
    /// Remove sensitive history: no rescue refs, encrypted local backup required.
    pub purge_sensitive: bool,
    pub allow_public: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    pub id: String,
    pub destination: String,
    pub url: String,
    pub provider: String,
    pub visibility: Visibility,
    pub changes: Vec<RefChange>,
    pub destructive: bool,
    pub purge_sensitive: bool,
    /// Where replaced commits are kept: `remote`, `local`, `encrypted_backup` or `none_needed`.
    pub rescue: &'static str,
    /// For a purge: whether gm can decrypt the backup again to test it. When it cannot, nobody
    /// has checked that the only remaining copy is readable.
    pub backup_verifiable: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PushOutcome {
    pub plan: Plan,
    pub up_to_date: bool,
    pub dry_run: bool,
    pub scan: Option<ScanReport>,
    pub operation: Option<Operation>,
    pub parts: usize,
    pub verified: bool,
    pub purge_report: Option<PurgeReport>,
    /// The destination is the primary, so backups should follow.
    pub is_primary: bool,
    pub warnings: Vec<String>,
    /// Whether the commits exist outside of this computer. Absent if nothing was sent.
    pub replication: Option<Replication>,
}

impl PushOutcome {
    /// On some networks a push ends on this computer, which nobody would expect of a push.
    async fn follow(&mut self, ctx: &Ctx, dest: &Dest) {
        let r = copies::after_push(ctx, dest.provider.as_ref(), &dest.url).await;
        let elsewhere = dest.provider.descriptor().kind == Kind::Decentralized;
        let missing = match r.state {
            CopyState::LocalOnly if elsewhere => "the commits are only on this computer",
            CopyState::Waiting => "nobody else has said yet that they have the commits",
            CopyState::Failed => "it is not known whether anybody else got the commits",
            _ => "",
        };
        if !missing.is_empty() {
            self.warnings.push(format!("{missing}: {}", r.detail));
        }
        self.replication = Some(r);
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PurgeReport {
    pub encrypted_backup: String,
    pub removed_commits: usize,
    /// Refs on the same remote that still contain removed commits.
    pub remaining_remote_refs: Vec<String>,
    /// Refs whose commits are not in this clone and could not be checked.
    pub unchecked_remote_refs: Vec<String>,
    pub local_refs: Vec<String>,
    /// Backup targets and what is known about them.
    pub other_targets: Vec<serde_json::Value>,
    pub required_actions: Vec<String>,
}

pub async fn resolve_destination(
    ctx: &Ctx,
    registry: &Registry,
    repo: &Repo,
    name: Option<&str>,
) -> Result<(Dest, Visibility, bool)> {
    let config = repo.config()?;
    let remotes: Vec<String> = repo.git.ok(["remote"]).await?.lines().map(str::to_owned).collect();
    let name = match name {
        Some(n) => n.to_owned(),
        None => default_remote(repo).await?.unwrap_or_else(|| config.primary.clone()),
    };
    let mut declared = Visibility::Unknown;
    let mut is_primary = false;
    let mut configured = None;
    let checked = async |raw: &str| {
        RemoteUrl::parse(raw, &ctx.config.security.allowed_schemes)?;
        repo.git.resolve_url(raw).await
    };
    let (raw, push_arg) = if remotes.contains(&name) {
        if repo.git.config_get(&format!("remote.{name}.mirror")).await?.as_deref() == Some("true") {
            return Err(GmError::new(
                ErrorCode::Unsupported,
                format!("remote {name} is a mirror remote, which deletes refs implicitly"),
            )
            .hint(format!(
                "run `git config unset remote.{name}.mirror`, or add it with `gm backup add`"
            )));
        }
        is_primary = name == config.primary;
        if is_primary {
            declared = config.primary_visibility;
        }
        (repo.remote_url(&name).await?, name.clone())
    } else if let Some(b) = config.backups.iter().find(|b| b.name == name) {
        declared = b.visibility;
        configured = Some(b.url.clone());
        let url = checked(&b.url).await?;
        (url.clone(), url)
    } else if name.contains(['/', ':']) {
        configured = Some(name.clone());
        let url = checked(&name).await?;
        (url.clone(), url)
    } else {
        return Err(
            GmError::new(ErrorCode::NotFound, format!("no such remote or backup target: {name}"))
                .hint("`gm remote -v` and `gm backup list` show the configured destinations"),
        );
    };
    let url = RemoteUrl::parse(&raw, &ctx.config.security.allowed_schemes)?;
    if let Some(b) = config
        .backups
        .iter()
        .find(|b| b.url == raw || configured.as_ref() == Some(&b.url))
        && declared == Visibility::Unknown
    {
        declared = b.visibility;
    }
    let provider = registry.for_url(&url)?;
    Ok((
        Dest {
            name,
            provider,
            url,
            push_arg,
        },
        declared,
        is_primary,
    ))
}

async fn current_branch(repo: &Repo) -> Result<Option<String>> {
    let out = repo.git.output(["symbolic-ref", "--quiet", "HEAD"]).await?;
    Ok(out.ok().then(|| out.text().trim().to_owned()))
}

/// Git's own order for the default push destination.
async fn default_remote(repo: &Repo) -> Result<Option<String>> {
    let branch = current_branch(repo).await?;
    let short = branch.as_deref().and_then(|b| b.strip_prefix("refs/heads/"));
    let mut keys = vec![];
    if let Some(b) = short {
        keys.push(format!("branch.{b}.pushRemote"));
    }
    keys.push("remote.pushDefault".into());
    if let Some(b) = short {
        keys.push(format!("branch.{b}.remote"));
    }
    for k in keys {
        if let Some(v) = repo.git.config_get(&k).await? {
            return Ok(Some(v));
        }
    }
    Ok(None)
}

struct Update {
    source: Option<String>,
    change: RefChange,
}

fn non_fast_forward(names: &[String]) -> GmError {
    GmError::new(ErrorCode::Rejected, format!("not a fast-forward: {}", names.join(", ")))
        .cause("the remote has commits that the pushed commits do not contain")
        .hint("fetch and integrate them. To replace them on purpose, use --force-with-lease; gm then saves the old commits first")
}

async fn make_updates(repo: &Repo, dest: &Dest, remote: &Refs, r: &PushRequest) -> Result<Vec<Update>> {
    for s in &r.refspecs {
        if s.starts_with('-') || s.contains(['\n', '\0']) {
            return err(ErrorCode::Usage, format!("invalid refspec: {s:?}"));
        }
    }
    let updates = if dest.is_native() {
        updates_from_git(repo, dest, remote, r).await?
    } else {
        updates_from_refspecs(repo, remote, r).await?
    };
    for u in &updates {
        check_ref_name(&u.change.name)?;
    }
    Ok(updates)
}

/// Lets Git resolve refspecs and `push.default`.
async fn updates_from_git(repo: &Repo, dest: &Dest, remote: &Refs, r: &PushRequest) -> Result<Vec<Update>> {
    let mut args: Vec<String> = [
        "push",
        "--dry-run",
        "--porcelain",
        "--no-verify",
        "--recurse-submodules=no",
    ]
    .map(Into::into)
    .into();
    for (on, flag) in [
        (r.force || r.purge_sensitive, "--force"),
        (r.delete, "--delete"),
        (r.all, "--all"),
        (r.tags, "--tags"),
        (r.follow_tags, "--follow-tags"),
        // Accepted here so that a branch without upstream can be pushed with -u.
        (r.set_upstream, "--set-upstream"),
    ] {
        if on {
            args.push(flag.into());
        }
    }
    for l in &r.force_with_lease {
        args.push(if l.is_empty() {
            "--force-with-lease".into()
        } else {
            format!("--force-with-lease={l}")
        });
    }
    args.push("--".into());
    args.push(dest.push_arg.clone());
    args.extend(r.refspecs.iter().cloned());
    let out = repo.git.cmd(args).output().await?;
    let results = transfer::parse_porcelain(&out.text());
    let refused: Vec<_> = results.iter().filter(|x| x.flag == '!').collect();
    if !refused.is_empty() {
        if refused.iter().any(|x| x.summary.contains("stale info")) {
            return Err(GmError::new(
                ErrorCode::RemoteChanged,
                "the remote is not in the state that --force-with-lease expects",
            )
            .details(serde_json::json!({ "refused": refused }))
            .hint("fetch and review the remote commits, then retry"));
        }
        let names: Vec<String> = refused.iter().map(|x| x.name.clone()).collect();
        return Err(non_fast_forward(&names).details(serde_json::json!({ "refused": refused })));
    }
    if !out.ok() {
        return Err(git_error("git push --dry-run", &out.stderr).target(&dest.name));
    }
    let mut updates = vec![];
    for x in results.into_iter().filter(|x| x.flag != '=') {
        let new = if x.flag == '-' {
            None
        } else {
            Some(
                repo.git
                    .rev_parse(&x.source)
                    .await?
                    .ok_or_else(|| GmError::new(ErrorCode::GitFailed, format!("cannot resolve {}", x.source)))?,
            )
        };
        updates.push(update(repo, remote, x.name, new, Some(x.source)).await?);
    }
    Ok(updates)
}

async fn update(
    repo: &Repo,
    remote: &Refs,
    name: String,
    new: Option<String>,
    source: Option<String>,
) -> Result<Update> {
    let old = remote.get(&name).cloned();
    let destructive = is_destructive(repo, &name, old.as_deref(), new.as_deref()).await?;
    Ok(Update {
        source: source.filter(|s| !s.is_empty()),
        change: RefChange {
            name,
            old,
            new,
            destructive,
        },
    })
}

/// Remote helpers do not support `--dry-run` reliably, so only plain refspecs are accepted.
async fn updates_from_refspecs(repo: &Repo, remote: &Refs, r: &PushRequest) -> Result<Vec<Update>> {
    let mut wanted: Vec<(bool, String, String)> = vec![];
    if r.all {
        wanted.extend(
            repo.git
                .local_refs("refs/heads/")
                .await?
                .into_keys()
                .map(|n| (r.force, n.clone(), n)),
        );
    }
    if r.tags {
        wanted.extend(
            repo.git
                .local_refs("refs/tags/")
                .await?
                .into_keys()
                .map(|n| (r.force, n.clone(), n)),
        );
    }
    let head = current_branch(repo).await?;
    if r.refspecs.is_empty() && !r.all && !r.tags {
        let b = head
            .clone()
            .ok_or_else(|| GmError::new(ErrorCode::Usage, "HEAD is detached; name the branch to push"))?;
        wanted.push((r.force, b.clone(), b));
    }
    for spec in &r.refspecs {
        let (plus, body) = spec.strip_prefix('+').map_or((false, spec.as_str()), |b| (true, b));
        if body.contains('*') {
            return err(
                ErrorCode::Unsupported,
                "wildcard refspecs are not supported for this kind of remote; use --all or --tags",
            );
        }
        let (source, target) = match body.split_once(':') {
            Some((s, d)) => (s.to_owned(), d.to_owned()),
            None if r.delete => (String::new(), body.to_owned()),
            None => (body.to_owned(), String::new()),
        };
        let full_source = if source.is_empty() {
            String::new()
        } else if source == "HEAD" && target.is_empty() {
            head.clone()
                .ok_or_else(|| GmError::new(ErrorCode::Usage, "HEAD is detached; name the target branch"))?
        } else {
            repo.git
                .ok([
                    "rev-parse",
                    "--symbolic-full-name",
                    "--verify",
                    "--end-of-options",
                    &source,
                ])
                .await
                .ok()
                .filter(|s| !s.is_empty())
                .unwrap_or(source)
        };
        let full_target = if target.is_empty() {
            full_source.clone()
        } else if target.starts_with("refs/") {
            target
        } else if remote.contains_key(&format!("refs/tags/{target}")) || full_source.starts_with("refs/tags/") {
            format!("refs/tags/{target}")
        } else {
            format!("refs/heads/{target}")
        };
        wanted.push((plus || r.force, full_source, full_target));
    }
    let mut updates = vec![];
    let mut refused = vec![];
    for (force, source, name) in wanted {
        let new = if source.is_empty() {
            None
        } else {
            Some(
                repo.git
                    .rev_parse(&source)
                    .await?
                    .ok_or_else(|| GmError::new(ErrorCode::NotFound, format!("no such commit or ref: {source}")))?,
            )
        };
        if new.is_none() && !remote.contains_key(&name) {
            return err(ErrorCode::NotFound, format!("{name} does not exist on the remote"));
        }
        if new.is_some() && remote.get(&name) == new.as_ref() {
            continue;
        }
        let u = update(repo, remote, name, new, Some(source)).await?;
        if u.change.destructive
            && u.change.new.is_some()
            && !force
            && r.force_with_lease.is_empty()
            && !r.purge_sensitive
        {
            refused.push(u.change.name.clone());
        }
        updates.push(u);
    }
    if refused.is_empty() {
        Ok(updates)
    } else {
        Err(non_fast_forward(&refused))
    }
}

fn plan_id(url: &str, mode: &str, changes: &[RefChange]) -> String {
    let mut h = Sha256::new();
    h.update(format!("gm-plan-1\0{url}\0{mode}\0"));
    let mut list: Vec<String> = changes
        .iter()
        .map(|c| {
            format!(
                "{}\0{}\0{}\0",
                c.name,
                c.old.as_deref().unwrap_or("-"),
                c.new.as_deref().unwrap_or("-")
            )
        })
        .collect();
    list.sort();
    list.iter().for_each(|l| h.update(l));
    hex::encode(&h.finalize()[..8])
}

pub(crate) fn exposure(
    primary: Visibility,
    target: policy::Seen,
    allowed: bool,
    name: &str,
    warnings: &mut Vec<String>,
) -> Result<()> {
    if primary == Visibility::Unknown && target.visibility == Visibility::Unknown {
        warnings.push(format!("gm does not know whether {name} is private; set it with `gm config set primary_visibility` or `gm backup add --visibility`"));
        return Ok(());
    }
    policy::check_exposure(primary, target, allowed, name).map(drop)
}

pub async fn run(ctx: &Ctx, registry: &Registry, repo: &Repo, r: &PushRequest) -> Result<PushOutcome> {
    let _lock = repo.lock(&ctx.paths).await?;
    let mut warnings = vec![];
    for id in journal::recover(ctx, repo).await? {
        warnings.push(format!(
            "operation {id} was interrupted earlier; see `gm history show {id}`"
        ));
    }
    let (mut dest, declared, is_primary) = resolve_destination(ctx, registry, repo, r.destination.as_deref()).await?;
    let d = dest.provider.descriptor();
    require_enabled(ctx, d)?;
    d.require(Capability::Push)?;
    dest.provider.check_address(&dest.url)?;
    let cooldown = crate::cooldown::Cooldown::for_url(ctx, d, &dest.url);
    cooldown.check()?;
    let stage = if stage::is_stored(&dest.url) {
        let objects = repo.common_dir.join("objects");
        let mut s = Stage::open(ctx, &repo.git, Some(&objects), &dest.url)
            .await
            .map_err(|e| e.target(&dest.name))
            .inspect_err(|e| cooldown.note(e))?;
        warnings.append(&mut s.notes);
        Some(s)
    } else {
        None
    };
    // Everything that reads or changes the destination goes through this one. Questions about
    // other remotes use `repo`, which knows nothing about the stage.
    let via = &stage.as_ref().map_or_else(|| repo.clone(), |s| s.redirect_repo(repo));
    if let Some(s) = &stage
        && dest.push_arg != dest.url.as_str()
    {
        let used = via
            .git
            .output(["remote", "get-url", "--push", "--", &dest.push_arg])
            .await?;
        if used.text().trim() != s.at().as_str() {
            dest.push_arg = dest.url.as_str().into();
        }
    }
    let remote = transfer::read_refs(via, &dest)
        .await
        .inspect_err(|e| cooldown.note(e))?;
    let updates = make_updates(via, &dest, &remote, r).await?;
    let changes: Vec<RefChange> = updates.iter().map(|u| u.change.clone()).collect();
    let destructive = changes.iter().any(|c| c.destructive);
    if destructive {
        d.require(Capability::ForcePush)?;
        if changes.iter().any(|c| c.new.is_none()) {
            d.require(Capability::BranchDelete)?;
        }
    }
    let reviews: Vec<&str> = changes
        .iter()
        .map(|c| c.name.as_str())
        .filter(|n| transfer::is_review_ref(n))
        .collect();
    if !reviews.is_empty() {
        warnings.push(format!(
            "{} creates a review on the service; the ref itself never appears there, so gm cannot read the result back",
            reviews.join(", ")
        ));
    }
    if changes.iter().any(|c| c.name.starts_with("refs/tags/")) {
        d.require(Capability::Tags)?;
    }
    if r.purge_sensitive && !destructive && !changes.is_empty() {
        return err(
            ErrorCode::Usage,
            "--purge-sensitive removes commits, but this push would not remove any",
        );
    }

    let seen = policy::visibility(ctx, dest.provider.as_ref(), &dest.url, declared, &mut warnings).await;
    policy::refuse_private(d, seen.visibility, &dest.name)?;
    let visibility = seen.visibility;
    if !is_primary && changes.iter().any(|c| c.new.is_some()) {
        let config = repo.config()?;
        if repo.remote_url(&config.primary).await.is_ok() {
            let primary = policy::primary_visibility(ctx, registry, repo, &config, &mut warnings).await?;
            exposure(primary, seen, r.allow_public, &dest.name, &mut warnings)?;
        }
    }

    let rescue = match (destructive, r.purge_sensitive, r.local_rescue_only) {
        (false, ..) => "none_needed",
        (_, true, _) => "encrypted_backup",
        (_, _, true) => "local",
        _ => "remote",
    };
    let backup_verifiable = r.purge_sensitive.then(|| crate::backup::can_decrypt(ctx));
    // Accepting a purge without a tested backup is a different decision.
    let mode = match backup_verifiable {
        Some(false) => "encrypted_backup_untested",
        _ => rescue,
    };
    let plan = Plan {
        id: plan_id(dest.url.as_str(), mode, &changes),
        destination: dest.name.clone(),
        url: dest.url.display(),
        provider: d.id.into(),
        visibility,
        changes: changes.clone(),
        destructive,
        purge_sensitive: r.purge_sensitive,
        rescue,
        backup_verifiable,
    };
    if backup_verifiable == Some(false) {
        warnings.push("the private backup key is not available here, so nobody can check that the backup made before the purge is readable; make it available, or accept the risk by confirming this plan".into());
    }
    let mut outcome = PushOutcome {
        plan,
        up_to_date: changes.is_empty(),
        dry_run: r.dry_run,
        scan: None,
        operation: None,
        parts: 0,
        verified: false,
        purge_report: None,
        is_primary,
        warnings,
        replication: None,
    };
    if changes.is_empty() {
        outcome.verified = true;
        if let (Some(s), true, false) = (&stage, r.purge_sensitive, r.dry_run) {
            // The refs are clean already, but older copies may still hold what was purged.
            let taint = Taint::load(ctx, repo)?;
            outcome.warnings.extend(s.purge_older(ctx, repo, &taint).await?);
        }
        if r.set_upstream && !r.dry_run {
            set_upstream(repo, &dest, r, &[]).await?;
        }
        if !r.dry_run {
            outcome.follow(ctx, &dest).await;
        }
        return Ok(outcome);
    }

    let new: Refs = changes
        .iter()
        .filter_map(|c| Some((c.name.clone(), c.new.clone()?)))
        .collect();
    Taint::load(ctx, repo)?.refuse(repo, &new, "the push").await?;
    if !new.is_empty() {
        let include: Vec<String> = new.values().cloned().collect();
        // A purge checks the whole history again, not only the new part.
        let exclude = if r.purge_sensitive {
            vec![]
        } else {
            repo.git.existing(remote.values()).await?
        };
        let names: Vec<String> = new.keys().cloned().collect();
        let mut report = scan::scan(
            ctx,
            repo,
            &scan::ScanRequest {
                include: &include,
                exclude: &exclude,
                ref_names: &names,
                exposes: visibility.exposes(),
                lfs: match d.support(Capability::Lfs) {
                    Support::No(_) => LfsMode::Pointers,
                    _ => LfsMode::Files {
                        fetch_from: Some(repo.config()?.primary),
                    },
                },
            },
        )
        .await?;
        outcome.warnings.append(&mut report.warnings);
        if report.lfs_pointers > 0 {
            lfs_notice(d, &report)?;
        }
        scan::verdict(ctx, &report).map_err(|e| e.target(&dest.name))?;
        outcome.scan = Some(report);
    }
    if r.dry_run {
        return Ok(outcome);
    }
    if (destructive || r.purge_sensitive) && r.confirm.as_deref() != Some(outcome.plan.id.as_str()) {
        let stale = r.confirm.is_some();
        return Err(GmError::new(
            ErrorCode::ConfirmationRequired,
            if stale {
                "the confirmation does not match this plan; the remote or the local refs changed"
            } else {
                "this push replaces or deletes commits on the remote and needs confirmation"
            },
        )
        .target(&dest.name)
        .details(serde_json::json!({ "plan": outcome.plan, "stale_confirmation": stale }))
        .hint(format!(
            "review the plan, then repeat the command with --confirm {}",
            outcome.plan.id
        )));
    }

    let kind = if r.purge_sensitive { "purge" } else { "push" };
    let mut journal = Journal::begin(ctx, repo, kind, &dest.name, &dest.url.display(), changes.clone())?;
    let options = Options {
        remote_rescue: !r.local_rescue_only,
        no_rescue: r.purge_sensitive,
        no_verify: r.no_verify,
        atomic: r.atomic,
        push_options: r.push_options.clone(),
    };
    let files = outcome.scan.as_ref().map_or(&[][..], |s| &s.lfs_files);
    let server = match dest.push_arg.as_str() {
        name if name != dest.url.as_str() => lfs::Server::Remote(name),
        _ => lfs::Server::Url(&dest.url),
    };
    let sent = match &stage {
        Some(s) => s.upload_lfs(repo, files).await,
        None => lfs::push(&repo.git, server, files).await,
    };
    if let Err(e) = sent {
        journal.step("upload_lfs_files", false, Some(e.to_string()))?;
        journal.finish(Status::Failed, Some(&e))?;
        return Err(e.target(&dest.name));
    }
    if !files.is_empty() {
        journal.step("upload_lfs_files", true, Some(format!("{} file(s)", files.len())))?;
    }
    let result = if r.purge_sensitive {
        purge(
            ctx,
            via,
            &dest,
            stage.as_ref(),
            &remote,
            &changes,
            &options,
            &mut journal,
        )
        .await
        .map(|(a, p)| (a, Some(p)))
    } else {
        let done = transfer::apply(ctx, via, &dest, &remote, &changes, &options, &mut journal).await;
        match done {
            Ok(a) => store(ctx, stage.as_ref(), None, a, &mut journal)
                .await
                .map(|a| (a, None)),
            Err(e) => Err(e),
        }
    };
    match result {
        Ok((applied, report)) => {
            outcome.parts = applied.parts;
            outcome.verified = applied.verified;
            outcome.warnings.extend(applied.warnings);
            outcome.purge_report = report;
            if r.set_upstream {
                set_upstream(repo, &dest, r, &updates).await?;
            }
            let status = if applied.verified {
                Status::Succeeded
            } else {
                Status::Partial
            };
            outcome.operation = Some(journal.finish(status, None)?);
            outcome.follow(ctx, &dest).await;
            Ok(outcome)
        }
        Err(e) => {
            cooldown.note(&e);
            let id = journal.op.id.clone();
            journal.finish(transfer::failed_status(&e), Some(&e))?;
            let mut details = e.details.clone().unwrap_or_else(|| serde_json::json!({}));
            if let Some(o) = details.as_object_mut() {
                o.insert("operation".into(), id.into());
            }
            Err(e.details(details))
        }
    }
}

fn lfs_notice(d: &crate::provider::Descriptor, report: &ScanReport) -> Result<()> {
    if let Support::No(reason) = d.support(Capability::Lfs) {
        return Err(GmError::new(
            ErrorCode::Unsupported,
            format!(
                "the push contains {} Git LFS pointer(s), but {} cannot store LFS files",
                report.lfs_pointers, d.name
            ),
        )
        .cause(reason)
        .hint("clones from this service would miss the file contents; use a service with LFS support"));
    }
    Ok(())
}

async fn set_upstream(repo: &Repo, dest: &Dest, r: &PushRequest, updates: &[Update]) -> Result<()> {
    let mut pairs: Vec<(String, String)> = updates
        .iter()
        .filter(|u| u.change.new.is_some())
        .filter_map(|u| Some((u.source.clone()?, u.change.name.clone())))
        .collect();
    if pairs.is_empty() && r.refspecs.len() <= 1 {
        // Already up to date: the branch still gets its upstream, as with Git.
        let head = current_branch(repo).await?;
        let spec = r
            .refspecs
            .first()
            .map(String::as_str)
            .unwrap_or("HEAD")
            .trim_start_matches('+');
        let (s, t) = spec.split_once(':').unwrap_or((spec, spec));
        let full = |x: &str| {
            if x == "HEAD" {
                head.clone()
            } else if x.starts_with("refs/") {
                Some(x.to_owned())
            } else {
                Some(format!("refs/heads/{x}"))
            }
        };
        if let (Some(s), Some(t)) = (full(s), full(t)) {
            pairs.push((s, t));
        }
    }
    for (source, name) in pairs {
        let source = repo
            .git
            .ok(["rev-parse", "--symbolic-full-name", &source])
            .await
            .unwrap_or_default();
        if let (Some(branch), true) = (source.strip_prefix("refs/heads/"), name.starts_with("refs/heads/")) {
            repo.git
                .ok(["config", "--local", &format!("branch.{branch}.remote"), &dest.push_arg])
                .await?;
            repo.git
                .ok(["config", "--local", &format!("branch.{branch}.merge"), &name])
                .await?;
        }
    }
    Ok(())
}

/// Uploads the result when the destination is a stage. Until then the storage is unchanged.
pub(crate) async fn store(
    ctx: &Ctx,
    stage: Option<&Stage>,
    taint: Option<(&Repo, &Taint)>,
    mut applied: transfer::Applied,
    journal: &mut Journal,
) -> Result<transfer::Applied> {
    let Some(stage) = stage else { return Ok(applied) };
    if !applied.verified {
        let e = GmError::new(
            ErrorCode::Internal,
            "the prepared state is not the planned one; nothing was uploaded",
        );
        journal.step("upload", false, Some(e.to_string()))?;
        return Err(e);
    }
    match stage.commit(ctx, taint).await {
        Ok(notes) => {
            applied.warnings.extend(notes);
            journal.step("upload", true, None)?;
            Ok(applied)
        }
        Err(e) => {
            journal.step("upload", false, Some(e.to_string()))?;
            Err(e)
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn purge(
    ctx: &Ctx,
    repo: &Repo,
    dest: &Dest,
    stage: Option<&Stage>,
    remote: &Refs,
    changes: &[RefChange],
    options: &Options,
    journal: &mut Journal,
) -> Result<(transfer::Applied, PurgeReport)> {
    let old: Vec<(String, String)> = changes
        .iter()
        .filter(|c| c.destructive)
        .filter_map(|c| Some((c.name.clone(), c.old.clone()?)))
        .collect();
    let id = journal.op.id.clone();
    if repo.git.is_shallow().await? {
        return Err(crate::backup::shallow_error());
    }
    // The old commits are needed locally for the backup. These refs are removed afterwards.
    let pins = transfer::pin_remote_commits(repo, dest.url.as_str(), &old, &format!("refs/gm/purge/{id}")).await?;
    let extra: Refs = old.iter().cloned().collect();
    let backup = crate::backup::create(ctx, repo, &extra, "before removing sensitive history", true).await;
    let removed = match &backup {
        Ok(_) => {
            let include: Vec<String> = old.iter().map(|(_, o)| o.clone()).collect();
            let mut exclude: Vec<String> = changes.iter().filter_map(|c| c.new.clone()).collect();
            if changes.iter().any(|c| c.new.is_none()) {
                // A deleted branch shares history with others. Only what no ordinary branch
                // on the remote keeps counts as removed.
                let prefix = &ctx.config.backup.rescue_prefix;
                let kept = remote
                    .iter()
                    .filter(|(n, _)| n.starts_with("refs/heads/") || n.starts_with("refs/tags/"))
                    .filter(|(n, _)| !changes.iter().any(|c| c.name == **n) && !transfer::is_rescue_ref(prefix, n))
                    .map(|(_, o)| o);
                exclude.extend(repo.git.existing(kept).await?);
            }
            removed_objects(repo, &include, &exclude).await
        }
        Err(_) => Ok(Default::default()),
    };
    for p in &pins {
        repo.git.delete_ref(p).await?;
    }
    let backup = backup.map_err(|e| {
        let mut e = e;
        e.message = format!("{}; the sensitive history was not touched", e.message);
        e
    })?;
    let (removed, files) = removed?;
    let gone: Vec<(String, String)> = files.iter().map(|(o, p)| (o.clone(), p.clone())).collect();
    let had_lfs = !lfs::pointers_in(&repo.git, &gone).await?.is_empty();
    journal.op.backup = Some(backup.id.clone());
    journal.step("create_encrypted_backup", true, Some(backup.verified.clone()))?;

    // Recorded first: even if this process dies, no later step may copy these commits.
    Taint::add(ctx, repo, &id, &removed, files)?;
    let mut done = transfer::apply(ctx, repo, dest, remote, changes, options, journal).await;
    if let (Ok(a), Some(_)) = (&done, stage) {
        let taint = Taint::load(ctx, repo)?;
        done = store(ctx, stage, Some((repo, &taint)), a.clone(), journal).await;
    }
    let applied = match done {
        Ok(a) => a,
        Err(e) => {
            let now = match stage {
                Some(_) => stage::refs(ctx, &repo.git, &dest.url).await,
                None => repo.git.ls_remote_all(dest.url.as_str()).await,
            };
            let unchanged = now.is_ok_and(|now| now == *remote);
            if unchanged {
                Taint::remove(ctx, repo, &id)?;
            }
            return Err(e);
        }
    };
    let taint = Taint::load(ctx, repo)?;
    // Pull requests and notes can keep the old commits too.
    let (remaining, unchecked) = match repo.git.ls_remote_all(dest.url.as_str()).await {
        Ok(after) => {
            let (hit, unknown) = taint.affected(repo, &after).await?;
            (hit, summarize(unknown))
        }
        Err(_) => (vec![], vec!["(the remote could not be read)".into()]),
    };
    let (local, _) = taint.affected(repo, &repo.git.local_refs("refs/").await?).await?;
    let mut others = vec![];
    for b in &repo.config()?.backups {
        if b.name == dest.name || b.url == dest.url.as_str() {
            continue;
        }
        let state = crate::sync::load_state(ctx, repo, &b.name)?;
        let known: Refs = state.map(|s| s.refs).unwrap_or_default();
        let (hit, _) = taint.affected(repo, &known).await?;
        let bundles = b.url.starts_with(crate::bundle_remote::SCHEME);
        others.push(serde_json::json!({
            "target": b.name,
            "keeps_old_bundles": bundles,
            "contains_removed_commits": if known.is_empty() { None } else { Some(!hit.is_empty()) },
            "refs": hit,
            "based_on": "the last synchronisation recorded by gm",
        }));
    }
    let mut actions = vec![
        "Revoke and replace every exposed credential now. Removing history does not make a leaked credential safe again.".to_owned(),
        "Ask the hosting service to delete cached commits and pull-request refs; a normal push cannot remove them.".into(),
        "Assume that clones, forks, archives and decentralised networks keep the old commits. gm cannot delete those copies.".into(),
        format!("Keep or destroy the encrypted local backup {} yourself. gm never uploads it.", backup.id),
    ];
    if backup.verified != "decrypted" {
        actions.push(format!("The backup was not test-decrypted, because its private key is not available here. Check it now: `gm backup verify {} --identity-file <file>`.", backup.id));
    }
    actions.extend(crate::backup::key_notice(ctx));
    if had_lfs {
        actions.push("Removed files were stored with Git LFS. A push cannot delete them from the LFS server; delete them in the settings of the service or ask its support.".into());
    }
    if !remaining.is_empty() {
        actions.push("Clean the refs in `remaining_remote_refs` the same way.".into());
    }
    if others.iter().any(|o| o["keeps_old_bundles"] == true) {
        actions.push("Older bundles on rclone storage still contain the removed commits. `gm push <target> --purge-sensitive <refs>` deletes them.".into());
    }
    if others.iter().any(|o| o["contains_removed_commits"] != false) {
        actions.push("Repeat the purge for each backup target: `gm push <target> --purge-sensitive <refs>`. `gm sync` refuses to touch them until then.".into());
    }
    if !local.is_empty() {
        actions.push("Local refs, reflogs and other clones still contain the old commits; delete them when they are no longer needed.".into());
    }
    journal.op.note = Some("removed commits are blocked from later pushes and synchronisation".into());
    Ok((
        applied,
        PurgeReport {
            encrypted_backup: backup.id,
            removed_commits: removed.len(),
            remaining_remote_refs: remaining,
            unchecked_remote_refs: unchecked,
            local_refs: local,
            other_targets: others,
            required_actions: actions,
        },
    ))
}

/// Commits that only `old` has, and the files that appear nowhere in `new`.
async fn removed_objects(
    repo: &Repo,
    old: &[String],
    new: &[String],
) -> Result<(Vec<String>, BTreeMap<String, String>)> {
    let commits = repo.git.commits(old, new).await?;
    // `rev-list --objects` may repeat files that older parts of `new` have, so compare exactly.
    let kept: HashSet<String> = if new.is_empty() {
        HashSet::new()
    } else {
        repo.git
            .new_objects(new, &[])
            .await?
            .into_iter()
            .map(|(o, _)| o)
            .collect()
    };
    let mut gone: BTreeMap<String, String> = repo
        .git
        .new_objects(old, new)
        .await?
        .into_iter()
        .filter(|(o, _)| !kept.contains(o))
        .collect();
    let list: Vec<String> = gone.keys().cloned().collect();
    if !list.is_empty() {
        for (oid, kind, size) in repo.git.object_info(&list).await? {
            // An empty file says nothing and is in many repositories.
            if kind != "blob" || size == 0 {
                gone.remove(&oid);
            }
        }
    }
    Ok((commits, gone))
}

/// Branches and tags by name, other refs only as a number: there can be thousands of them.
fn summarize(names: Vec<String>) -> Vec<String> {
    let mut other: BTreeMap<String, usize> = BTreeMap::new();
    let mut out = vec![];
    for n in names {
        if n.starts_with("refs/heads/") || n.starts_with("refs/tags/") {
            out.push(n);
        } else {
            let kind = n.split('/').take(2).collect::<Vec<_>>().join("/");
            *other.entry(kind).or_default() += 1;
        }
    }
    out.extend(other.into_iter().map(|(k, n)| format!("{k}/* ({n} refs)")));
    out
}
