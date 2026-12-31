//! Storage without a Git server: gm keeps the whole repository there as files.
//!
//! A stage is a private bare repository that shows the stored state. Git reads from it and pushes
//! to it like to any other repository, so leases, rescue refs, scans and the check of the result
//! are the same as everywhere else. Only [`Stage::commit`] changes the storage.
//!
//! Two formats exist: versioned bundles (`rclone-bundle://`) and the single archive of
//! git-remote-rclone (`rclone://`).

use crate::bundle_remote::{Manifest, Remote, SCHEME};
use crate::ctx::Ctx;
use crate::error::{ErrorCode, GmError, Result, err};
use crate::fsutil::WorkDir;
use crate::git::{Git, Refs, Repo, check_ref_name, is_oid};
use crate::lfs::LfsFile;
use crate::policy::Taint;
use crate::remote_url::RemoteUrl;
use sha1::{Digest, Sha1};
use std::path::{Path, PathBuf};

/// The scheme of git-remote-rclone. gm reads and writes its files without that program, which
/// cannot replace or delete refs and changes the IDs of some commits.
pub const ARCHIVE_SCHEME: &str = "rclone";

/// Whether gm needs a stage for this address.
pub fn is_stored(url: &RemoteUrl) -> bool {
    [SCHEME, ARCHIVE_SCHEME].contains(&url.scheme.as_str())
}

enum Store {
    Bundles(Manifest),
    Archive { index: String, files: Vec<String> },
}

impl Store {
    async fn read(ctx: &Ctx, git: &Git, remote: &Remote, url: &RemoteUrl, notes: &mut Vec<String>) -> Result<Self> {
        if url.scheme == SCHEME {
            let (manifest, warnings) = remote.manifest(ctx, git).await?;
            notes.extend(warnings);
            return Ok(Self::Bundles(manifest));
        }
        let mut files: Vec<String> = remote.list("").await?.into_keys().collect();
        files.retain(|f| archive_sum(f).is_some());
        Ok(Self::Archive {
            index: remote.read("refs").await?.unwrap_or_default(),
            files,
        })
    }

    fn refs(&self) -> Result<Refs> {
        match self {
            Self::Bundles(m) => Ok(m.bundles.last().map(|b| b.refs.clone()).unwrap_or_default()),
            Self::Archive { index, .. } => {
                let mut refs = Refs::new();
                // The last line names the branch behind HEAD.
                for l in index.lines().filter(|l| !l.starts_with('@') && !l.trim().is_empty()) {
                    let (oid, name) = l.split_once(' ').unwrap_or(("", l));
                    if !is_oid(oid) {
                        return err(ErrorCode::ExternalToolFailed, "the stored list of refs is damaged");
                    }
                    check_ref_name(name)?;
                    refs.insert(name.into(), oid.into());
                }
                Ok(refs)
            }
        }
    }

    /// The same text as long as nobody changed the storage.
    fn state(&self) -> String {
        match self {
            Self::Bundles(m) => m.bundles.last().map(|b| b.file.clone()).unwrap_or_default(),
            Self::Archive { index, files } => format!("{index}\0{}", files.join("\0")),
        }
    }
}

/// The checksum in the name of an archive.
fn archive_sum(file: &str) -> Option<&str> {
    let sum = file.strip_prefix("repo-")?.strip_suffix(".tar.gz")?;
    (sum.len() == 40 && sum.bytes().all(|b| b.is_ascii_hexdigit())).then_some(sum)
}

/// The refs in the storage, without downloading any commits.
pub async fn refs(ctx: &Ctx, git: &Git, url: &RemoteUrl) -> Result<Refs> {
    let remote = Remote::new(ctx, url)?;
    Store::read(ctx, git, &remote, url, &mut vec![]).await?.refs()
}

pub struct Stage {
    url: RemoteUrl,
    at: RemoteUrl,
    git: Git,
    dir: PathBuf,
    /// The stored refs when the stage was opened.
    pub refs: Refs,
    remote: Remote,
    store: Store,
    pub notes: Vec<String>,
    work: WorkDir,
}

impl Stage {
    /// Prepares the stage. Objects that `objects` already has are not downloaded.
    pub async fn open(ctx: &Ctx, git: &Git, objects: Option<&Path>, url: &RemoteUrl) -> Result<Self> {
        let mut notes = vec![];
        let remote = Remote::new(ctx, url)?;
        let store = Store::read(ctx, git, &remote, url, &mut notes).await?;
        let refs = store.refs()?;
        let work = WorkDir::new(&ctx.paths.cache)?;
        let dir = work.path().join("stage.git");
        let path = dir.to_string_lossy().into_owned();
        let format = match refs.values().next() {
            Some(o) if o.len() == 64 => "sha256".to_owned(),
            Some(_) => "sha1".into(),
            None => git
                .ok(["rev-parse", "--show-object-format"])
                .await
                .unwrap_or_else(|_| "sha1".into()),
        };
        let format = format!("--object-format={format}");
        git.ok(["init", "--quiet", "--bare", "--template=", &format, "--", &path])
            .await?;
        let inside = Git::new(ctx, &dir)?.with_env("GIT_DIR", &path);
        // The user's settings for servers must neither run hooks nor refuse planned changes here.
        for (k, v) in [
            ("core.hooksPath", "/dev/null"),
            ("receive.denyDeletes", "false"),
            ("receive.denyNonFastForwards", "false"),
            ("gc.auto", "0"),
        ] {
            inside.ok(["config", "--local", k, v]).await?;
        }
        if let Some(objects) = objects {
            let info = dir.join("objects/info");
            std::fs::create_dir_all(&info)?;
            std::fs::write(info.join("alternates"), format!("{}\n", objects.display()))?;
        }
        let stage = Self {
            at: RemoteUrl::parse(&path, &[])?,
            url: url.clone(),
            git: inside,
            dir,
            refs,
            remote,
            store,
            notes,
            work,
        };
        let here = stage.git.existing(stage.refs.values()).await?;
        if !stage.refs.values().all(|o| here.contains(o)) {
            stage.download(ctx).await?;
        }
        let input: String = stage.refs.iter().map(|(n, o)| format!("create {n} {o}\n")).collect();
        let out = stage.git.cmd(["update-ref", "--stdin"]).stdin(input).output().await?;
        if !out.ok() {
            return Err(
                GmError::new(ErrorCode::BackupFailed, "the stored repository is incomplete")
                    .cause(&out.stderr)
                    .target(url.display()),
            );
        }
        if let Some(head) = default_branch(&stage.refs) {
            stage.git.ok(["symbolic-ref", "HEAD", &head]).await?;
        }
        Ok(stage)
    }

    async fn download(&self, ctx: &Ctx) -> Result<()> {
        match &self.store {
            Store::Bundles(m) => {
                let Some(last) = m.bundles.last() else { return Ok(()) };
                let (file, _) = self
                    .remote
                    .download(ctx, &self.git, self.work.path(), Some(&last.file))
                    .await?;
                self.git.ok(["bundle", "unbundle", &file.to_string_lossy()]).await?;
                std::fs::remove_file(file)?;
            }
            // More than one exists only when an upload was interrupted. Together they have it all.
            Store::Archive { files, .. } => {
                for name in files {
                    let local = self.work.path().join("download.tar.gz");
                    self.remote.fetch(name, &local).await?;
                    if Some(sha1_file(&local)?.as_str()) != archive_sum(name) {
                        return Err(
                            GmError::new(ErrorCode::BackupFailed, "the downloaded archive is damaged").target(name),
                        );
                    }
                    let sum = archive_sum(name).unwrap_or_default();
                    let packs = extract_objects(&local, &self.dir.join("objects"), sum)?;
                    std::fs::remove_file(&local)?;
                    for p in packs {
                        // Checks every object and writes a new index.
                        self.git.ok(["index-pack", &p.to_string_lossy()]).await?;
                    }
                }
            }
        }
        let tips: Vec<String> = self.refs.values().cloned().collect();
        self.git.new_objects(&tips, &[]).await.map(drop).map_err(|e| {
            GmError::new(ErrorCode::BackupFailed, "the stored repository is incomplete")
                .cause(e)
                .target(self.url.display())
        })
    }

    /// The address that Git uses.
    pub fn at(&self) -> &RemoteUrl {
        &self.at
    }

    /// Makes Git use the stage wherever the address of the storage is meant.
    pub fn redirect(&self, git: Git) -> Git {
        ["insteadOf", "pushInsteadOf"].iter().fold(git, |g, k| {
            g.with_config(&format!("url.{}.{k}", self.at.as_str()), self.url.as_str())
        })
    }

    pub fn redirect_repo(&self, repo: &Repo) -> Repo {
        Repo {
            git: self.redirect(repo.git.clone()),
            ..repo.clone()
        }
    }

    pub async fn upload_lfs(&self, repo: &Repo, files: &[LfsFile]) -> Result<()> {
        self.remote.upload_lfs(repo, files).await
    }

    /// Where the files of Git LFS are, for a restore.
    pub fn storage(&self) -> &Remote {
        &self.remote
    }

    /// Writes the present refs of the stage to the storage. After a purge, `taint` names the
    /// history that no older copy may keep.
    pub async fn commit(&self, ctx: &Ctx, taint: Option<(&Repo, &Taint)>) -> Result<Vec<String>> {
        let now = self.git.local_refs("refs/").await?;
        if now == self.refs {
            return Ok(vec![]);
        }
        let current = Store::read(ctx, &self.git, &self.remote, &self.url, &mut vec![]).await?;
        if current.state() != self.store.state() {
            return Err(GmError::new(
                ErrorCode::RemoteChanged,
                "the storage changed while this operation ran; nothing was uploaded",
            )
            .target(self.url.display())
            .hint("another computer uploaded something; fetch, review and retry"));
        }
        match &self.store {
            Store::Bundles(manifest) => {
                if now.is_empty() {
                    return Err(
                        GmError::new(ErrorCode::Unsupported, "a bundle needs at least one branch or tag")
                            .hint("to remove the whole copy, delete its directory with rclone"),
                    );
                }
                let objects = self.dir.join("objects");
                let mut warnings = self.remote.upload(ctx, &self.git, &objects, &now, manifest).await?;
                if let Some((repo, taint)) = taint {
                    warnings.extend(self.purge_older(ctx, repo, taint).await?);
                }
                Ok(warnings)
            }
            Store::Archive { files, .. } => self.upload_archive(&now, files).await,
        }
    }

    /// Deletes older bundles that hold purged history and nothing else that is missing in the
    /// newest one.
    pub async fn purge_older(&self, ctx: &Ctx, repo: &Repo, taint: &Taint) -> Result<Vec<String>> {
        let mut warnings = vec![];
        if !matches!(self.store, Store::Bundles(_)) || taint.is_empty() {
            return Ok(warnings);
        }
        let (manifest, _) = self.remote.manifest(ctx, &self.git).await?;
        let Some((last, older)) = manifest.bundles.split_last() else {
            return Ok(warnings);
        };
        let newest: Vec<String> = last.refs.values().cloned().collect();
        let mut gone = vec![];
        for b in older {
            let (hit, unknown) = taint.affected(repo, &b.refs).await?;
            if hit.is_empty() && unknown.is_empty() {
                continue;
            }
            let tips: Vec<String> = b.refs.values().cloned().collect();
            let others = if unknown.is_empty() {
                let blocked: std::collections::BTreeSet<&String> = taint.operations.values().flatten().collect();
                repo.git
                    .commits(&tips, &newest)
                    .await?
                    .iter()
                    .filter(|c| !blocked.contains(c))
                    .count()
            } else {
                usize::MAX
            };
            if others == 0 {
                gone.push(b.file.clone());
            } else {
                warnings.push(format!(
                    "the older bundle {} can contain purged history and also has commits that exist nowhere else here, so gm kept it; look at it with `gm restore --from-remote`, then delete it with rclone",
                    b.file
                ));
            }
        }
        warnings.extend(self.remote.delete_bundles(&manifest, &gone).await?);
        Ok(warnings)
    }

    async fn upload_archive(&self, refs: &Refs, old: &[String]) -> Result<Vec<String>> {
        let dir = self.work.path().join("repo");
        let tar = self.work.path().join("upload.tar.gz");
        let _ = std::fs::remove_dir_all(&dir);
        self.build(refs, &dir).await?;
        write_archive(&dir, &tar)?;
        let sum = sha1_file(&tar)?;
        let name = format!("repo-{sum}.tar.gz");
        self.remote.store(&tar, &name).await?;
        let copy = self.work.path().join("check.tar.gz");
        let same = match self.remote.fetch(&name, &copy).await {
            Ok(()) => sha1_file(&copy)? == sum,
            Err(_) => false,
        };
        let mut index: String = refs.iter().map(|(n, o)| format!("{o} {n}\n")).collect();
        let head = default_branch(refs).unwrap_or_else(|| "refs/heads/main".into());
        index.push_str(&format!("@{head} HEAD\n"));
        let written = same
            && self.remote.write("refs", index.clone().into_bytes()).await.is_ok()
            && self.remote.read("refs").await?.as_deref() == Some(index.as_str());
        if !written {
            if !same {
                // The list still names the old state, and the old archive is still there.
                let _ = self.remote.delete(&name).await;
            }
            return err(
                ErrorCode::BackupFailed,
                "the storage does not show what was uploaded; the previous archive was kept",
            );
        }
        let mut warnings = vec![];
        for f in old.iter().filter(|f| **f != name) {
            if !self.remote.delete(f).await? {
                warnings.push(format!(
                    "the old archive {f} was not deleted; git-remote-rclone refuses to work while two exist, and the next `gm push` or `gm sync` tries again"
                ));
            }
        }
        Ok(warnings)
    }

    /// A complete repository without links to other object directories.
    async fn build(&self, refs: &Refs, dir: &Path) -> Result<()> {
        let path = dir.to_string_lossy().into_owned();
        let format = self.git.ok(["rev-parse", "--show-object-format"]).await?;
        let format = format!("--object-format={format}");
        self.git
            .ok(["init", "--quiet", "--bare", "--template=", &format, "--", &path])
            .await?;
        let git = self.git.clone().with_env("GIT_DIR", &path);
        let link = dir.join("objects/info/alternates");
        std::fs::create_dir_all(dir.join("objects/info"))?;
        std::fs::write(&link, format!("{}\n", self.dir.join("objects").display()))?;
        let input: String = refs.iter().map(|(n, o)| format!("create {n} {o}\n")).collect();
        let out = git.cmd(["update-ref", "--stdin"]).stdin(input).output().await?;
        if !out.ok() {
            return Err(crate::git::git_error("git update-ref", &out.stderr));
        }
        if let Some(head) = default_branch(refs) {
            git.ok(["symbolic-ref", "HEAD", &head]).await?;
        }
        git.ok(["pack-refs", "--all"]).await?;
        git.ok(["repack", "-a", "-d", "-q"]).await?;
        std::fs::remove_file(&link)?;
        // Proves that the copy stands on its own.
        git.ok(["fsck", "--connectivity-only", "--no-dangling", "--no-progress"])
            .await
            .map(drop)
    }
}

pub(crate) fn default_branch(refs: &Refs) -> Option<String> {
    ["refs/heads/main", "refs/heads/master"]
        .iter()
        .find(|h| refs.contains_key(**h))
        .map(|h| (*h).to_owned())
        .or_else(|| refs.keys().find(|n| n.starts_with("refs/heads/")).cloned())
}

fn sha1_file(path: &Path) -> Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hash = Sha1::new();
    let mut buf = vec![0u8; 256 << 10];
    loop {
        match std::io::Read::read(&mut file, &mut buf)? {
            0 => return Ok(hex::encode(hash.finalize())),
            n => hash.update(&buf[..n]),
        }
    }
}

fn write_archive(dir: &Path, to: &Path) -> Result<()> {
    let file = crate::fsutil::create_private(to)?;
    let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(file, flate2::Compression::default()));
    // Without the names and numbers of this computer's users.
    tar.mode(tar::HeaderMode::Deterministic);
    tar.append_dir_all("repo", dir)?;
    tar.into_inner()?.finish()?.sync_all()?;
    Ok(())
}

/// Takes only objects out of a stored archive. Hooks, settings and links stay out, because Git
/// could run programs that they name. Returns the packs, which still need an index.
fn extract_objects(archive: &Path, objects: &Path, label: &str) -> Result<Vec<PathBuf>> {
    let hex = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_hexdigit());
    let damaged = |e: std::io::Error| GmError::new(ErrorCode::BackupFailed, "the stored archive is damaged").cause(e);
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(std::fs::File::open(archive)?));
    let mut packs = vec![];
    for entry in tar.entries().map_err(damaged)? {
        let mut entry = entry.map_err(damaged)?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let path = entry.path().map_err(damaged)?.to_string_lossy().into_owned();
        let parts: Vec<&str> = path.trim_start_matches("./").split('/').collect();
        let to = match parts.as_slice() {
            ["repo", "objects", "pack", f] if f.ends_with(".pack") => {
                let p = objects.join(format!("pack/pack-{label}-{}.pack", packs.len()));
                packs.push(p.clone());
                p
            }
            ["repo", "objects", d, f] if d.len() == 2 && hex(d) && hex(f) => {
                std::fs::create_dir_all(objects.join(d))?;
                objects.join(d).join(f)
            }
            _ => continue,
        };
        if !to.exists() {
            std::io::copy(&mut entry, &mut std::fs::File::create(&to)?).map_err(damaged)?;
        }
    }
    Ok(packs)
}
