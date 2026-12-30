//! Moves refs to one destination: rescue refs, leases, size limits and verification.
//! Used by both `push` and `sync`.

use crate::ctx::Ctx;
use crate::error::{ErrorCode, GmError, Result};
use crate::git::{Refs, Repo, classify, git_error};
use crate::journal::{Journal, RefChange, Rescue};
use crate::provider::Provider;
use crate::remote_url::RemoteUrl;
use serde::Serialize;
use std::process::Stdio;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[derive(Clone)]
pub struct Dest {
    /// Name for messages.
    pub name: String,
    pub provider: Arc<dyn Provider>,
    pub url: RemoteUrl,
    /// What Git receives: a remote name (so that tracking refs move) or the URL.
    pub push_arg: String,
}

#[derive(Debug, Clone, Default)]
pub struct Options {
    /// Keep the old commit in a rescue ref on the remote. A local one is always kept.
    pub remote_rescue: bool,
    /// Do not create any rescue ref. Only for purging sensitive history.
    pub no_rescue: bool,
    pub no_verify: bool,
    pub atomic: bool,
    pub push_options: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct Applied {
    /// Pushes used for the data. More than one means that a size limit required parts.
    pub parts: usize,
    /// The remote shows the expected commits.
    pub verified: bool,
    pub warnings: Vec<String>,
}

pub struct Diff {
    pub changes: Vec<RefChange>,
    /// Refs that exist only on the destination. They are never deleted.
    pub extra: Refs,
}

pub async fn is_destructive(repo: &Repo, name: &str, old: Option<&str>, new: Option<&str>) -> Result<bool> {
    Ok(match (old, new) {
        (None, _) => false,
        (Some(_), None) => true,
        (Some(o), Some(n)) if o == n => false,
        // Moving a tag always loses the old one.
        (Some(_), Some(_)) if !name.starts_with("refs/heads/") => true,
        (Some(o), Some(n)) => repo.git.is_ancestor(o, n).await? != Some(true),
    })
}

pub async fn diff(repo: &Repo, source: &Refs, remote: &Refs) -> Result<Diff> {
    let mut changes = vec![];
    for (name, new) in source {
        let old = remote.get(name).cloned();
        if old.as_ref() != Some(new) {
            let destructive = is_destructive(repo, name, old.as_deref(), Some(new)).await?;
            changes.push(RefChange {
                name: name.clone(),
                old,
                new: Some(new.clone()),
                destructive,
            });
        }
    }
    let extra = remote
        .iter()
        .filter(|(n, _)| !source.contains_key(*n))
        .map(|(n, o)| (n.clone(), o.clone()))
        .collect();
    Ok(Diff { changes, extra })
}

pub fn is_rescue_ref(prefix: &str, name: &str) -> bool {
    ["refs/heads/", "refs/tags/"].iter().any(|p| {
        name.strip_prefix(p)
            .and_then(|r| r.strip_prefix(prefix))
            .is_some_and(|r| r.starts_with('/'))
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct RefResult {
    pub flag: char,
    pub source: String,
    pub name: String,
    pub summary: String,
}

/// Parses `git push --porcelain`.
pub fn parse_porcelain(text: &str) -> Vec<RefResult> {
    text.lines()
        .filter_map(|l| {
            let mut parts = l.splitn(3, '\t');
            let flag = parts.next()?;
            let (source, name) = parts.next()?.split_once(':')?;
            let mut chars = flag.chars();
            let flag = chars.next()?;
            (chars.next().is_none() && " +-*!=".contains(flag)).then(|| RefResult {
                flag,
                source: source.to_owned(),
                name: name.to_owned(),
                summary: parts.next().unwrap_or("").to_owned(),
            })
        })
        .collect()
}

/// Makes sure the commits behind remote refs exist locally, pinned by refs under `pin`.
pub async fn pin_remote_commits(repo: &Repo, url: &str, wanted: &[(String, String)], pin: &str) -> Result<Vec<String>> {
    let mut pinned = vec![];
    for (name, oid) in wanted {
        let local = format!("{pin}/{}", name.trim_start_matches("refs/"));
        if repo.git.has_object(oid).await? {
            repo.git.update_ref(&local, oid).await?;
        } else {
            repo.git
                .ok([
                    "fetch",
                    "--quiet",
                    "--no-tags",
                    "--no-write-fetch-head",
                    "--",
                    url,
                    &format!("+{name}:{local}"),
                ])
                .await?;
            let got = repo.git.rev_parse(&local).await?;
            if got.as_deref() != Some(oid) {
                return Err(GmError::new(
                    ErrorCode::RemoteChanged,
                    format!("{name} moved while it was being saved"),
                )
                .hint("someone else pushed; fetch, review and retry"));
            }
        }
        pinned.push(local);
    }
    Ok(pinned)
}

/// Applies `changes`. Returns an error that lists every ref when some were refused.
pub async fn apply(
    ctx: &Ctx,
    repo: &Repo,
    dest: &Dest,
    remote: &Refs,
    changes: &[RefChange],
    options: &Options,
    journal: &mut Journal,
) -> Result<Applied> {
    let mut applied = Applied::default();
    let known = repo.git.existing(remote.values()).await?;
    let plan = plan_parts(ctx, repo, dest, changes, &known, &mut applied.warnings).await?;

    if !options.no_rescue {
        rescue(ctx, repo, dest, changes, options, journal).await?;
    }
    if !dest.url.is_native() {
        // Helpers cannot be trusted to enforce a lease, so compare right before the push.
        let current = repo.git.ls_remote(dest.url.as_str()).await?;
        for c in changes {
            if current.get(&c.name) != c.old.as_ref() {
                return Err(changed(&c.name));
            }
        }
    }
    applied.parts = plan.len();
    for (i, group) in plan.iter().enumerate() {
        push_group(repo, dest, group, options).await.inspect_err(|e| {
            let _ = journal.step("push", false, Some(format!("part {} of {}: {e}", i + 1, plan.len())));
        })?;
        journal.step("push", true, Some(format!("part {} of {}", i + 1, plan.len())))?;
    }
    match repo.git.ls_remote(dest.url.as_str()).await {
        Ok(after) => {
            let wrong: Vec<&str> = changes
                .iter()
                .filter(|c| after.get(&c.name) != c.new.as_ref())
                .map(|c| c.name.as_str())
                .collect();
            applied.verified = wrong.is_empty();
            if !wrong.is_empty() {
                applied.warnings.push(format!(
                    "{} accepted the push but does not show the expected commit for: {}",
                    dest.name,
                    wrong.join(", ")
                ));
            }
        }
        Err(e) => applied
            .warnings
            .push(format!("the result on {} could not be read back: {e}", dest.name)),
    }
    journal.step("verify", applied.verified, applied.warnings.last().cloned())?;
    Ok(applied)
}

fn changed(name: &str) -> GmError {
    GmError::new(
        ErrorCode::RemoteChanged,
        format!("{name} changed on the remote since the plan was made; nothing was pushed"),
    )
    .hint("fetch, review and retry")
}

async fn rescue(
    ctx: &Ctx,
    repo: &Repo,
    dest: &Dest,
    changes: &[RefChange],
    options: &Options,
    journal: &mut Journal,
) -> Result<()> {
    let prefix = &ctx.config.backup.rescue_prefix;
    let lost: Vec<(String, String)> = changes
        .iter()
        .filter(|c| c.destructive)
        .filter_map(|c| c.old.clone().map(|o| (c.name.clone(), o)))
        .collect();
    if lost.is_empty() {
        return Ok(());
    }
    let id = journal.op.id.clone();
    let failed = |e: GmError| {
        GmError::new(ErrorCode::RescueFailed, "the current commits could not be saved, so nothing was changed")
            .cause(&e)
            .target(&dest.name)
            .hint("fix the cause and retry. If the service refuses extra branches, `--rescue=local` keeps the commits only in this clone")
    };
    let pinned = pin_remote_commits(repo, dest.url.as_str(), &lost, &format!("refs/gm/rescue/{id}"))
        .await
        .map_err(failed)?;
    let mut remote_refs = vec![];
    for ((name, oid), local) in lost.iter().zip(pinned) {
        // Deleting a rescue ref does not create another one.
        let remote_ref = (options.remote_rescue && !is_rescue_ref(prefix, name)).then(|| {
            let (kind, rest) = if let Some(t) = name.strip_prefix("refs/tags/") {
                ("tags", t)
            } else {
                ("heads", name.trim_start_matches("refs/heads/"))
            };
            format!("refs/{kind}/{prefix}/{id}/{rest}")
        });
        if let Some(r) = &remote_ref {
            remote_refs.push((r.clone(), oid.clone()));
        }
        journal.op.rescues.push(Rescue {
            original: name.clone(),
            commit: oid.clone(),
            local_ref: Some(local),
            remote_ref,
        });
    }
    journal.step("save_local_rescue_refs", true, None)?;
    if remote_refs.is_empty() {
        return Ok(());
    }
    // The old commits must not carry purged history into a new ref.
    let as_refs: Refs = remote_refs.iter().cloned().collect();
    crate::policy::Taint::load(ctx, repo)?
        .refuse(repo, &as_refs, "the rescue ref for the current remote history")
        .await?;

    let mut cmd = repo
        .git
        .cmd(["push", "--porcelain", "--no-verify"])
        .timeout(ctx.timeout());
    if dest.url.is_native() {
        cmd = cmd.args(remote_refs.iter().map(|(r, _)| format!("--force-with-lease={r}:")));
    }
    let out = cmd
        .arg("--")
        .arg(dest.url.as_str())
        .args(remote_refs.iter().map(|(r, o)| format!("{o}:{r}")))
        .output()
        .await
        .map_err(failed)?;
    if !out.ok() {
        let e = git_error("git push (rescue refs)", &format!("{}\n{}", out.text(), out.stderr));
        journal.step("create_remote_rescue_refs", false, Some(e.to_string()))?;
        return Err(failed(e));
    }
    let after = repo.git.ls_remote(dest.url.as_str()).await.map_err(failed)?;
    for (r, oid) in &remote_refs {
        if after.get(r) != Some(oid) {
            journal.step("verify_remote_rescue_refs", false, Some(r.clone()))?;
            return Err(failed(GmError::new(
                ErrorCode::RescueFailed,
                format!("{r} is not visible on the remote"),
            )));
        }
    }
    journal.step("create_remote_rescue_refs", true, None)
}

async fn push_group(repo: &Repo, dest: &Dest, group: &[RefChange], options: &Options) -> Result<()> {
    let mut args = vec!["push".to_owned(), "--porcelain".into()];
    if options.no_verify {
        args.push("--no-verify".into());
    }
    if options.atomic {
        args.push("--atomic".into());
    }
    args.extend(options.push_options.iter().map(|o| format!("--push-option={o}")));
    let native = dest.url.is_native();
    if native {
        args.extend(
            group
                .iter()
                .map(|c| format!("--force-with-lease={}:{}", c.name, c.old.as_deref().unwrap_or(""))),
        );
    }
    args.push("--".into());
    args.push(dest.push_arg.clone());
    for c in group {
        let force = if c.destructive && c.new.is_some() && !native {
            "+"
        } else {
            ""
        };
        args.push(format!("{force}{}:{}", c.new.as_deref().unwrap_or(""), c.name));
    }
    let cmd = repo.git.cmd(args);
    let what = format!("git push to {}", dest.name);
    let out = cmd.output().await?;
    let results = parse_porcelain(&out.text());
    let refused: Vec<&RefResult> = results.iter().filter(|r| r.flag == '!').collect();
    if out.ok() && refused.is_empty() {
        return Ok(());
    }
    let done: Vec<&str> = results
        .iter()
        .filter(|r| !matches!(r.flag, '!' | '='))
        .map(|r| r.name.as_str())
        .collect();
    let reasons: Vec<String> = refused.iter().map(|r| format!("{}: {}", r.name, r.summary)).collect();
    let text = format!("{}\n{}", reasons.join("\n"), out.stderr);
    let mut e = git_error(&what, &text).target(&dest.name).details(serde_json::json!({
        "updated": done,
        "refused": refused,
    }));
    if !done.is_empty() && !refused.is_empty() {
        e.code = ErrorCode::PartialFailure;
        e.retryable = false;
    } else if e.code == ErrorCode::GitFailed && !refused.is_empty() {
        e.code = ErrorCode::Rejected;
    }
    Err(e)
}

/// Bytes of the pack that Git would send. Stops counting above `stop`.
async fn pack_size(repo: &Repo, include: &[String], exclude: &[String], stop: u64) -> Result<u64> {
    let mut child = repo
        .git
        .cmd([
            "pack-objects",
            "--revs",
            "--stdout",
            "--thin",
            "--delta-base-offset",
            "-q",
        ])
        .command()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut stdin = child.stdin.take().expect("piped");
    let mut input = include.join("\n");
    for e in exclude {
        input.push_str(&format!("\n^{e}"));
    }
    input.push('\n');
    let writer = tokio::spawn(async move {
        let _ = stdin.write_all(input.as_bytes()).await;
    });
    let mut out = child.stdout.take().expect("piped");
    let (mut total, mut buf) = (0u64, vec![0u8; 256 << 10]);
    loop {
        let n = out.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > stop {
            let _ = child.kill().await;
            writer.abort();
            return Ok(total);
        }
    }
    writer.await.ok();
    if child.wait().await?.success() {
        Ok(total)
    } else {
        Err(GmError::new(
            ErrorCode::GitFailed,
            "the size of the push could not be determined",
        ))
    }
}

/// Splits the changes so that each push stays under the provider's limit. Commits are never
/// rewritten: a part ends at an existing commit of the branch.
async fn plan_parts(
    ctx: &Ctx,
    repo: &Repo,
    dest: &Dest,
    changes: &[RefChange],
    known: &[String],
    warnings: &mut Vec<String>,
) -> Result<Vec<Vec<RefChange>>> {
    let limits = ctx.limits(dest.provider.descriptor());
    let new: Vec<String> = changes.iter().filter_map(|c| c.new.clone()).collect();
    let too_big = |message: String| {
        GmError::new(ErrorCode::LimitExceeded, message)
            .target(&dest.name)
            .cause(limits.note)
            .hint("nothing was pushed. Use another provider for this repository; gm does not rewrite history to fit a limit")
    };
    if new.is_empty() {
        return Ok(vec![changes.to_vec()]);
    }
    if let Some(max) = limits.max_object_bytes {
        let objects = repo.git.new_objects(&new, known).await?;
        let oids: Vec<String> = objects.iter().map(|(o, _)| o.clone()).collect();
        if !oids.is_empty()
            && let Some((oid, _, size)) = repo
                .git
                .object_info(&oids)
                .await?
                .into_iter()
                .find(|(_, _, s)| *s > max)
        {
            let path = objects.iter().find(|(o, _)| *o == oid).map_or("", |(_, p)| p.as_str());
            return Err(too_big(format!(
                "{path} ({size} bytes) is larger than the limit of {max} bytes per object"
            )));
        }
    }
    if let Some(max) = limits.max_repo_bytes {
        let size = pack_size(repo, &new, &[], max).await?;
        if size > max {
            return Err(too_big(format!(
                "the repository is larger than the limit of {max} bytes"
            )));
        }
    }
    let Some(max) = limits.max_push_bytes else {
        return Ok(vec![changes.to_vec()]);
    };
    // Leaves room for protocol overhead and different compression.
    let budget = max / 10 * 9;
    if pack_size(repo, &new, known, budget).await? <= budget {
        return Ok(vec![changes.to_vec()]);
    }

    let mut groups = vec![];
    let mut sent = known.to_vec();
    for change in changes {
        let Some(tip) = &change.new else {
            groups.push(vec![change.clone()]);
            continue;
        };
        if pack_size(repo, std::slice::from_ref(tip), &sent, budget).await? > budget {
            if change.destructive {
                return Err(too_big(format!(
                    "{} needs a forced update that is too large for one push",
                    change.name
                ))
                .cause("splitting it would leave the branch at an intermediate commit if a later part failed"));
            }
            if !change.name.starts_with("refs/heads/") {
                return Err(too_big(format!(
                    "{} is too large for one push and is not a branch",
                    change.name
                )));
            }
            let mut old = change.old.clone();
            for part in split_branch(repo, tip, &sent, budget)
                .await?
                .ok_or_else(|| too_big(format!("one commit in {} adds more than {budget} bytes", change.name)))?
            {
                groups.push(vec![RefChange {
                    name: change.name.clone(),
                    old: old.clone(),
                    new: Some(part.clone()),
                    destructive: false,
                }]);
                sent.push(part.clone());
                old = Some(part);
            }
        } else {
            groups.push(vec![change.clone()]);
        }
        sent.push(tip.clone());
    }
    warnings.push(format!(
        "the data was split into {} pushes to stay under {max} bytes each",
        groups.len()
    ));
    Ok(groups)
}

/// Commits of the first-parent line at which to cut. `None` when a single step is too large.
async fn split_branch(repo: &Repo, tip: &str, known: &[String], budget: u64) -> Result<Option<Vec<String>>> {
    let mut args = vec![
        "rev-list".to_owned(),
        "--first-parent".into(),
        "--reverse".into(),
        tip.to_owned(),
    ];
    if !known.is_empty() {
        args.push("--not".into());
        args.extend(known.iter().cloned());
    }
    let line: Vec<String> = repo.git.ok(args).await?.lines().map(str::to_owned).collect();
    let mut sent = known.to_vec();
    let mut parts = vec![];
    let mut start = 0;
    while start < line.len() {
        // Largest index whose pack still fits.
        let (mut low, mut high, mut best) = (start, line.len() - 1, None);
        while low <= high {
            let mid = low + (high - low) / 2;
            if pack_size(repo, std::slice::from_ref(&line[mid]), &sent, budget).await? <= budget {
                best = Some(mid);
                low = mid + 1;
            } else if mid == 0 || mid == start {
                break;
            } else {
                high = mid - 1;
            }
        }
        let Some(cut) = best else { return Ok(None) };
        parts.push(line[cut].clone());
        sent.push(line[cut].clone());
        start = cut + 1;
    }
    Ok(Some(parts))
}

/// Repeats an idempotent step after transient failures.
pub async fn with_retries<T, F>(ctx: &Ctx, attempts: &mut u32, mut run: impl FnMut() -> F) -> Result<T>
where
    F: Future<Output = Result<T>>,
{
    loop {
        *attempts += 1;
        match run().await {
            Err(e) if matches!(e.code, ErrorCode::Network) && *attempts <= ctx.config.network.retries => {
                tracing::warn!(error = %e, attempt = *attempts, "retrying");
                tokio::time::sleep(std::time::Duration::from_secs(1 << (*attempts).min(5))).await;
            }
            other => return other,
        }
    }
}

/// Reads a remote and adds context to a failure.
pub async fn read_refs(repo: &Repo, dest: &Dest) -> Result<Refs> {
    repo.git.ls_remote(dest.url.as_str()).await.map_err(|e| {
        let (code, _) = classify(e.cause.as_deref().unwrap_or(""));
        let mut e = e.target(&dest.name);
        e.code = if code == ErrorCode::GitFailed { e.code } else { code };
        e
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn porcelain_lines() {
        let text = "To /tmp/x\n \trefs/heads/a:refs/heads/a\t1..2\n+\trefs/heads/b:refs/heads/b\t1...2 (forced update)\n-\t:refs/heads/c\t[deleted]\n!\trefs/heads/d:refs/heads/d\t[rejected] (stale info)\nDone\n";
        let r = parse_porcelain(text);
        assert_eq!(r.iter().map(|r| r.flag).collect::<String>(), " +-!");
        assert_eq!(r[2].source, "");
        assert_eq!(r[3].name, "refs/heads/d");
    }

    #[test]
    fn rescue_refs_are_recognised() {
        assert!(is_rescue_ref("gm-rescue", "refs/heads/gm-rescue/op/main"));
        assert!(!is_rescue_ref("gm-rescue", "refs/heads/gm-rescued"));
        assert!(!is_rescue_ref("gm-rescue", "refs/heads/main"));
    }
}
