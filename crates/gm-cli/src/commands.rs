//! One function per gm command.

use crate::App;
use crate::args::*;
use crate::output::{self, Reply, row, short, table};
use crate::providers::{self, need_flag};
use crate::{delegate, doctor};
use gm_core::archive;
use gm_core::backup;
use gm_core::config::{self, BackupTarget, GlobalConfig, RepoConfig, Versioned, Visibility};
use gm_core::copies::CopyState;
use gm_core::error::{ErrorCode, GmError, Result, err};
use gm_core::fsutil;
use gm_core::git::{Git, Repo};
use gm_core::journal::{self, Operation};
use gm_core::paths::validate_name;
use gm_core::policy;
use gm_core::provider::{Capability, CreateRepo, Provider, RepoInfo, is_enabled, require_enabled};
use gm_core::push::{self, PushOutcome, PushRequest};
use gm_core::rebuild::{self, RebuildRequest};
use gm_core::remote_url::RemoteUrl;
use gm_core::restore;
use gm_core::retired;
use gm_core::scan;
use gm_core::sync::{self, CompareRequest, SyncReport, SyncRequest, TargetStatus};
use serde_json::{Value, json};
use std::io::{IsTerminal, Read, Write};
use std::path::Path;
use std::sync::Arc;

pub async fn dispatch(app: &App, command: Command) -> Result<Reply> {
    match command {
        Command::Init(a) => delegate::run(app, "init", a.args).await,
        Command::Clone(a) => delegate::run(app, "clone", a.args).await,
        Command::Add(a) => delegate::run(app, "add", a.args).await,
        Command::Commit(a) => delegate::run(app, "commit", a.args).await,
        Command::Pull(a) => delegate::run(app, "pull", a.args).await,
        Command::Fetch(a) => delegate::run(app, "fetch", a.args).await,
        Command::Status(a) => delegate::run(app, "status", a.args).await,
        Command::Branch(a) => delegate::run(app, "branch", a.args).await,
        Command::Remote(a) => delegate::run(app, "remote", a.args).await,
        Command::Log(a) => delegate::run(app, "log", a.args).await,
        Command::Push(a) => push(app, a).await,
        Command::Sync(a) => sync_command(app, a).await,
        Command::Restore(a) => restore_command(app, a).await,
        Command::History { command, limit } => history(app, command, limit).await,
        Command::Config(c) => config_command(app, c).await,
        Command::Auth(c) => providers::auth(app, c).await,
        Command::Account(c) => providers::account(app, c).await,
        Command::Repo(c) => repo_command(app, c).await,
        Command::Provider(c) => providers::provider(app, c).await,
        Command::Backup(c) => backup_command(app, c).await,
        Command::Primary(c) => primary_command(app, c).await,
        Command::Doctor { online } => doctor::run(app, online).await,
        Command::Scan(a) => scan_command(app, a).await,
        Command::Archive(c) => archive_command(app, c).await,
        Command::GitCredential { provider, action } => git_credential(app, &provider, &action),
    }
}

/// Commands that must work when the user's settings cannot be read.
pub fn repairs_config(c: &Command) -> bool {
    matches!(c, Command::Config(ConfigCommand::Path | ConfigCommand::Import { .. }))
}

async fn repo(app: &App) -> Result<Repo> {
    Repo::discover(&app.ctx, &app.cwd).await
}

fn ask(question: &str) -> Result<String> {
    let mut e = std::io::stderr().lock();
    write!(e, "{question} ")?;
    e.flush()?;
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(line.trim().to_owned())
}

async fn push(app: &App, a: PushArgs) -> Result<Reply> {
    let repo = repo(app).await?;
    let mut request = PushRequest {
        destination: a.repository,
        refspecs: a.refspec,
        force: a.force,
        force_with_lease: a.force_with_lease,
        delete: a.delete,
        all: a.all,
        tags: a.tags,
        follow_tags: a.follow_tags,
        set_upstream: a.set_upstream,
        no_verify: a.no_verify,
        atomic: a.atomic,
        push_options: a.push_options,
        dry_run: app.global.dry_run || a.short_dry_run,
        confirm: a.confirm,
        local_rescue_only: a.rescue == Rescue::Local,
        purge_sensitive: a.purge_sensitive,
        allow_public: a.allow_public,
    };
    let mut result = push::run(&app.ctx, &app.registry, &repo, &request).await;
    if let Err(e) = &result
        && e.code == ErrorCode::ConfirmationRequired
        && request.confirm.is_none()
        && app.can_ask()
        && let Some(plan) = e.details.as_ref().and_then(|d| d.get("plan"))
    {
        eprintln!("{}", output::plan_text(plan));
        if ask("Type `yes` to continue:")? != "yes" {
            return err(ErrorCode::ConfirmationRequired, "cancelled; nothing was changed");
        }
        request.confirm = plan["id"].as_str().map(Into::into);
        result = push::run(&app.ctx, &app.registry, &repo, &request).await;
    }
    let mut outcome = result?;
    let mut text = push_text(&outcome);
    let mut warnings = std::mem::take(&mut outcome.warnings);
    let has_backups = repo.config()?.backups.iter().any(|b| b.enabled);
    let mut synced = None;
    let mut error = None;
    if outcome.is_primary && has_backups && !a.no_sync && !outcome.dry_run {
        if outcome.plan.purge_sensitive {
            warnings.push("backups were not synchronised after the purge; see `purge_report.required_actions`".into());
        } else {
            let after_push = SyncRequest {
                after_push: true,
                ..Default::default()
            };
            match sync::run(&app.ctx, &app.registry, &repo, &after_push).await {
                Ok(report) => {
                    text.push_str(&sync_text(&report));
                    error = sync_error(&report).map(|mut e| {
                        e.message = format!("the push to {} succeeded, but {}", outcome.plan.destination, e.message);
                        e
                    });
                    synced = Some(report);
                }
                Err(e) => {
                    error = Some(
                        GmError::new(
                            ErrorCode::PartialFailure,
                            "the push succeeded, but the backups were not synchronised",
                        )
                        .cause(&e)
                        .hint("fix the cause; the next `gm push` or `gm sync --retry-failed` tries again"),
                    );
                }
            }
        }
    }
    if let Some(r) = &synced {
        warnings.extend(sync_warnings(r));
    }
    let mut reply = Reply::new(json!({ "push": outcome, "sync": synced }), text).warn(warnings);
    reply.error = error;
    Ok(reply)
}

fn change_lines(changes: &[journal::RefChange]) -> String {
    changes
        .iter()
        .map(|c| {
            let mark = if c.new.is_none() {
                "-"
            } else if c.destructive {
                "+"
            } else if c.old.is_none() {
                "*"
            } else {
                " "
            };
            format!(
                "  {mark} {} {} -> {}\n",
                c.name,
                short(c.old.as_deref()),
                short(c.new.as_deref())
            )
        })
        .collect()
}

fn push_text(o: &PushOutcome) -> String {
    if o.up_to_date {
        return format!("Everything up to date on {} ({}).\n", o.plan.destination, o.plan.url);
    }
    let verb = if o.dry_run { "Would push" } else { "Pushed" };
    let mut s = format!(
        "{verb} to {} ({})\n{}",
        o.plan.destination,
        o.plan.url,
        change_lines(&o.plan.changes)
    );
    if let Some(r) = &o.scan {
        s.push_str(&format!(
            "Scanned {} object(s) with {}; no secrets found.\n",
            r.objects + r.objects_cached,
            r.engine
        ));
    }
    if o.dry_run && (o.plan.destructive || o.plan.purge_sensitive) {
        s.push_str(&format!("This push needs --confirm {}\n", o.plan.id));
    }
    if let Some(op) = &o.operation
        && o.plan.destructive
    {
        s.push_str(&format!("Recorded as {}.", op.id));
        if !o.plan.purge_sensitive {
            s.push_str(&format!(" Undo locally with `gm restore --op {}`.", op.id));
        }
        s.push('\n');
    }
    if let Some(p) = &o.purge_report {
        s.push_str(&format!(
            "Removed {} commit(s). Encrypted local backup: {}\nStill to do:\n",
            p.removed_commits, p.encrypted_backup
        ));
        for a in &p.required_actions {
            s.push_str(&format!("  - {a}\n"));
        }
        for (label, list) in [
            ("remote", &p.remaining_remote_refs),
            ("unchecked remote", &p.unchecked_remote_refs),
            ("local", &p.local_refs),
        ] {
            if !list.is_empty() {
                s.push_str(&format!("  {label} refs with old commits: {}\n", list.join(", ")));
            }
        }
    }
    s
}

fn sync_text(r: &SyncReport) -> String {
    let mut s = String::new();
    for t in &r.targets {
        let state = match t.status {
            TargetStatus::Synced => format!("synchronised, {} ref(s) changed", t.changes.len()),
            TargetStatus::UpToDate => "up to date".into(),
            TargetStatus::Deferred => "not synchronised now".into(),
            TargetStatus::Waiting => "saved on this computer, WAITING for others to take it".into(),
            TargetStatus::Planned => format!(
                "would change {} ref(s)\n{}",
                t.changes.len(),
                change_lines(&t.changes).trim_end()
            ),
            _ => format!(
                "FAILED: {}",
                t.error.as_ref().map_or(String::new(), ToString::to_string)
            ),
        };
        s.push_str(&format!("Backup {}: {state}\n", t.target));
        // The answer of an ordinary server says nothing new.
        if let Some(r) = t
            .replication
            .as_ref()
            .filter(|r| r.state != CopyState::Sent || r.copies.is_some())
        {
            s.push_str(&format!(
                "  outside of this computer: {} ({})\n",
                r.state.as_str(),
                r.detail
            ));
        }
        if !t.extra_refs.is_empty() {
            s.push_str(&format!(
                "  kept, although the primary does not have them: {}\n",
                t.extra_refs.join(", ")
            ));
        }
    }
    s
}

fn sync_warnings(r: &SyncReport) -> Vec<String> {
    r.warnings
        .iter()
        .cloned()
        .chain(
            r.targets
                .iter()
                .flat_map(|t| t.warnings.iter().map(move |w| format!("{}: {w}", t.target))),
        )
        .chain(r.targets.iter().filter(|t| t.status == TargetStatus::Waiting).map(|t| {
            let detail = t.replication.as_ref().map_or("", |r| r.detail.as_str());
            format!(
                "{}: no backup yet, because nobody else has the commits: {detail}. `gm sync --status` asks again",
                t.target
            )
        }))
        .collect()
}

fn sync_error(r: &SyncReport) -> Option<GmError> {
    let failed = r.failed();
    if failed.is_empty() {
        return None;
    }
    let names: Vec<&str> = failed.iter().map(|t| t.target.as_str()).collect();
    let mut e = GmError::new(
        ErrorCode::PartialFailure,
        format!(
            "{} of {} backup target(s) failed: {}",
            failed.len(),
            r.targets.len(),
            names.join(", ")
        ),
    );
    if let Some(first) = failed[0].error.as_ref() {
        e = e.cause(first);
    }
    Some(e.hint("fix the cause shown for each target; the next `gm push` or `gm sync --retry-failed` tries again"))
}

async fn sync_command(app: &App, a: SyncArgs) -> Result<Reply> {
    let repo = repo(app).await?;
    if a.status || a.verify {
        let request = CompareRequest {
            targets: a.targets,
            offline: a.offline,
            verify: a.verify,
        };
        let list = sync::compare(&app.ctx, &app.registry, &repo, &request).await?;
        let mut rows = vec![row([
            "TARGET",
            "NOW",
            "LAST SUCCESS",
            "DIFFERENT REFS",
            "ONLY ON TARGET",
            "OUTSIDE",
        ])];
        let mut notes = String::new();
        for c in &list {
            // Offline, the last answer. A target that did not answer now must not look fine.
            let copy = c.replication.as_ref().or_else(|| {
                c.state
                    .as_ref()
                    .filter(|_| a.offline)
                    .and_then(|s| s.replication.as_ref())
            });
            let last = c
                .state
                .as_ref()
                .and_then(|s| s.last_success.clone())
                .unwrap_or_else(|| "never".into());
            rows.push(row([
                &c.target,
                c.live,
                &last,
                &c.changes.len().to_string(),
                &c.extra_refs.len().to_string(),
                copy.map_or("-", |r| r.state.as_str()),
            ]));
            if let Some(r) = copy {
                notes.push_str(&format!("{}: {}\n", c.target, r.detail));
                if let Some(t) = c.state.as_ref().and_then(|s| s.last_confirmed.as_deref()) {
                    notes.push_str(&format!("  last read back from outside: {t}\n"));
                }
            }
        }
        let mut reply = Reply::new(json!({ "targets": list }), format!("{}\n{notes}", table(&rows)));
        if a.verify {
            let state = |c: &&sync::Comparison| c.replication.as_ref().map(|r| r.state);
            reply.warnings.extend(
                list.iter()
                    .filter(|c| state(c) == Some(CopyState::Unknown))
                    .map(|c| format!("{}: nobody can confirm this copy, so do not rely on it alone", c.target)),
            );
            let bad: Vec<&str> = list
                .iter()
                .filter(|c| !matches!(state(c), Some(CopyState::Confirmed | CopyState::Unknown)))
                .map(|c| c.target.as_str())
                .collect();
            if !bad.is_empty() {
                reply.error = Some(
                    GmError::new(
                        ErrorCode::PartialFailure,
                        format!("not confirmed from outside: {}", bad.join(", ")),
                    )
                    .hint("`data.targets[].replication` and `error` have the reason of each target"),
                );
            }
        }
        return Ok(reply);
    }
    let request = SyncRequest {
        targets: a.targets,
        retry_failed: a.retry_failed,
        after_push: false,
        dry_run: app.global.dry_run,
    };
    let report = sync::run(&app.ctx, &app.registry, &repo, &request).await?;
    let mut warnings = sync_warnings(&report);
    if report.targets.is_empty() {
        warnings.push(if request.retry_failed {
            "no target needs a retry".into()
        } else {
            "no enabled backup target; add one with `gm backup add`".into()
        });
    }
    let error = sync_error(&report);
    let mut reply = Reply::new(&report, sync_text(&report)).warn(warnings);
    reply.error = error;
    Ok(reply)
}

/// A remote name, backup target or URL.
async fn any_url(app: &App, repo: Option<&Repo>, name: &str) -> Result<(RemoteUrl, Arc<dyn Provider>)> {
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
    let schemes = &app.ctx.config.security.allowed_schemes;
    let mut url = RemoteUrl::parse(&raw, schemes)?;
    if !gm_core::stage::is_stored(&url) {
        let git = match repo {
            Some(r) => r.git.clone(),
            None => Git::new(&app.ctx, &app.cwd)?,
        };
        url = RemoteUrl::parse(&git.resolve_url(&raw).await?, schemes)?;
    }
    let provider = match chosen {
        Some(id) => app.registry.get(&id)?,
        None => app.registry.for_url(&url)?,
    };
    require_enabled(&app.ctx, provider.descriptor())?;
    Ok((url, provider))
}

fn restored(r: &restore::Restored) -> Reply {
    let text = format!(
        "Restored {} ({}) from {} to the local branch {}.\nInspect it with `gm log {}`. No remote was changed.",
        r.original_ref,
        short(Some(&r.commit)),
        r.source,
        r.branch,
        r.branch
    );
    Reply::new(r, text).warn(r.warnings.clone())
}

fn restored_dir(r: &restore::RestoredDir) -> Reply {
    Reply::new(
        r,
        format!("Restored {} ref(s) from {} into {}.", r.refs.len(), r.source, r.path),
    )
    .warn(r.warnings.clone())
}

async fn restore_command(app: &App, a: RestoreArgs) -> Result<Reply> {
    let ctx = &app.ctx;
    let own = a.op.is_some() || a.from_backup.is_some() || a.from_file.is_some() || a.from_remote.is_some();
    if !own {
        if a.reference.is_some() || a.branch.is_some() || a.to.is_some() || a.identity_file.is_some() {
            return Err(GmError::new(
                ErrorCode::Usage,
                "choose a source: --op, --from-backup, --from-file or --from-remote",
            ));
        }
        if app.global.dry_run {
            return Ok(Reply::planned(format!("run git restore {}", a.git.join(" "))));
        }
        return delegate::run(app, "restore", a.git).await;
    }
    if !a.git.is_empty() {
        return Err(
            GmError::new(ErrorCode::Usage, format!("unexpected argument: {}", a.git[0]))
                .hint("paths belong to `git restore` and cannot be combined with gm's sources"),
        );
    }
    let (name, branch, id) = (a.reference.as_deref(), a.branch.as_deref(), a.identity_file.as_deref());
    let to = a.to.as_deref().map(|p| app.cwd.join(p));
    if app.global.dry_run {
        let place = to.map_or_else(|| "a new local branch".to_owned(), |t| t.display().to_string());
        return Ok(Reply::planned(format!("restore into {place}")));
    }
    if let Some(op) = &a.op {
        return Ok(restored(
            &restore::from_operation(ctx, &repo(app).await?, op, name, branch, id).await?,
        ));
    }
    if let Some(b) = &a.from_backup {
        let repo = repo(app).await?;
        return match to {
            Some(dir) => Ok(restored_dir(
                &restore::backup_to_dir(ctx, &backup::get(ctx, &repo, b)?, id, &dir).await?,
            )),
            None => Ok(restored(&restore::from_backup(ctx, &repo, b, name, branch, id).await?)),
        };
    }
    if let (Some(file), Some(dir)) = (&a.from_file, &to) {
        let meta = backup_file_meta(&app.cwd.join(file))?;
        return Ok(restored_dir(&restore::backup_to_dir(ctx, &meta, id, dir).await?));
    }
    let remote = a.from_remote.as_deref().unwrap_or_default();
    let repo = Repo::discover(ctx, &app.cwd).await;
    let (url, provider) = any_url(app, repo.as_ref().ok(), remote).await?;
    provider.before_read(ctx, &url).await?;
    let versioned = url.scheme == gm_core::bundle_remote::SCHEME;
    if (a.versions || a.at_version.is_some()) && !versioned {
        return Err(
            GmError::new(ErrorCode::Unsupported, "only storage of rclone keeps versions")
                .target(url.display())
                .hint("on other remotes, replaced and deleted commits are in the gm-rescue/ branches"),
        );
    }
    if a.versions {
        let (list, warnings) = restore::versions(ctx, &url).await?;
        let mut rows = vec![row(["VERSION", "CREATED", "SIZE", "REFS"])];
        for e in &list {
            let refs: Vec<String> = e
                .refs
                .iter()
                .map(|(n, o)| format!("{}={}", n.trim_start_matches("refs/"), &o[..12.min(o.len())]))
                .collect();
            rows.push(row([
                e.file.as_str(),
                e.created_at.as_str(),
                &e.size.to_string(),
                &refs.join(" "),
            ]));
        }
        return Ok(Reply::new(json!({ "versions": list }), table(&rows)).warn(warnings));
    }
    match to {
        Some(dir) if versioned => Ok(restored_dir(
            &restore::remote_bundle_to_dir(ctx, &url, a.at_version.as_deref(), &dir).await?,
        )),
        Some(dir) => Ok(restored_dir(&restore::remote_to_dir(ctx, &url, &dir).await?)),
        None => Ok(restored(
            &restore::from_remote(ctx, &repo?, &url, remote, name, branch).await?,
        )),
    }
}

/// The record lies next to the backup file.
fn backup_file_meta(file: &Path) -> Result<backup::Meta> {
    let name = file.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let id = name
        .strip_suffix(".bundle.age")
        .ok_or_else(|| GmError::new(ErrorCode::Usage, "expected a file that ends in .bundle.age"))?;
    let mut meta: backup::Meta = fsutil::read_json(&file.with_file_name(format!("{id}.json")))?.ok_or_else(|| {
        GmError::new(
            ErrorCode::NotFound,
            format!("{id}.json is missing next to the backup file"),
        )
        .hint("keep both files together")
    })?;
    meta.file = file.to_owned();
    Ok(meta)
}

async fn history(app: &App, command: Option<HistoryCommand>, limit: usize) -> Result<Reply> {
    let repo = repo(app).await?;
    let id = match command {
        Some(HistoryCommand::Purged) => return purged(app, &repo),
        Some(HistoryCommand::Release { id, reason }) => {
            if reason.trim().len() < 5 || scan::contains_secret(&reason) {
                return err(
                    ErrorCode::Usage,
                    "give a short reason that explains why the content is not sensitive and does not contain it",
                );
            }
            if app.global.dry_run {
                return Ok(Reply::planned(format!("allow the purged content of {id} again")));
            }
            let _lock = repo.lock(&app.ctx.paths).await?;
            let count = policy::Taint::release(&app.ctx, &repo, &id, &reason)?;
            return Ok(Reply::new(
                json!({ "id": id, "released": count, "reason": reason }),
                format!("{count} commit(s) and file(s) may be sent again."),
            ));
        }
        Some(HistoryCommand::Show { id }) => Some(id),
        None => None,
    };
    if let Some(id) = id {
        let op = journal::get(&app.ctx, &repo, &id)?;
        let mut s = format!(
            "{} {} to {} ({})\nstatus: {}\nstarted: {}\n",
            op.id,
            op.kind,
            op.target,
            op.url,
            word(&op.status),
            op.started_at
        );
        s.push_str(&change_lines(&op.changes));
        for r in &op.rescues {
            s.push_str(&format!(
                "saved {} {} in {}{}\n",
                r.original,
                short(Some(&r.commit)),
                r.local_ref.as_deref().unwrap_or("-"),
                r.remote_ref
                    .as_ref()
                    .map(|x| format!(" and {x} on the remote"))
                    .unwrap_or_default()
            ));
        }
        for x in &op.steps {
            s.push_str(&format!(
                "{} {} {}{}\n",
                x.at,
                if x.ok { "ok    " } else { "FAILED" },
                x.name,
                x.detail.as_ref().map(|d| format!(": {d}")).unwrap_or_default()
            ));
        }
        return Ok(Reply::new(&op, s));
    }
    let mut ops = journal::list(&app.ctx, &repo)?;
    ops.truncate(limit);
    let mut rows = vec![row(["OPERATION", "KIND", "TARGET", "STATUS", "REFS"])];
    rows.extend(ops.iter().map(|o: &Operation| {
        row([
            &o.id,
            &o.kind,
            &o.target,
            &word(&o.status),
            &o.changes.len().to_string(),
        ])
    }));
    let text = if ops.is_empty() {
        "gm has not changed any remote from this repository yet.".into()
    } else {
        table(&rows)
    };
    Ok(Reply::new(json!({ "operations": ops }), text))
}

fn purged(app: &App, repo: &Repo) -> Result<Reply> {
    let t = policy::Taint::load(&app.ctx, repo)?;
    let mut rows = vec![row(["OPERATION", "OBJECT", "PATH"])];
    let mut list = vec![];
    for (op, commits) in &t.operations {
        let none = Default::default();
        let files = t.objects.get(op).unwrap_or(&none);
        rows.push(row([op, &format!("{} commit(s)", commits.len()), ""]));
        rows.extend(files.iter().map(|(o, p)| row(["", &o[..12.min(o.len())], p])));
        list.push(json!({ "operation": op, "commits": commits, "files": files }));
    }
    let text = if list.is_empty() {
        "Nothing was purged from this repository.".into()
    } else {
        table(&rows)
    };
    Ok(Reply::new(json!({ "purged": list, "released": t.released }), text))
}

pub fn word(v: &impl serde::Serialize) -> String {
    serde_json::to_value(v)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn show_value(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn flatten(prefix: &str, v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Object(o) if !o.is_empty() => o.iter().for_each(|(k, v)| {
            flatten(
                &if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{prefix}.{k}")
                },
                v,
                out,
            )
        }),
        _ => out.push(format!("{prefix}={}", show_value(v))),
    }
}

async fn config_command(app: &App, c: ConfigCommand) -> Result<Reply> {
    if matches!(c, ConfigCommand::Path) {
        let p = &app.ctx.paths;
        let repo = repo(app).await.ok();
        let data = json!({
            "global_config": p.global_config(), "state": p.state, "logs": p.logs(), "cache": p.cache, "data": p.data,
            "repository_config": repo.as_ref().map(Repo::config_path),
            "local_backups": repo.as_ref().map(|r| p.repo_backups(&r.id)),
        });
        let mut lines = vec![];
        flatten("", &data, &mut lines);
        return Ok(Reply::new(data, lines.join("\n")));
    }
    if matches!(c, ConfigCommand::Migrate) {
        return migrate(app).await;
    }
    let global = match &c {
        ConfigCommand::List(s)
        | ConfigCommand::Get { scope: s, .. }
        | ConfigCommand::Set { scope: s, .. }
        | ConfigCommand::Unset { scope: s, .. }
        | ConfigCommand::Export { scope: s, .. }
        | ConfigCommand::Import { scope: s, .. } => s.global,
        ConfigCommand::Path | ConfigCommand::Migrate => false,
    };
    if global {
        config_in::<GlobalConfig>(app, &app.ctx.paths.global_config(), c)
    } else {
        let repo = repo(app)
            .await
            .map_err(|e| e.hint("add --global to use the user's settings"))?;
        config_in::<RepoConfig>(app, &repo.config_path(), c)
    }
}

async fn migrate(app: &App) -> Result<Reply> {
    let repo = repo(app).await.ok();
    let done = if app.global.dry_run {
        let local = repo.as_ref().map(Repo::config).transpose()?;
        retired::Migrated {
            changed: retired::leftovers(&app.ctx.config, local.as_ref()),
            copies: vec![],
        }
    } else {
        retired::migrate(&app.ctx, repo.as_ref()).await?
    };
    let c = &done.changed;
    let mut lines = vec![];
    for id in &c.sections {
        lines.push(format!("settings of the provider {id}: removed"));
    }
    if let Some(id) = &c.default_provider {
        lines.push(format!("default provider {id}: replaced by the normal default"));
    }
    for name in &c.targets {
        lines.push(format!("backup target {name}: turned off, its address stays"));
    }
    lines.extend(done.copies.iter().map(|p| format!("old settings: {}", p.display())));
    if lines.is_empty() {
        lines.push("The settings name no provider that gm no longer supports.".into());
    } else if app.global.dry_run {
        lines.insert(0, "Would change:".into());
    }
    let mut reply = Reply::new(
        json!({ "dry_run": app.global.dry_run, "changed": c, "previous": done.copies }),
        lines.join("\n"),
    );
    for id in &c.with_token {
        reply.warnings.push(format!(
            "gm may still have a token for {id}, so its settings stay; `gm auth logout {id}` deletes both"
        ));
    }
    if repo.is_none() {
        reply
            .warnings
            .push("only your own settings were looked at; run this in each repository that has backup targets".into());
    }
    Ok(reply)
}

fn config_in<T: Versioned>(app: &App, path: &Path, c: ConfigCommand) -> Result<Reply> {
    let change = |key: &str, values: Option<&[String]>| {
        if app.global.dry_run {
            config::set_key(&config::load::<T>(path)?, key, values)?.validate()?;
            return Ok(Reply::planned(format!("change {key} in {}", path.display())));
        }
        let value = config::update::<T, _>(path, |c| {
            *c = config::set_key(c, key, values)?;
            Ok(config::get_key(c, key).unwrap_or(Value::Null))
        })?;
        Ok(Reply::new(
            json!({ "key": key, "value": value, "file": path }),
            format!("{key}={}", show_value(&value)),
        ))
    };
    match c {
        ConfigCommand::List(_) => {
            let v = serde_json::to_value(config::load::<T>(path)?)?;
            let mut lines = vec![];
            flatten("", &v, &mut lines);
            Ok(Reply::new(v, lines.join("\n")))
        }
        ConfigCommand::Get { key, .. } => {
            let v = config::get_key(&config::load::<T>(path)?, &key)?;
            let text = show_value(&v);
            Ok(Reply::new(json!({ "key": key, "value": v }), text))
        }
        ConfigCommand::Set { key, values, .. } => change(&key, Some(&values)),
        ConfigCommand::Unset { key, .. } => change(&key, None),
        ConfigCommand::Export { file, .. } => {
            let text = config::to_text(&config::load::<T>(path)?)?;
            let to = app.cwd.join(file);
            if app.global.dry_run {
                return Ok(Reply::planned(format!("write {}", to.display())));
            }
            fsutil::create_private(&to)?.write_all(text.as_bytes())?;
            Ok(Reply::new(
                json!({ "file": to }),
                format!("Wrote {}. It contains no credentials.", to.display()),
            ))
        }
        ConfigCommand::Import { file, .. } => {
            let from = app.cwd.join(file);
            let text = std::fs::read_to_string(&from)
                .map_err(|e| GmError::new(ErrorCode::NotFound, format!("cannot read {}", from.display())).cause(e))?;
            let new: T = config::parse(&text, &from.display().to_string())?;
            if app.global.dry_run {
                return Ok(Reply::planned(format!("replace {}", path.display())));
            }
            let mut copy = None;
            if path.exists() {
                copy = Some(retired::keep_copy(path)?);
            }
            config::replace(path, &new)?;
            Ok(Reply::new(
                json!({ "file": path, "previous": copy }),
                format!("Imported into {}.", path.display()),
            ))
        }
        ConfigCommand::Path | ConfigCommand::Migrate => unreachable!("handled by the caller"),
    }
}

/// The providers that are on.
pub fn selected(app: &App) -> Result<Vec<Arc<dyn Provider>>> {
    Ok(app
        .registry
        .0
        .iter()
        .filter(|p| is_enabled(&app.ctx, p.descriptor()))
        .cloned()
        .collect())
}

fn repo_row(r: &RepoInfo) -> Vec<String> {
    row([
        &r.name,
        r.visibility.as_str(),
        r.default_branch.as_deref().unwrap_or("-"),
        &r.size_bytes.map_or("-".into(), size),
        r.clone_url.as_deref().unwrap_or("-"),
    ])
}

fn size(bytes: u64) -> String {
    match bytes {
        b if b >= 1 << 30 => format!("{:.1} GiB", b as f64 / (1u64 << 30) as f64),
        b if b >= 1 << 20 => format!("{:.1} MiB", b as f64 / f64::from(1 << 20)),
        b if b >= 1 << 10 => format!("{:.1} KiB", b as f64 / 1024.0),
        b => format!("{b} B"),
    }
}

async fn repo_command(app: &App, c: RepoCommand) -> Result<Reply> {
    let pick = |id: Option<String>| -> Result<Arc<dyn Provider>> {
        let p = app
            .registry
            .get(&id.unwrap_or_else(|| app.ctx.config.defaults.provider.clone()))?;
        require_enabled(&app.ctx, p.descriptor())?;
        Ok(p)
    };
    let header = row(["NAME", "VISIBILITY", "DEFAULT BRANCH", "SIZE", "CLONE URL"]);
    match c {
        RepoCommand::Create {
            name,
            provider,
            visibility,
            description,
            remote,
            backup,
        } => {
            let p = pick(provider)?;
            let d = p.descriptor();
            d.require(Capability::RepoCreate)?;
            let local = repo(app).await.ok();
            for n in remote.iter().chain(&backup) {
                validate_name("remote", n)?;
                if local.is_none() {
                    return err(
                        ErrorCode::NotARepository,
                        "--remote and --backup need a Git repository in the current directory",
                    );
                }
            }
            let request = CreateRepo {
                name,
                visibility: visibility.get().unwrap_or(app.ctx.config.defaults.visibility),
                description,
                repo_dir: local.as_ref().map(|_| app.cwd.clone()),
            };
            p.check_create(&request)?;
            if app.global.dry_run {
                return Ok(Reply::planned(format!(
                    "create the {} repository {} on {}",
                    request.visibility.as_str(),
                    request.name,
                    d.name
                )));
            }
            let info = p.create_repo(&app.ctx, &request).await?;
            let mut text = format!("Created {} ({}) on {}.\n", info.name, info.visibility.as_str(), d.name);
            if let Some(u) = &info.clone_url {
                text.push_str(&format!("{u}\n"));
            }
            let mut reply = Reply::new(json!({ "provider": d.id, "repository": info }), text);
            if remote.is_some() || backup.is_some() {
                let attach = async {
                    let url = info.clone_url.clone().ok_or_else(|| {
                        GmError::new(ErrorCode::ExternalToolFailed, "the service did not report a clone URL")
                            .hint("add the remote by hand")
                    })?;
                    match (&local, remote, backup) {
                        (Some(l), Some(n), _) => l.git.ok(["remote", "add", "--", &n, &url]).await.map(drop),
                        (Some(l), _, Some(n)) => {
                            let new = NewTarget {
                                name: n,
                                url,
                                provider: Some(d.id.into()),
                                visibility: info.visibility,
                                allow_public: false,
                                after_push: None,
                                lfs: None,
                            };
                            add_target(app, l, new)
                        }
                        .await
                        .map(drop),
                        _ => Ok(()),
                    }
                };
                if let Err(e) = attach.await {
                    reply.error = Some(
                        GmError::new(
                            ErrorCode::PartialFailure,
                            "the repository was created, but it could not be added here",
                        )
                        .cause(&e)
                        .hint(e.hint.unwrap_or_default()),
                    );
                }
            }
            Ok(reply)
        }
        RepoCommand::List { provider, limit } => {
            let p = pick(provider)?;
            p.descriptor().require(Capability::RepoList)?;
            let list = p.list_repos(&app.ctx, limit.clamp(1, 10_000)).await?;
            let mut rows = vec![header];
            rows.extend(list.iter().map(repo_row));
            Ok(Reply::new(
                json!({ "provider": p.descriptor().id, "repositories": list }),
                table(&rows),
            ))
        }
        RepoCommand::Info { name, provider } => {
            let local = repo(app).await.ok();
            let (p, slug) = if let (Some(n), Some(_)) = (&name, &provider) {
                (pick(provider)?, n.clone())
            } else {
                let name = match (name, &local) {
                    (Some(n), _) => n,
                    (None, Some(l)) => l.config()?.primary,
                    (None, None) => {
                        return Err(GmError::new(
                            ErrorCode::Usage,
                            "name a repository, or run this inside one",
                        ));
                    }
                };
                let is_remote = match &local {
                    Some(l) => l.remote_url(&name).await.is_ok() || l.config()?.backups.iter().any(|b| b.name == name),
                    None => false,
                };
                if is_remote || name.contains(':') {
                    let (url, p) = any_url(app, local.as_ref(), &name).await?;
                    let slug = p.repo_name(&url);
                    (p, slug)
                } else {
                    (pick(None)?, name)
                }
            };
            p.descriptor().require(Capability::RepoInfo)?;
            let info = p.repo_info(&app.ctx, &slug).await?;
            let text = table(&[header, repo_row(&info)]);
            Ok(Reply::new(
                json!({ "provider": p.descriptor().id, "repository": info }),
                text,
            ))
        }
    }
}

struct NewTarget {
    name: String,
    url: String,
    provider: Option<String>,
    visibility: Visibility,
    allow_public: bool,
    after_push: Option<bool>,
    lfs: Option<bool>,
}

async fn add_target(app: &App, repo: &Repo, new: NewTarget) -> Result<(BackupTarget, Vec<String>)> {
    let NewTarget {
        name,
        url: raw,
        provider,
        visibility,
        allow_public,
        after_push,
        lfs,
    } = new;
    validate_name("backup", &name)?;
    let url = RemoteUrl::parse(&raw, &app.ctx.config.security.allowed_schemes)?;
    let p = match provider {
        Some(id) => app.registry.get(&id)?,
        None => app.registry.for_url(&url)?,
    };
    let d = p.descriptor();
    require_enabled(&app.ctx, d)?;
    d.require(Capability::Push)?;
    let config = repo.config()?;
    let mut warnings = vec![];
    if repo.remote_url(&config.primary).await.is_ok_and(|p| p == raw) {
        return err(
            ErrorCode::Rejected,
            "this is the primary repository itself, not a backup",
        );
    }
    if let Some(b) = config.backups.iter().find(|b| b.url == raw) {
        return err(
            ErrorCode::Rejected,
            format!("the backup target {} already uses this URL", b.name),
        );
    }
    let actual = policy::visibility(&app.ctx, p.as_ref(), &url, visibility, &mut warnings).await;
    let primary = policy::primary_visibility(&app.ctx, &app.registry, repo, &config, &mut warnings).await?;
    policy::refuse_private(d, actual.visibility, &name)?;
    policy::check_exposure(primary, actual, allow_public, &name)?;
    let target = BackupTarget {
        name,
        url: raw,
        provider: d.id.into(),
        visibility,
        enabled: true,
        allow_public,
        after_push,
        lfs,
    };
    if !app.global.dry_run {
        let _lock = repo.lock(&app.ctx.paths).await?;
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

async fn backup_command(app: &App, c: BackupCommand) -> Result<Reply> {
    let ctx = &app.ctx;
    match c {
        BackupCommand::Add {
            name,
            url,
            provider,
            visibility,
            allow_public,
            after_push,
            lfs,
        } => {
            let repo = repo(app).await?;
            let new = NewTarget {
                name,
                url,
                provider,
                visibility: visibility.map_or(Visibility::Unknown, Into::into),
                allow_public,
                after_push,
                lfs,
            };
            let (t, warnings) = add_target(app, &repo, new).await?;
            if app.global.dry_run {
                return Ok(Reply::planned(format!("add the backup target {}", t.name)).warn(warnings));
            }
            Ok(Reply::new(
                &t,
                format!("Added {}. Run `gm sync {}` for the first copy.", t.name, t.name),
            )
            .warn(warnings))
        }
        BackupCommand::Edit {
            name,
            visibility,
            allow_public,
            after_push,
            lfs,
        } => {
            let repo = repo(app).await?;
            edit_target(app, &repo, &name, |c, i| {
                let b = &mut c.backups[i];
                b.visibility = visibility.map_or(b.visibility, Into::into);
                b.allow_public = allow_public.unwrap_or(b.allow_public);
                b.after_push = after_push.or(b.after_push);
                b.lfs = lfs.or(b.lfs);
            })
            .await?;
            let now = repo.config()?.backups.into_iter().find(|b| b.name == name);
            Ok(if app.global.dry_run {
                Reply::planned(format!("change the backup target {name}"))
            } else {
                Reply::new(&now, format!("Changed {name}."))
            })
        }
        BackupCommand::List => {
            let repo = repo(app).await?;
            let config = repo.config()?;
            let mut rows = vec![row([
                "TARGET",
                "PROVIDER",
                "ENABLED",
                "LAST STATUS",
                "LAST SUCCESS",
                "URL",
            ])];
            let mut list = vec![];
            for b in &config.backups {
                let s = sync::load_state(ctx, &repo, &b.name)?;
                rows.push(row([
                    &b.name,
                    &b.provider,
                    if b.enabled { "yes" } else { "no" },
                    &s.as_ref().map_or("never".into(), |s| word(&s.status)),
                    s.as_ref().and_then(|s| s.last_success.as_deref()).unwrap_or("-"),
                    &b.url,
                ]));
                list.push(json!({ "target": b, "state": s }));
            }
            Ok(Reply::new(
                json!({ "primary": config.primary, "targets": list }),
                format!("Primary: {}\n{}", config.primary, table(&rows)),
            ))
        }
        BackupCommand::Remove { name } => {
            let repo = repo(app).await?;
            edit_target(app, &repo, &name, |c, i| {
                c.backups.remove(i);
            })
            .await?;
            if !app.global.dry_run {
                sync::forget_state(ctx, &repo, &name);
            }
            Ok(Reply::new(
                json!({ "target": name, "dry_run": app.global.dry_run, "remote_data_deleted": false }),
                format!("{name} is no longer a backup target. Its data was not deleted."),
            ))
        }
        BackupCommand::Enable { name } => toggle(app, name, true).await,
        BackupCommand::Disable { name } => toggle(app, name, false).await,
        BackupCommand::Create { reason } => {
            let repo = repo(app).await?;
            if app.global.dry_run {
                return Ok(Reply::planned("write an encrypted backup of all local refs"));
            }
            let _lock = repo.lock(&ctx.paths).await?;
            let m = backup::create(ctx, &repo, &Default::default(), &reason, false).await?;
            let mut reply = Reply::new(
                &m,
                format!("Wrote {} ({}, {}).", m.file.display(), size(m.size), m.verified),
            );
            if m.verified != "decrypted" {
                reply.warnings.push("the private key is not in the credential store, so decryption was not tested; run `gm backup verify --identity-file`".into());
            }
            reply.warnings.extend(backup::key_notice(ctx));
            Ok(reply)
        }
        BackupCommand::Local => {
            let list = backup::list(ctx, &repo(app).await?)?;
            let mut rows = vec![row(["BACKUP", "SIZE", "SENSITIVE", "CHECK", "REASON"])];
            rows.extend(list.iter().map(|m| {
                row([
                    &m.id,
                    &size(m.size),
                    if m.sensitive { "yes" } else { "no" },
                    &m.verified,
                    &m.reason,
                ])
            }));
            Ok(Reply::new(json!({ "backups": list }), table(&rows)))
        }
        BackupCommand::Verify { id, identity_file } => {
            let m = backup::get(ctx, &repo(app).await?, &id)?;
            backup::verify(ctx, &m, identity_file.as_deref()).await?;
            Ok(Reply::new(
                json!({ "backup": id, "intact": true, "decrypted": true, "restorable": true }),
                format!("{id} is intact. It was decrypted and restored in a temporary directory."),
            ))
        }
        BackupCommand::Key(KeyCommand::Init) => {
            if app.global.dry_run {
                return Ok(Reply::planned("create a backup key in the credential store"));
            }
            let r = backup::key_init(ctx)?;
            Ok(Reply::new(json!({ "recipient": r }), format!("Created a backup key. Public recipient:\n{r}"))
                .warn(["without the key, no backup can be read; store a copy outside this computer with `gm backup key export`".to_owned()]))
        }
        BackupCommand::Key(KeyCommand::Show) => {
            let own = backup::key_public(ctx)?;
            let text = own
                .clone()
                .unwrap_or_else(|| "There is no key in the credential store.".into());
            Ok(Reply::new(
                json!({ "key_in_credential_store": own, "configured_recipients": ctx.config.backup.recipients }),
                text,
            ))
        }
        BackupCommand::Key(KeyCommand::Export {
            to,
            confirm_secret_export,
        }) => {
            need_flag(confirm_secret_export, "the private backup key")?;
            let to = app.cwd.join(to);
            if app.global.dry_run {
                return Ok(Reply::planned(format!(
                    "write the private backup key to {}",
                    to.display()
                )));
            }
            backup::key_export(ctx, &to)?;
            Ok(Reply::new(
                json!({ "file": to, "secret": true }),
                format!("Wrote the private key to {}. Move it to offline storage.", to.display()),
            ))
        }
    }
}

async fn primary_command(app: &App, c: PrimaryCommand) -> Result<Reply> {
    let PrimaryCommand::Rebuild { from, allow_public } = c;
    let repo = repo(app).await?;
    let (source, source_provider) = any_url(app, Some(&repo), &from).await?;
    let request = RebuildRequest {
        source,
        source_provider,
        source_name: from,
        allow_public,
        dry_run: app.global.dry_run,
    };
    let mut r = rebuild::run(&app.ctx, &app.registry, &repo, &request).await?;
    let warnings = std::mem::take(&mut r.warnings);
    let mut text = format!(
        "{} {} ref(s) from {} to {} ({})\n{}",
        if r.dry_run { "Would copy" } else { "Copied" },
        r.changes.len(),
        r.source,
        r.destination,
        r.url,
        change_lines(&r.changes)
    );
    if !r.left_out.is_empty() {
        text.push_str(&format!(
            "Rescue refs that stay on the backup: {}\n",
            r.left_out.join(", ")
        ));
    }
    let mut reply = Reply::new(&r, text).warn(warnings);
    if !r.dry_run && !r.verified {
        reply.error = Some(GmError::new(
            ErrorCode::PartialFailure,
            "the new primary does not show every expected commit",
        ));
    }
    Ok(reply)
}

async fn edit_target(app: &App, repo: &Repo, name: &str, change: impl FnOnce(&mut RepoConfig, usize)) -> Result<()> {
    let missing = || GmError::new(ErrorCode::NotFound, format!("no such backup target: {name}"));
    if app.global.dry_run {
        return if repo.config()?.backups.iter().any(|b| b.name == name) {
            Ok(())
        } else {
            Err(missing())
        };
    }
    let _lock = repo.lock(&app.ctx.paths).await?;
    config::update::<RepoConfig, _>(&repo.config_path(), |c| {
        let i = c.backups.iter().position(|b| b.name == name).ok_or_else(missing)?;
        change(c, i);
        Ok(())
    })
}

async fn toggle(app: &App, name: String, on: bool) -> Result<Reply> {
    let repo = repo(app).await?;
    edit_target(app, &repo, &name, |c, i| c.backups[i].enabled = on).await?;
    Ok(Reply::new(
        json!({ "target": name, "enabled": on, "dry_run": app.global.dry_run }),
        format!("{name} is now {}.", if on { "enabled" } else { "disabled" }),
    ))
}

async fn scan_command(app: &App, a: ScanArgs) -> Result<Reply> {
    let ctx = &app.ctx;
    let repo = repo(app).await?;
    match a.command {
        Some(ScanCommand::Allowed) => {
            let list: Vec<_> = scan::load_allowed(&repo)?.into_values().collect();
            let mut rows = vec![row(["FINGERPRINT", "RULES", "PATH", "ADDED", "REASON"])];
            rows.extend(
                list.iter()
                    .map(|x| row([&x.fingerprint, &x.rules.join(","), &x.path, &x.added_at, &x.reason])),
            );
            Ok(Reply::new(json!({ "allowed": list }), table(&rows)))
        }
        Some(ScanCommand::Allow { fingerprint, reason }) => {
            if reason.trim().len() < 5 || scan::contains_secret(&reason) {
                return err(
                    ErrorCode::Usage,
                    "give a short reason that explains the false positive and does not contain the value",
                );
            }
            // Only something that a scan really reported can be accepted.
            let mut all = tips(&repo, &[]).await?;
            // `gm sync` also scans refs that exist only on the primary.
            all.extend(repo.git.local_refs("refs/gm/primary/").await?.into_values());
            let mut names: Vec<String> = vec![];
            for prefix in ["refs/heads/", "refs/tags/"] {
                names.extend(repo.git.local_refs(prefix).await?.into_keys());
            }
            for n in repo.git.local_refs("refs/gm/primary/").await?.into_keys() {
                names.push(n.replacen("refs/gm/primary/", "refs/", 1));
            }
            let request = scan::ScanRequest {
                include: &all,
                ref_names: &names,
                lfs: scan::LfsMode::Files { fetch_from: None },
                ..Default::default()
            };
            let report = scan::scan(ctx, &repo, &request).await?;
            let finding = report
                .findings
                .iter()
                .chain(&report.allowed)
                .find(|f| f.fingerprint == fingerprint)
                .map(|f| (f.rules.clone(), f.path.clone(), format!("{}:{}", f.path, f.line)));
            let closed = report
                .uninspectable
                .iter()
                .chain(&report.uninspectable_allowed)
                .find(|u| u.fingerprint == fingerprint)
                .map(|u| {
                    let rule = format!("uninspectable:{}", word(&u.reason));
                    (vec![rule], u.path.clone(), u.path.clone())
                });
            let Some((rules, path, place)) = finding.or(closed) else {
                return Err(GmError::new(ErrorCode::NotFound, "no finding has this fingerprint")
                    .hint("run `gm scan` and copy the fingerprint"));
            };
            if app.global.dry_run {
                return Ok(Reply::planned(format!("accept {} in {place}", rules.join(","))));
            }
            let entry = scan::Allowed {
                fingerprint: fingerprint.clone(),
                reason,
                added_at: journal::now(),
                rules: rules.clone(),
                path,
            };
            scan::set_allowed(&repo, &fingerprint, Some(entry.clone()))?;
            Ok(Reply::new(&entry, format!("Accepted {} in {place}.", rules.join(","))))
        }
        Some(ScanCommand::Disallow { fingerprint }) => {
            if app.global.dry_run {
                return Ok(Reply::planned(format!("withdraw {fingerprint}")));
            }
            let existed = scan::set_allowed(&repo, &fingerprint, None)?;
            Ok(Reply::new(
                json!({ "fingerprint": fingerprint, "removed": existed }),
                if existed {
                    "Withdrawn."
                } else {
                    "It was not accepted before."
                },
            ))
        }
        None => {
            let request = scan::ScanRequest {
                include: &tips(&repo, &a.revisions).await?,
                lfs: scan::LfsMode::Local,
                ..Default::default()
            };
            let mut report = scan::scan(ctx, &repo, &request).await?;
            let warnings = std::mem::take(&mut report.warnings);
            let text = format!(
                "Scanned {} object(s) and {} part(s) of compressed files with {}: {} finding(s), {} accepted; {} file(s) could not be inspected, {} accepted.",
                report.objects + report.objects_cached,
                report.unpacked_files,
                report.engine,
                report.findings.len(),
                report.allowed.len(),
                report.uninspectable.len(),
                report.uninspectable_allowed.len(),
            );
            let mut reply = Reply::new(&report, text).warn(warnings);
            if !report.findings.is_empty() {
                let mut e = scan::secrets_error(&report);
                e.message = format!("{} possible secret(s) found", report.findings.len());
                reply.error = Some(e);
            } else if let Err(mut e) = scan::verdict(ctx, &report) {
                e.message = format!(
                    "{} file(s) could not be checked for secrets",
                    report.uninspectable.len()
                );
                reply.error = Some(e);
            }
            Ok(reply)
        }
    }
}

async fn tips(repo: &Repo, revisions: &[String]) -> Result<Vec<String>> {
    if revisions.is_empty() {
        let mut all = repo.git.local_refs("refs/heads/").await?;
        all.extend(repo.git.local_refs("refs/tags/").await?);
        return Ok(all.into_values().collect());
    }
    let mut out = vec![];
    for r in revisions {
        out.push(
            repo.git
                .rev_parse(r)
                .await?
                .ok_or_else(|| GmError::new(ErrorCode::NotFound, format!("no such commit: {r}")))?,
        );
    }
    Ok(out)
}

async fn archive_command(app: &App, c: ArchiveCommand) -> Result<Reply> {
    let ctx = &app.ctx;
    let url_or_primary = async |url: Option<String>| -> Result<String> {
        match url {
            Some(u) => Ok(u),
            None => {
                let r = repo(app).await?;
                r.remote_url(&r.config()?.primary).await
            }
        }
    };
    let set = |on: bool| -> Result<Reply> {
        if !app.global.dry_run {
            config::update::<GlobalConfig, _>(&ctx.paths.global_config(), |c| {
                c.archive.software_heritage = on;
                Ok(())
            })?;
        }
        Ok(Reply::new(
            json!({ "enabled": on, "dry_run": app.global.dry_run }),
            format!(
                "Software Heritage archiving is {}. Nothing was sent.",
                if on { "enabled" } else { "disabled" }
            ),
        ))
    };
    let show = |r: &archive::Record| {
        let mut lines = vec![];
        let mut v = serde_json::to_value(r).unwrap_or(Value::Null);
        v["reviewed_refs"] = json!(r.reviewed_refs.len());
        flatten("", &v, &mut lines);
        lines.join("\n")
    };
    match c {
        ArchiveCommand::Enable => set(true),
        ArchiveCommand::Disable => set(false),
        ArchiveCommand::Track { url } => {
            let url = url_or_primary(url).await?;
            if app.global.dry_run {
                return Ok(Reply::planned(format!("remember {url}")));
            }
            let r = archive::track(ctx, &url)?;
            Ok(Reply::new(&r, show(&r)))
        }
        ArchiveCommand::List { due } => {
            let list = archive::list(ctx, due)?;
            let mut rows = vec![row(["LAST REVIEW", "LAST REQUEST", "STATUS", "SWHID", "URL"])];
            for r in &list {
                let s = |o: &Option<String>| o.clone().unwrap_or_else(|| "-".into());
                rows.push(row([
                    &s(&r.last_reviewed),
                    &s(&r.last_requested),
                    &s(&r.task_status),
                    &s(&r.snapshot_swhid),
                    &r.url,
                ]));
            }
            Ok(Reply::new(
                json!({ "repositories": list, "due_only": due }),
                table(&rows),
            ))
        }
        ArchiveCommand::Review { url } => {
            let r = archive::review(ctx, &app.registry, &repo(app).await?, &url_or_primary(url).await?).await?;
            let mut s = format!(
                "{}\npublic: {}\nno secrets found in {} object(s)\n\nAnswer these questions by hand:\n",
                r.record.url,
                r.public_evidence,
                r.scan.objects + r.scan.objects_cached
            );
            for q in &r.manual_checks {
                s.push_str(&format!("  - {q}\n"));
            }
            s.push_str(&format!(
                "\nIf every answer is yes: gm archive request --url {} --approve {}\n",
                r.record.url,
                r.record.review_id.as_deref().unwrap_or("")
            ));
            Ok(Reply::new(&r, s))
        }
        ArchiveCommand::Request { url, approve } => {
            let url = url_or_primary(url).await?;
            if app.global.dry_run {
                return Ok(Reply::planned(format!("ask Software Heritage to archive {url}")));
            }
            let r = archive::request(ctx, &repo(app).await?, &url, approve.as_deref()).await?;
            Ok(Reply::new(&r, show(&r)))
        }
        ArchiveCommand::Status { url } => {
            let r = archive::status(ctx, &url_or_primary(url).await?).await?;
            Ok(Reply::new(&r, show(&r)))
        }
        ArchiveCommand::Restore { swhid, to, wait } => {
            let to = app.cwd.join(to);
            if app.global.dry_run {
                return Ok(Reply::planned(format!("restore {swhid} into {}", to.display())));
            }
            match archive::restore(ctx, &swhid, &to, std::time::Duration::from_secs(wait.min(3600))).await? {
                archive::Fetch::Restored(r) => {
                    let text = restored_dir(&r).text;
                    Ok(Reply::new(archive::Fetch::Restored(r), text))
                }
                pending @ archive::Fetch::Pending { .. } => Ok(Reply::new(
                    &pending,
                    "The archive is preparing the download. Run the same command again later, or add --wait <seconds>.",
                )),
            }
        }
    }
}

/// Speaks Git's credential protocol. Answers only for the provider's own host over HTTPS.
fn git_credential(app: &App, id: &str, action: &str) -> Result<Reply> {
    if action != "get" || std::io::stdin().is_terminal() {
        return Ok(Reply::default());
    }
    let mut input = String::new();
    std::io::stdin().take(64 << 10).read_to_string(&mut input)?;
    let field = |k: &str| input.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix('='));
    let p = app.registry.get(id)?;
    let d = p.descriptor();
    let Some(t) = d.token else { return Ok(Reply::default()) };
    if field("protocol") != Some("https") || field("host") != Some(t.git_host) {
        return Ok(Reply::default());
    }
    if let Some((token, _)) = app.ctx.token(d)? {
        let user = t.git_user.map_or_else(|| app.ctx.account(d.id), str::to_owned);
        // Written directly: the normal output path would redact the token.
        let mut out = std::io::stdout().lock();
        write!(out, "username={user}\npassword={}\n\n", token.expose())?;
        out.flush()?;
    }
    Ok(Reply::default())
}
