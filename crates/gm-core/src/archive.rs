//! Software Heritage: an optional, manual archive for public open source. Not a mirror.
//!
//! Nothing here runs by itself. A request needs a fresh review and its explicit approval,
//! because an archived history cannot be withdrawn reliably.

use crate::config::Visibility;
use crate::ctx::Ctx;
use crate::error::{ErrorCode, GmError, Result, err};
use crate::fsutil::{read_json, write_json};
use crate::git::{Git, Refs, Repo};
use crate::http::{Api, Auth, segment};
use crate::journal::now;
use crate::policy::Taint;
use crate::provider::Registry;
use crate::remote_url::RemoteUrl;
use crate::restore::{LfsSource, RestoredDir, finish_dir};
use crate::scan::{self, ScanReport};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

const ENDPOINT: &str = "https://archive.softwareheritage.org/api/1";
/// A review older than this no longer allows a request.
const REVIEW_VALID_HOURS: i64 = 24;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Record {
    pub url: String,
    pub last_reviewed: Option<String>,
    /// Approval token. Depends on the URL and every ref.
    pub review_id: Option<String>,
    #[serde(default)]
    pub reviewed_refs: Refs,
    pub last_requested: Option<String>,
    pub request_id: Option<u64>,
    pub request_status: Option<String>,
    pub task_status: Option<String>,
    pub last_checked: Option<String>,
    pub snapshot_swhid: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Review {
    pub record: Record,
    pub scan: ScanReport,
    pub public_evidence: String,
    /// Questions that a tool cannot answer.
    pub manual_checks: Vec<&'static str>,
}

fn path(ctx: &Ctx, url: &str) -> PathBuf {
    ctx.paths
        .state
        .join("archive")
        .join(format!("{}.json", hex::encode(&Sha256::digest(url)[..12])))
}
fn load(ctx: &Ctx, url: &str) -> Result<Record> {
    Ok(read_json(&path(ctx, url))?.unwrap_or_else(|| Record {
        url: url.into(),
        ..Default::default()
    }))
}
fn save(ctx: &Ctx, r: &Record) -> Result<()> {
    write_json(&path(ctx, &r.url), r)
}

fn require_on(ctx: &Ctx) -> Result<()> {
    if ctx.config.archive.software_heritage {
        return Ok(());
    }
    Err(
        GmError::new(ErrorCode::ProviderDisabled, "Software Heritage archiving is turned off").hint(
            "run `gm archive enable` after reading `gm archive --help`; archived history is public and permanent",
        ),
    )
}

fn api(ctx: &Ctx) -> Result<Api> {
    Api::new(ctx.config.archive.endpoint.as_deref().unwrap_or(ENDPOINT), Auth::None)
}

/// The archive visits this address itself, so only a public HTTPS clone URL works.
pub fn origin_url(ctx: &Ctx, raw: &str) -> Result<RemoteUrl> {
    let url = RemoteUrl::parse(raw, &ctx.config.security.allowed_schemes)?;
    if url.scheme == "https" {
        return Ok(url);
    }
    if url.scheme == "ssh"
        && let Some(host @ ("github.com" | "gitlab.com")) = url.host.as_deref()
    {
        return RemoteUrl::parse(&format!("https://{host}/{}", url.path), &[]);
    }
    Err(GmError::new(
        ErrorCode::Unsupported,
        "Software Heritage needs a public https:// clone URL",
    )
    .target(url.display())
    .hint("pass the public URL with --url"))
}

/// A Git that cannot use any stored credential, to see what the public sees.
fn anonymous(git: &Git) -> Git {
    git.clone()
        .with_env("GIT_TERMINAL_PROMPT", "0")
        .with_env("GIT_ASKPASS", "")
        .with_env("SSH_ASKPASS", "")
        .with_env("GIT_CONFIG_GLOBAL", "/dev/null")
        .with_env("GIT_CONFIG_SYSTEM", "/dev/null")
        .with_env("GIT_CONFIG_COUNT", "1")
        .with_env("GIT_CONFIG_KEY_0", "credential.helper")
        .with_env("GIT_CONFIG_VALUE_0", "")
}

pub async fn review(ctx: &Ctx, registry: &Registry, repo: &Repo, raw: &str) -> Result<Review> {
    require_on(ctx)?;
    let _lock = repo.lock(&ctx.paths).await?;
    let url = origin_url(ctx, raw)?;
    let provider = registry.for_url(&url)?;
    let public = anonymous(&repo.git);
    let refs = public.ls_remote(url.as_str()).await.map_err(|e| {
        GmError::new(
            ErrorCode::VisibilityPolicy,
            "the repository cannot be read without credentials, so it is not public",
        )
        .cause(e)
        .target(url.display())
    })?;
    let mut evidence = "readable without credentials".to_owned();
    match provider.visibility(ctx, &url).await {
        Ok(Visibility::Public) => evidence.push_str("; the service reports it as public"),
        Ok(Visibility::Unknown) => {}
        Ok(v) => {
            return Err(GmError::new(
                ErrorCode::VisibilityPolicy,
                format!("the service reports this repository as {}", v.as_str()),
            )
            .target(url.display()));
        }
        Err(e) => evidence.push_str(&format!(
            "; the service's API could not confirm it ({})",
            e.code.as_str()
        )),
    }
    if refs.is_empty() {
        return err(ErrorCode::Rejected, "the repository is empty");
    }
    public
        .ok([
            "fetch",
            "--quiet",
            "--prune",
            "--no-tags",
            "--no-write-fetch-head",
            "--",
            url.as_str(),
            "+refs/heads/*:refs/gm/archive/heads/*",
            "+refs/tags/*:refs/gm/archive/tags/*",
        ])
        .await?;
    let fetched: Refs = repo
        .git
        .local_refs("refs/gm/archive/")
        .await?
        .into_iter()
        .map(|(n, o)| (n.replacen("refs/gm/archive/", "refs/", 1), o))
        .collect();
    Taint::load(ctx, repo)?
        .refuse(repo, &fetched, "the public repository")
        .await?;
    let tips: Vec<String> = fetched.values().cloned().collect();
    let names: Vec<String> = fetched.keys().cloned().collect();
    let report = scan::scan(
        ctx,
        repo,
        &scan::ScanRequest {
            include: &tips,
            ref_names: &names,
            exposes: true,
            // The archive stores only what is in Git.
            ..Default::default()
        },
    )
    .await?;
    let verdict = scan::verdict(ctx, &report);
    let mut record = load(ctx, url.as_str())?;
    record.last_reviewed = Some(now());
    record.reviewed_refs = fetched;
    record.review_id = verdict.is_ok().then(|| review_id(&record));
    save(ctx, &record)?;
    verdict?;
    Ok(Review {
        record,
        scan: report,
        public_evidence: evidence,
        manual_checks: vec![
            "Is this an open source project whose licence allows redistribution?",
            "Is it worth permanent preservation, rather than a test or a throwaway repository?",
            "Is the whole history, including author names and e-mail addresses, fit for permanent publication?",
            "Do all contributors and third-party files allow publication?",
        ],
    })
}

fn review_id(r: &Record) -> String {
    let mut h = Sha256::new();
    h.update(format!(
        "gm-archive-1\0{}\0{}\0",
        r.url,
        r.last_reviewed.as_deref().unwrap_or("")
    ));
    for (n, o) in &r.reviewed_refs {
        h.update(format!("{n}\0{o}\0"));
    }
    hex::encode(&h.finalize()[..8])
}

pub async fn request(ctx: &Ctx, repo: &Repo, raw: &str, approve: Option<&str>) -> Result<Record> {
    require_on(ctx)?;
    let _lock = repo.lock(&ctx.paths).await?;
    let url = origin_url(ctx, raw)?;
    let mut record = load(ctx, url.as_str())?;
    let Some(id) = record.review_id.clone() else {
        return Err(GmError::new(
            ErrorCode::ConfirmationRequired,
            "this repository has no successful review",
        )
        .hint("run `gm archive review` first and answer its manual checks"));
    };
    let age = record
        .last_reviewed
        .as_deref()
        .and_then(|t| t.parse::<jiff::Timestamp>().ok())
        .map(|t| jiff::Timestamp::now().as_second() - t.as_second());
    if !age.is_some_and(|a| (0..=REVIEW_VALID_HOURS * 3600).contains(&a)) {
        return Err(GmError::new(ErrorCode::ConfirmationRequired, "the review is too old")
            .hint("run `gm archive review` again"));
    }
    if anonymous(&repo.git).ls_remote(url.as_str()).await? != record.reviewed_refs {
        return Err(
            GmError::new(ErrorCode::RemoteChanged, "the repository changed after the review")
                .hint("run `gm archive review` again"),
        );
    }
    if approve != Some(id.as_str()) {
        return Err(GmError::new(
            ErrorCode::ConfirmationRequired,
            "archiving is public and permanent, and needs approval",
        )
        .details(serde_json::json!({ "url": record.url, "refs": record.reviewed_refs.len(), "review_id": id }))
        .hint(format!(
            "after checking the repository by hand, repeat the command with --approve {id}"
        )));
    }
    let reply = api(ctx)?.post(&save_path(url.as_str()), Value::Null).await?;
    record.last_requested = Some(now());
    // One approval allows one request.
    record.review_id = None;
    apply_save(&mut record, &reply.body);
    save(ctx, &record)?;
    Ok(record)
}

fn save_path(url: &str) -> String {
    format!("/origin/save/?visit_type=git&origin_url={}", segment(url))
}

fn apply_save(r: &mut Record, body: &Value) {
    let latest = body.as_array().and_then(|a| a.first()).unwrap_or(body);
    let text = |k: &str| latest[k].as_str().map(str::to_owned);
    r.request_id = latest["id"].as_u64().or(r.request_id);
    r.request_status = text("save_request_status").or(r.request_status.take());
    r.task_status = text("save_task_status").or(r.task_status.take());
    if let Some(s) = text("snapshot_swhid") {
        r.snapshot_swhid = Some(s);
    }
    r.last_checked = Some(now());
}

/// Reads the state of the last request and the newest archived snapshot.
pub async fn status(ctx: &Ctx, raw: &str) -> Result<Record> {
    let url = origin_url(ctx, raw)?;
    let mut record = load(ctx, url.as_str())?;
    let api = api(ctx)?;
    match api.get(&save_path(url.as_str())).await {
        Ok(r) => apply_save(&mut record, &r.body),
        Err(e) if e.code == ErrorCode::NotFound => {}
        Err(e) => return Err(e),
    }
    match api
        .get(&format!("/origin/{}/visit/latest/?require_snapshot=true", url.as_str()))
        .await
    {
        Ok(r) => {
            if let Some(s) = r.body["snapshot"].as_str().filter(|s| crate::git::is_oid(s)) {
                record.snapshot_swhid = Some(format!("swh:1:snp:{s}"));
            }
        }
        Err(e) if e.code == ErrorCode::NotFound => {}
        Err(e) => return Err(e),
    }
    record.last_checked = Some(now());
    save(ctx, &record)?;
    Ok(record)
}

/// Known repositories; with `due`, only those not reviewed for the configured number of days.
pub fn list(ctx: &Ctx, due: bool) -> Result<Vec<Record>> {
    let mut all: Vec<Record> = vec![];
    if let Ok(entries) = std::fs::read_dir(ctx.paths.state.join("archive")) {
        for p in entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "json"))
        {
            all.extend(read_json::<Record>(&p)?);
        }
    }
    let limit = jiff::Timestamp::now().as_second() - i64::from(ctx.config.archive.review_after_days) * 86_400;
    let old = |t: &Option<String>| {
        t.as_deref()
            .and_then(|t| t.parse::<jiff::Timestamp>().ok())
            .is_none_or(|t| t.as_second() <= limit)
    };
    all.retain(|r| !due || old(&r.last_reviewed));
    all.sort_by(|a, b| a.last_reviewed.cmp(&b.last_reviewed).then(a.url.cmp(&b.url)));
    Ok(all)
}

/// Starts watching a repository without contacting anyone.
pub fn track(ctx: &Ctx, raw: &str) -> Result<Record> {
    let r = load(ctx, origin_url(ctx, raw)?.as_str())?;
    save(ctx, &r)?;
    Ok(r)
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Fetch {
    /// The archive prepares the download. Ask again later.
    Pending {
        swhid: String,
        status: String,
    },
    Restored(RestoredDir),
}

/// Downloads an archived snapshot or revision into a new directory.
pub async fn restore(ctx: &Ctx, swhid: &str, dir: &Path, wait: std::time::Duration) -> Result<Fetch> {
    let core = swhid.split(';').next().unwrap_or("");
    let parts: Vec<&str> = core.split(':').collect();
    let valid =
        matches!(parts.as_slice(), ["swh", "1", "snp" | "rev" | "rel", h] if h.len() == 40 && crate::git::is_oid(h));
    if !valid {
        return Err(
            GmError::new(ErrorCode::Usage, "expected a snapshot, revision or release SWHID")
                .hint("example: swh:1:snp:<40 hex digits>"),
        );
    }
    if dir.exists() {
        return err(ErrorCode::Rejected, format!("{} already exists", dir.display()));
    }
    let api = api(ctx)?;
    let endpoint = format!("/vault/git-bare/{core}/");
    let started = std::time::Instant::now();
    let mut state = match api.get(&endpoint).await {
        Err(e) if e.code == ErrorCode::NotFound => api.post(&endpoint, Value::Null).await?.body,
        other => other?.body,
    };
    loop {
        match state["status"].as_str() {
            Some("done") => break,
            Some("failed") => {
                return Err(GmError::new(
                    ErrorCode::ExternalToolFailed,
                    "the archive could not prepare the download",
                )
                .cause(state["progress_message"].as_str().unwrap_or("no reason given")));
            }
            s if started.elapsed() >= wait => {
                return Ok(Fetch::Pending {
                    swhid: core.into(),
                    status: s.unwrap_or("unknown").into(),
                });
            }
            _ => {
                tokio::time::sleep(std::time::Duration::from_secs(10)).await;
                state = api.get(&endpoint).await?.body;
            }
        }
    }
    let work = crate::fsutil::WorkDir::new(&ctx.paths.cache)?;
    let tarball = work.path().join("archive.tar");
    api.download(&format!("{endpoint}raw/"), &tarball).await?;
    let unpacked = work.path().join("x");
    std::fs::create_dir(&unpacked)?;
    let tar = crate::exec::require("tar", "install GNU tar")?;
    let out = crate::exec::Cmd::new(tar)
        .args(["--extract", "--no-same-owner", "--no-same-permissions", "--file"])
        .arg(&tarball)
        .cwd(&unpacked)
        .timeout(std::time::Duration::from_secs(3600))
        .output()
        .await?;
    if !out.ok() {
        return Err(
            GmError::new(ErrorCode::ExternalToolFailed, "the archive could not be unpacked").cause(&out.stderr),
        );
    }
    let bare = std::fs::read_dir(&unpacked)?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.join("objects").is_dir())
        .ok_or_else(|| {
            GmError::new(
                ErrorCode::ExternalToolFailed,
                "the archive does not contain a Git repository",
            )
        })?;
    let path = dir.to_string_lossy().into_owned();
    let outer = Git::new(ctx, std::env::current_dir()?)?;
    outer.ok(["init", "--quiet", "--", &path]).await?;
    let git = Git::new(ctx, dir)?;
    git.ok([
        "fetch",
        "--quiet",
        "--no-write-fetch-head",
        "--",
        &bare.to_string_lossy(),
        "+refs/*:refs/gm/archive/*",
    ])
    .await?;
    let found = git.local_refs("refs/gm/archive/").await?;
    let mut refs = Refs::new();
    for (n, o) in found {
        let short = n.trim_start_matches("refs/gm/archive/");
        let name = if short.starts_with("heads/") || short.starts_with("tags/") {
            format!("refs/{short}")
        } else {
            continue;
        };
        refs.insert(name, o);
        git.delete_ref(&n).await?;
    }
    Ok(Fetch::Restored(
        finish_dir(&git, &refs, &path, core, LfsSource::Nowhere).await?,
    ))
}
