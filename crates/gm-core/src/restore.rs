//! Recovery. Always writes to a new local branch or a new directory, never over existing work.

use crate::backup::{self, Meta};
use crate::bundle_remote;
use crate::ctx::Ctx;
use crate::error::{ErrorCode, GmError, Result, err};
use crate::git::{Git, Refs, Repo, check_ref_name};
use crate::journal;
use crate::lfs;
use crate::remote_url::RemoteUrl;
use crate::stage::{self, Stage};
use serde::Serialize;
use std::path::Path;

#[derive(Debug, Clone, Serialize)]
pub struct Restored {
    pub source: String,
    pub original_ref: String,
    pub commit: String,
    pub branch: String,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RestoredDir {
    pub source: String,
    pub path: String,
    pub refs: Refs,
    pub head: Option<String>,
    /// Files of Git LFS that are in the new repository.
    pub lfs_files: usize,
    pub warnings: Vec<String>,
}

/// Where the files behind Git LFS pointers can be found.
pub(crate) enum LfsSource<'a> {
    Bundles(&'a bundle_remote::Remote),
    Storage(&'a stage::Storage),
    Git(&'a RemoteUrl),
    Nowhere,
}

/// Gets the files of Git LFS that a clone or fetch from a stage needs.
pub async fn stage_lfs(stage: &Stage, git: &Git, store: &Path) -> Result<Vec<String>> {
    let tips = git.existing(stage.refs.values()).await?;
    let source = LfsSource::Storage(stage.storage());
    Ok(fetch_lfs(git, store, &tips, &source).await?.1)
}

/// Gets the files of Git LFS for `tips` into `store`. Returns their number and what is missing.
pub(crate) async fn fetch_lfs(
    git: &Git,
    store: &Path,
    tips: &[String],
    source: &LfsSource<'_>,
) -> Result<(usize, Vec<String>)> {
    let files = lfs::pointers(git, tips, &[]).await?;
    let mut warnings = vec![];
    if files.is_empty() {
        return Ok((0, warnings));
    }
    let problem = match source {
        LfsSource::Bundles(remote) => remote.download_lfs(store, &files).await.err(),
        LfsSource::Storage(storage) => storage.download_lfs(git, store, &files).await.err(),
        LfsSource::Git(url) => lfs::fetch(git, store, lfs::Server::Url(url), &files).await.err(),
        LfsSource::Nowhere => None,
    };
    let here = files
        .iter()
        .filter(|f| lfs::object_path(store, &f.oid).exists())
        .count();
    if here < files.len() {
        warnings.push(format!(
            "{} of {} Git LFS file(s) are missing{}; get them from a remote that has them with `git lfs fetch --all`",
            files.len() - here,
            files.len(),
            problem.map_or(String::new(), |e| format!(" ({e})"))
        ));
    }
    Ok((here, warnings))
}

fn full(name: &str) -> String {
    if name.starts_with("refs/") {
        name.into()
    } else {
        format!("refs/heads/{name}")
    }
}

/// Chooses a ref: the requested one, or the only one there is.
fn pick<'a>(refs: &'a Refs, wanted: Option<&str>) -> Result<(&'a String, &'a String)> {
    let found = match wanted {
        Some(w) => refs
            .get_key_value(&full(w))
            .or_else(|| refs.get_key_value(&format!("refs/tags/{w}"))),
        None if refs.len() == 1 => refs.iter().next(),
        None => None,
    };
    found.ok_or_else(|| {
        GmError::new(
            if wanted.is_some() {
                ErrorCode::NotFound
            } else {
                ErrorCode::Usage
            },
            if wanted.is_some() {
                "this source does not have that ref"
            } else {
                "this source has several refs; choose one with --ref"
            },
        )
        .details(serde_json::json!({ "available": refs.keys().collect::<Vec<_>>() }))
    })
}

async fn create_branch(repo: &Repo, source: &str, original: &str, oid: &str, wanted: Option<&str>) -> Result<Restored> {
    let short = original
        .trim_start_matches("refs/heads/")
        .trim_start_matches("refs/tags/");
    let branch = wanted.map_or_else(
        || format!("gm-restored/{short}-{}", &oid[..8.min(oid.len())]),
        str::to_owned,
    );
    let full = format!("refs/heads/{branch}");
    check_ref_name(&full)?;
    let commit = repo
        .git
        .rev_parse(&format!("{oid}^{{commit}}"))
        .await?
        .ok_or_else(|| GmError::new(ErrorCode::NotFound, format!("{oid} is not a commit")))?;
    if let Some(existing) = repo.git.rev_parse(&full).await? {
        if existing == commit {
            return Ok(Restored {
                source: source.into(),
                original_ref: original.into(),
                commit,
                branch,
                warnings: vec!["the branch already existed".into()],
            });
        }
        return Err(
            GmError::new(ErrorCode::Rejected, format!("branch {branch} already exists"))
                .hint("choose another name with --branch"),
        );
    }
    // The empty old value makes Git refuse if the branch appears in the meantime.
    repo.git.ok(["update-ref", &full, &commit, ""]).await?;
    Ok(Restored {
        source: source.into(),
        original_ref: original.into(),
        commit,
        branch,
        warnings: vec![],
    })
}

/// Restores commits that a push or a synchronisation replaced.
pub async fn from_operation(
    ctx: &Ctx,
    repo: &Repo,
    id: &str,
    name: Option<&str>,
    branch: Option<&str>,
    identity: Option<&Path>,
) -> Result<Restored> {
    let _lock = repo.lock(&ctx.paths).await?;
    let op = journal::get(ctx, repo, id)?;
    // Some URLs hold a key, which the journal does not keep. The configuration still has it.
    let url = if op.url.contains(crate::redact::MASK) {
        configured_url(repo, &op.target).await?
    } else {
        op.url.clone()
    };
    if let Some(b) = &op.backup {
        let meta = backup::get(ctx, repo, b)?;
        return restore_backup(ctx, repo, &meta, name, branch, identity).await;
    }
    let old: Refs = op
        .rescues
        .iter()
        .map(|r| (r.original.clone(), r.commit.clone()))
        .collect();
    if old.is_empty() {
        return Err(GmError::new(ErrorCode::NotFound, "this operation did not replace any commit").target(id));
    }
    let (original, oid) = pick(&old, name)?;
    if !repo.git.has_object(oid).await? {
        let rescue = op
            .rescues
            .iter()
            .find(|r| &r.original == original)
            .and_then(|r| r.remote_ref.clone());
        let Some(r) = rescue else {
            return Err(GmError::new(
                ErrorCode::NotFound,
                "the commit is no longer in this clone and has no rescue ref on the remote",
            ));
        };
        fetch_exact(repo, &url, &r, oid).await?;
    }
    create_branch(repo, &format!("operation {id}"), original, oid, branch).await
}

async fn configured_url(repo: &Repo, target: &str) -> Result<String> {
    match repo.config()?.backups.iter().find(|b| b.name == target) {
        Some(b) => Ok(b.url.clone()),
        None => repo.remote_url(target).await,
    }
}

async fn fetch_exact(repo: &Repo, url: &str, name: &str, oid: &str) -> Result<()> {
    check_ref_name(name)?;
    repo.git
        .ok([
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-write-fetch-head",
            "--",
            url,
            name,
        ])
        .await?;
    if repo.git.has_object(oid).await? {
        Ok(())
    } else {
        err(
            ErrorCode::RemoteChanged,
            format!("{name} no longer points to the saved commit"),
        )
    }
}

pub async fn from_backup(
    ctx: &Ctx,
    repo: &Repo,
    id: &str,
    name: Option<&str>,
    branch: Option<&str>,
    identity: Option<&Path>,
) -> Result<Restored> {
    let _lock = repo.lock(&ctx.paths).await?;
    let meta = backup::get(ctx, repo, id)?;
    restore_backup(ctx, repo, &meta, name, branch, identity).await
}

/// Refs in the backup by their original name. Saved remote commits win over local refs.
fn backup_refs(meta: &Meta) -> Refs {
    let mut refs: Refs = meta.refs.clone();
    refs.retain(|n, _| !backup::is_temporary(n));
    if meta.sensitive {
        refs.extend(meta.extra.clone());
    }
    refs
}

async fn restore_backup(
    ctx: &Ctx,
    repo: &Repo,
    meta: &Meta,
    name: Option<&str>,
    branch: Option<&str>,
    identity: Option<&Path>,
) -> Result<Restored> {
    let refs = backup_refs(meta);
    let (original, oid) = pick(
        &refs,
        name.or(if meta.sensitive && meta.extra.len() == 1 {
            meta.extra.keys().next().map(String::as_str)
        } else {
            None
        }),
    )?;
    if !repo.git.has_object(oid).await? {
        let (_work, bundle) = backup::open_bundle(ctx, repo, meta, identity).await?;
        unbundle(&repo.git, &bundle).await?;
    }
    let mut r = create_branch(repo, &format!("local backup {}", meta.id), original, oid, branch).await?;
    if meta.sensitive {
        r.warnings
            .push("this branch contains the sensitive history that was purged; gm refuses to push it".into());
    }
    Ok(r)
}

/// Adds the objects of a bundle without changing any ref.
async fn unbundle(git: &Git, path: &Path) -> Result<()> {
    git.ok(["bundle", "unbundle", &path.to_string_lossy()]).await.map(drop)
}

/// Restores a ref from another remote, a backup target or an rclone bundle.
pub async fn from_remote(
    ctx: &Ctx,
    repo: &Repo,
    url: &RemoteUrl,
    label: &str,
    name: Option<&str>,
    branch: Option<&str>,
) -> Result<Restored> {
    let _lock = repo.lock(&ctx.paths).await?;
    if url.scheme == bundle_remote::SCHEME {
        let work = crate::fsutil::WorkDir::new(&ctx.paths.cache)?;
        let remote = bundle_remote::Remote::new(ctx, url)?;
        let (file, entry) = remote.download(ctx, &repo.git, work.path(), None).await?;
        let (original, oid) = pick(&entry.refs, name)?;
        unbundle(&repo.git, &file).await?;
        let tip = [oid.clone()];
        let store = lfs::store(repo).await?;
        let (_, notes) = fetch_lfs(&repo.git, &store, &tip, &LfsSource::Bundles(&remote)).await?;
        let mut r = create_branch(repo, label, original, oid, branch).await?;
        r.warnings.extend(notes);
        return Ok(r);
    }
    let objects = repo.common_dir.join("objects");
    let stage = stage_for(ctx, &repo.git, Some(&objects), url).await?;
    let (at, files) = source_of(stage.as_ref(), url);
    let refs = repo.git.ls_remote(at.as_str()).await?;
    let (original, oid) = pick(&refs, name)?;
    fetch_exact(repo, at.as_str(), original, oid).await?;
    let store = lfs::store(repo).await?;
    let (_, notes) = fetch_lfs(&repo.git, &store, std::slice::from_ref(oid), &files).await?;
    let mut r = create_branch(repo, label, original, oid, branch).await?;
    r.warnings.extend(notes);
    Ok(r)
}

async fn stage_for(ctx: &Ctx, git: &Git, objects: Option<&Path>, url: &RemoteUrl) -> Result<Option<Stage>> {
    Ok(if stage::is_stored(url) {
        Some(Stage::open(ctx, git, objects, url).await?)
    } else {
        None
    })
}

fn source_of<'a>(stage: Option<&'a Stage>, url: &'a RemoteUrl) -> (&'a RemoteUrl, LfsSource<'a>) {
    match stage {
        Some(s) => (s.at(), LfsSource::Storage(s.storage())),
        None => (url, LfsSource::Git(url)),
    }
}

fn check_new_dir(dir: &Path) -> Result<()> {
    let used = match std::fs::read_dir(dir) {
        Ok(mut entries) => entries.next().is_some(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(_) => true,
    };
    if used {
        return Err(GmError::new(
            ErrorCode::Rejected,
            format!("{} already exists and is not empty", dir.display()),
        )
        .hint("choose a new directory; gm does not write into existing ones"));
    }
    Ok(())
}

/// Rebuilds a whole repository from a local backup file, even if the original clone is gone.
pub async fn backup_to_dir(ctx: &Ctx, meta: &Meta, identity: Option<&Path>, dir: &Path) -> Result<RestoredDir> {
    check_new_dir(dir)?;
    let work = crate::fsutil::WorkDir::new(&ctx.paths.cache)?;
    let bundle = work.path().join("backup.bundle");
    backup::decrypt(ctx, meta, identity, &mut crate::fsutil::create_private(&bundle)?)?;
    bundle_to_dir(
        ctx,
        &bundle,
        &backup_refs(meta),
        dir,
        &format!("local backup {}", meta.id),
        LfsSource::Nowhere,
    )
    .await
}

/// Every version that the storage still has, the newest last.
pub async fn versions(ctx: &Ctx, url: &RemoteUrl) -> Result<(Vec<bundle_remote::Entry>, Vec<String>)> {
    let git = Git::new(ctx, std::env::current_dir()?)?;
    let (m, warnings) = bundle_remote::Remote::new(ctx, url)?.manifest(ctx, &git).await?;
    Ok((m.bundles, warnings))
}

pub async fn remote_bundle_to_dir(ctx: &Ctx, url: &RemoteUrl, file: Option<&str>, dir: &Path) -> Result<RestoredDir> {
    check_new_dir(dir)?;
    let work = crate::fsutil::WorkDir::new(&ctx.paths.cache)?;
    let git = Git::new(ctx, std::env::current_dir()?)?;
    let remote = bundle_remote::Remote::new(ctx, url)?;
    let (bundle, entry) = remote.download(ctx, &git, work.path(), file).await?;
    let source = LfsSource::Bundles(&remote);
    bundle_to_dir(ctx, &bundle, &entry.refs, dir, &url.display(), source).await
}

/// Copies every branch and tag of a Git remote into a new repository, including saved commits.
pub async fn remote_to_dir(ctx: &Ctx, url: &RemoteUrl, dir: &Path) -> Result<RestoredDir> {
    check_new_dir(dir)?;
    let outer = Git::new(ctx, std::env::current_dir()?)?;
    let stage = stage_for(ctx, &outer, None, url).await?;
    let (at, files) = source_of(stage.as_ref(), url);
    let (_work, nowhere) = Git::scratch(ctx).await?;
    let refs = nowhere.ls_remote(at.as_str()).await?;
    if refs.is_empty() {
        return Err(GmError::new(ErrorCode::NotFound, "the remote has no branches or tags").target(url.display()));
    }
    let (git, path) = init_dir(ctx, &outer, &refs, dir).await?;
    git.ok([
        "fetch",
        "--quiet",
        "--no-tags",
        "--no-write-fetch-head",
        "--",
        at.as_str(),
        "+refs/heads/*:refs/gm/restore/heads/*",
        "+refs/tags/*:refs/gm/restore/tags/*",
    ])
    .await?;
    let restored = finish_dir(&git, &refs, &path, &url.display(), files).await?;
    for name in git.local_refs("refs/gm/restore/").await?.keys() {
        git.delete_ref(name).await?;
    }
    Ok(restored)
}

async fn init_dir(ctx: &Ctx, outer: &Git, refs: &Refs, dir: &Path) -> Result<(Git, String)> {
    let path = dir.to_string_lossy().into_owned();
    let format = if refs.values().any(|o| o.len() == 64) {
        "sha256"
    } else {
        "sha1"
    };
    outer
        .ok(["init", "--quiet", &format!("--object-format={format}"), "--", &path])
        .await?;
    Ok((Git::new(ctx, dir)?, path))
}

pub(crate) async fn bundle_to_dir(
    ctx: &Ctx,
    bundle: &Path,
    refs: &Refs,
    dir: &Path,
    source: &str,
    files: LfsSource<'_>,
) -> Result<RestoredDir> {
    let outer = Git::new(ctx, std::env::current_dir()?)?;
    let (git, path) = init_dir(ctx, &outer, refs, dir).await?;
    unbundle(&git, bundle).await?;
    finish_dir(&git, refs, &path, source, files).await
}

/// Stash entries live in a reflog, which a bundle does not carry. Puts them back in order.
async fn restore_stash(git: &Git, refs: &Refs) -> Result<()> {
    let entries: Vec<&String> = refs
        .iter()
        .filter(|(n, _)| n.starts_with(backup::STASH))
        .map(|(_, o)| o)
        .collect();
    if entries.is_empty() {
        return Ok(());
    }
    git.ok(["update-ref", "-d", "refs/stash"]).await?;
    for oid in entries.into_iter().rev() {
        let message = git.ok(["log", "-1", "--format=%s", oid.as_str()]).await?;
        git.ok(["stash", "store", "-m", &message, oid.as_str()]).await?;
    }
    Ok(())
}

/// Creates the refs, checks the objects and checks out a branch in a new repository.
pub(crate) async fn finish_dir(
    git: &Git,
    refs: &Refs,
    path: &str,
    source: &str,
    files: LfsSource<'_>,
) -> Result<RestoredDir> {
    let mut input = String::new();
    for (n, o) in refs {
        check_ref_name(n)?;
        input.push_str(&format!("create {n} {o}\n"));
    }
    let out = git.cmd(["update-ref", "--stdin"]).stdin(input).output().await?;
    if !out.ok() {
        return Err(crate::git::git_error("git update-ref", &out.stderr));
    }
    git.ok(["fsck", "--connectivity-only", "--no-dangling", "--no-progress"])
        .await?;
    let tips: Vec<String> = refs.values().cloned().collect();
    let store = Path::new(path).join(".git/lfs/objects");
    let (lfs_files, mut warnings) = fetch_lfs(git, &store, &tips, &files).await?;
    restore_stash(git, refs).await?;
    let head = stage::default_branch(refs);
    if let Some(h) = &head {
        git.ok(["symbolic-ref", "HEAD", h]).await?;
        // A filter that cannot find a file would stop the checkout, so the files follow after it.
        let out = git
            .cmd(["reset", "--quiet", "--hard"])
            .env("GIT_LFS_SKIP_SMUDGE", "1")
            .output()
            .await?;
        if !out.ok() {
            return Err(crate::git::git_error("git reset", &out.stderr));
        }
        if lfs_files > 0 {
            let ready = git.config_get("filter.lfs.smudge").await?.is_some();
            if !ready || !git.output(["lfs", "checkout"]).await?.ok() {
                warnings.push(
                    "the work tree has Git LFS pointers; run `git lfs install` and `git lfs checkout` in it".into(),
                );
            }
        }
    }
    Ok(RestoredDir {
        source: source.into(),
        path: path.into(),
        refs: refs.clone(),
        head,
        lfs_files,
        warnings,
    })
}
