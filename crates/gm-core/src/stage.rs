//! Storage without a Git server: gm keeps the whole repository there as files.
//!
//! A stage is a private bare repository that shows the stored state. Git reads from it and pushes
//! to it like to any other repository, so leases, rescue refs, scans and the check of the result
//! are the same as everywhere else. Only [`Stage::commit`] changes the storage.
//!
//! Three formats exist: versioned bundles (`rclone-bundle://`), the single archive of
//! git-remote-rclone (`rclone://`) and a tree on IPFS (`ipfs://`).
//!
//! The Git helpers of Gitopia, GOSH, Reticulum and Keybase also work behind a stage. They push only
//! refs that exist under their own name, while gm sends commits by their ID. The one of Gitopia
//! also writes its LFS server into the settings of the repository in which it runs, and the one of
//! Keybase may copy every object of that repository.

use crate::bundle_remote::{Manifest, Remote, SCHEME};
use crate::ctx::Ctx;
use crate::error::{ErrorCode, GmError, Result, err};
use crate::fsutil::WorkDir;
use crate::git::{Git, Refs, Repo, check_ref_name, git_error, is_oid};
use crate::ipfs::{self, Ipfs};
use crate::lfs::{self, LfsFile};
use crate::policy::Taint;
use crate::remote_url::RemoteUrl;
use sha1::{Digest, Sha1};
use std::path::{Path, PathBuf};

/// The scheme of git-remote-rclone. gm reads and writes its files without that program, which
/// cannot replace or delete refs and changes the IDs of some commits.
pub const ARCHIVE_SCHEME: &str = "rclone";

/// Whether gm needs a stage for this address.
pub fn is_stored(url: &RemoteUrl) -> bool {
    [SCHEME, ARCHIVE_SCHEME, ipfs::SCHEME].contains(&url.scheme.as_str()) || is_helper(url)
}

fn is_helper(url: &RemoteUrl) -> bool {
    ["gitopia", "gosh", "rns", "keybase"].contains(&url.scheme.as_str())
}

/// A network behind a Git helper that needs a repository of its own.
pub struct Helper {
    url: RemoteUrl,
    git: Git,
    /// Holds the repository of `git`.
    _work: WorkDir,
}

impl Helper {
    async fn new(ctx: &Ctx, url: &RemoteUrl) -> Result<Self> {
        let work = WorkDir::new(&ctx.paths.cache)?;
        let path = work.path().to_string_lossy().into_owned();
        let git = Git::new(ctx, work.path())?.with_env("GIT_DIR", &path);
        git.ok(["init", "--quiet", "--bare", "--template="]).await?;
        Ok(Self {
            url: url.clone(),
            git,
            _work: work,
        })
    }

    async fn refs(&self) -> Result<Refs> {
        self.git.ls_remote(self.url.as_str()).await
    }

    /// The LFS server that the helper finds, as settings for git-lfs.
    async fn lfs_server(&self) -> Result<Vec<(String, String)>> {
        let own = lfs::keybase(&self.url);
        if !own.is_empty() {
            return Ok(own);
        }
        self.refs().await?;
        let Some(server) = self.git.config_get("lfs.url").await? else {
            return Err(
                GmError::new(ErrorCode::NotFound, "the network did not name a server for Git LFS")
                    .target(self.url.display()),
            );
        };
        Ok(vec![
            ("lfs.url".into(), server),
            ("credential.helper".into(), String::new()),
            ("credential.helper".into(), self.url.scheme.clone()),
        ])
    }

    /// Sends the difference between `old` and `new` from the complete repository `git`.
    async fn push(&self, git: &Git, old: &Refs, new: &Refs) -> Result<Vec<String>> {
        let mut specs: Vec<String> = old
            .keys()
            .filter(|n| !new.contains_key(*n))
            .map(|n| format!(":{n}"))
            .collect();
        for (n, o) in new.iter().filter(|(n, o)| old.get(*n) != Some(o)) {
            let forced = match old.get(n) {
                Some(before) => n.starts_with("refs/tags/") || git.is_ancestor(before, o).await? != Some(true),
                None => false,
            };
            specs.push(format!("{}{n}:{n}", if forced { "+" } else { "" }));
        }
        let out = git
            .push()
            .arg("--no-verify")
            .arg("--")
            .arg(self.url.as_str())
            .args(specs)
            .timeout(std::time::Duration::from_secs(3600))
            .output()
            .await;
        let problem = match out {
            Ok(o) if o.ok() => None,
            Ok(o) => Some(git_error("git push", &format!("{}\n{}", o.text(), o.stderr))),
            Err(e) => Some(e),
        };
        let after = self.refs().await;
        match (problem, after) {
            (None, Ok(a)) if a == *new => Ok(vec![]),
            (Some(e), Ok(a)) if a == *new => Ok(vec![format!(
                "the push reported an error, but the remote has the new commits: {e}"
            )]),
            (Some(e), Ok(a)) if a == *old => Err(e),
            (None, Ok(a)) if a == *old => Err(GmError::new(
                ErrorCode::ExternalToolFailed,
                "the Git helper reported success, but the remote did not change",
            )),
            (e, Ok(_)) => {
                let mut p = GmError::new(
                    ErrorCode::PartialFailure,
                    "only a part of the changes reached the remote",
                )
                .hint("run the same command again; it compares first and sends only what is missing");
                if let Some(e) = e {
                    p = p.cause(e);
                }
                Err(p)
            }
            (Some(e), Err(_)) => Err(e),
            (None, Err(e)) => Ok(vec![format!("the result could not be read back: {e}")]),
        }
    }
}

/// The programs that hold the files.
pub enum Storage {
    Helper(Helper),
    Rclone(Remote),
    Ipfs(Ipfs),
}

impl Storage {
    pub async fn new(ctx: &Ctx, url: &RemoteUrl) -> Result<Self> {
        Ok(if url.scheme == ipfs::SCHEME {
            Self::Ipfs(Ipfs::new(ctx, url)?)
        } else if is_helper(url) {
            Self::Helper(Helper::new(ctx, url).await?)
        } else {
            Self::Rclone(Remote::new(ctx, url)?)
        })
    }

    pub async fn upload_lfs(&self, repo: &Repo, files: &[LfsFile]) -> Result<()> {
        match self {
            Self::Rclone(r) => r.upload_lfs(repo, files).await,
            Self::Ipfs(i) => i.upload_lfs(&lfs::store(repo).await?, files).await,
            Self::Helper(_) if files.is_empty() => Ok(()),
            Self::Helper(h) => {
                let server = h.lfs_server().await?;
                lfs::push(&repo.git, lfs::Server::Helper(&h.url, &server), files).await
            }
        }
    }

    /// Gets files of Git LFS back into the clone `git` with the LFS directory `store`. Returns
    /// those that the storage does not have.
    pub async fn download_lfs(&self, git: &Git, store: &Path, files: &[LfsFile]) -> Result<Vec<LfsFile>> {
        match self {
            Self::Helper(h) => {
                let server = h.lfs_server().await?;
                lfs::fetch(git, store, lfs::Server::Helper(&h.url, &server), files).await?;
                Ok(vec![])
            }
            Self::Rclone(r) => r.download_lfs(store, files).await,
            Self::Ipfs(i) => i.download_lfs(store, files).await,
        }
    }
}

enum Store {
    Bundles(Manifest),
    Archive { index: String, files: Vec<String> },
    Tree { cid: String, refs: Refs },
    Network(Refs),
}

impl Store {
    async fn read(ctx: &Ctx, git: &Git, storage: &Storage, url: &RemoteUrl, notes: &mut Vec<String>) -> Result<Self> {
        let remote = match storage {
            Storage::Rclone(r) => r,
            Storage::Ipfs(i) => {
                let cid = i.resolve().await?;
                let refs = i.refs(ctx, &cid).await?;
                return Ok(Self::Tree { cid, refs });
            }
            Storage::Helper(h) => return Ok(Self::Network(h.refs().await?)),
        };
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
            Self::Tree { refs, .. } | Self::Network(refs) => Ok(refs.clone()),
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
            Self::Tree { cid, .. } => cid.clone(),
            Self::Network(refs) => refs.iter().map(|(n, o)| format!("{o} {n}\n")).collect(),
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
    let storage = Storage::new(ctx, url).await?;
    Store::read(ctx, git, &storage, url, &mut vec![]).await?.refs()
}

pub struct Stage {
    url: RemoteUrl,
    at: RemoteUrl,
    git: Git,
    dir: PathBuf,
    /// The stored refs when the stage was opened.
    pub refs: Refs,
    storage: Storage,
    store: Store,
    pub notes: Vec<String>,
    work: WorkDir,
}

impl Stage {
    /// Prepares the stage. Objects that `objects` already has are not downloaded.
    pub async fn open(ctx: &Ctx, git: &Git, objects: Option<&Path>, url: &RemoteUrl) -> Result<Self> {
        let mut notes = vec![];
        let storage = Storage::new(ctx, url).await?;
        let store = Store::read(ctx, git, &storage, url, &mut notes).await?;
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
            ("receive.denyDeleteCurrent", "ignore"),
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
            storage,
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
        match (&self.store, &self.storage) {
            (Store::Network(_), Storage::Helper(h)) => {
                let specs = ["heads", "tags"].map(|k| format!("+refs/{k}/*:refs/gm/in/{k}/*"));
                self.git
                    .ok([
                        "fetch",
                        "--quiet",
                        "--no-tags",
                        "--no-write-fetch-head",
                        "--",
                        h.url.as_str(),
                    ]
                    .into_iter()
                    .chain(specs.iter().map(String::as_str)))
                    .await?;
                for name in self.git.local_refs("refs/gm/in/").await?.keys() {
                    self.git.delete_ref(name).await?;
                }
            }
            (Store::Tree { cid, .. }, Storage::Ipfs(i)) => {
                if let Some(from) = i.objects(cid, self.work.path()).await? {
                    let packs = take_objects(&from, &self.dir.join("objects"))?;
                    self.index_packs(packs).await?;
                    std::fs::remove_dir_all(from)?;
                }
            }
            (Store::Bundles(m), Storage::Rclone(remote)) => {
                let Some(last) = m.bundles.last() else { return Ok(()) };
                let (file, _) = remote
                    .download(ctx, &self.git, self.work.path(), Some(&last.file))
                    .await?;
                self.git.ok(["bundle", "unbundle", &file.to_string_lossy()]).await?;
                std::fs::remove_file(file)?;
            }
            // More than one exists only when an upload was interrupted. Together they have it all.
            (Store::Archive { files, .. }, Storage::Rclone(remote)) => {
                for name in files {
                    let local = self.work.path().join("download.tar.gz");
                    remote.fetch(name, &local).await?;
                    if Some(sha1_file(&local)?.as_str()) != archive_sum(name) {
                        return Err(
                            GmError::new(ErrorCode::BackupFailed, "the downloaded archive is damaged").target(name),
                        );
                    }
                    let sum = archive_sum(name).unwrap_or_default();
                    let packs = extract_objects(&local, &self.dir.join("objects"), sum)?;
                    std::fs::remove_file(&local)?;
                    self.index_packs(packs).await?;
                }
            }
            _ => return Err(mismatch()),
        }
        let tips: Vec<String> = self.refs.values().cloned().collect();
        self.git.new_objects(&tips, &[]).await.map(drop).map_err(|e| {
            GmError::new(ErrorCode::BackupFailed, "the stored repository is incomplete")
                .cause(e)
                .target(self.url.display())
        })
    }

    /// Checks every object and writes a new index.
    async fn index_packs(&self, packs: Vec<PathBuf>) -> Result<()> {
        for p in packs {
            self.git.ok(["index-pack", &p.to_string_lossy()]).await?;
        }
        Ok(())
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
        self.storage.upload_lfs(repo, files).await
    }

    /// Where the files of Git LFS are, for a restore.
    pub fn storage(&self) -> &Storage {
        &self.storage
    }

    /// Writes the present refs of the stage to the storage. After a purge, `taint` names the
    /// history that no older copy may keep.
    pub async fn commit(&self, ctx: &Ctx, taint: Option<(&Repo, &Taint)>) -> Result<Vec<String>> {
        let now = self.git.local_refs("refs/").await?;
        let pending = matches!(&self.storage, Storage::Ipfs(i) if i.has_pending());
        if now == self.refs && !pending {
            return Ok(vec![]);
        }
        let current = Store::read(ctx, &self.git, &self.storage, &self.url, &mut vec![]).await?;
        if current.state() != self.store.state() {
            return Err(GmError::new(
                ErrorCode::RemoteChanged,
                "the storage changed while this operation ran; nothing was uploaded",
            )
            .target(self.url.display())
            .hint("another computer uploaded something; fetch, review and retry"));
        }
        let mut warnings = match (&self.store, &self.storage) {
            (Store::Network(before), Storage::Helper(h)) => {
                // Libraries inside the helpers do not all follow links to other object stores.
                let dir = self.work.path().join("push.git");
                self.build(&now, &dir).await?;
                let path = dir.to_string_lossy().into_owned();
                let git = Git::new(ctx, &dir)?.with_env("GIT_DIR", &path);
                return h.push(&git, before, &now).await;
            }
            (Store::Tree { cid, .. }, Storage::Ipfs(i)) => {
                let tree = self.work.path().join("tree.git");
                self.build_tree(&now, &tree).await?;
                let tips: Vec<String> = now.values().cloned().collect();
                let keep = match taint {
                    Some(_) => Some(lfs::pointers(&self.git, &tips, &[]).await?),
                    None => None,
                };
                let mut notes = i.replace(&tree, cid, keep.as_deref()).await?;
                if taint.is_some() {
                    notes.push("this node no longer keeps the old state, but its blocks stay until `ipfs repo gc` runs, and other nodes may keep them".into());
                }
                return Ok(notes);
            }
            (Store::Bundles(manifest), Storage::Rclone(remote)) => {
                if now.is_empty() {
                    return Err(
                        GmError::new(ErrorCode::Unsupported, "a bundle needs at least one branch or tag")
                            .hint("to remove the whole copy, delete its directory with rclone"),
                    );
                }
                let objects = self.dir.join("objects");
                remote.upload(ctx, &self.git, &objects, &now, manifest).await?
            }
            (Store::Archive { files, .. }, Storage::Rclone(remote)) => self.upload_archive(remote, &now, files).await?,
            _ => return Err(mismatch()),
        };
        if let Some((repo, taint)) = taint {
            warnings.extend(self.purge_older(ctx, repo, taint).await?);
        }
        Ok(warnings)
    }

    /// Deletes the files of Git LFS that only purged history used. `tips` is everything that the
    /// storage still has.
    async fn purge_lfs(&self, remote: &Remote, tips: &[String]) -> Result<Vec<String>> {
        let stored = remote.list("lfs").await?;
        if stored.is_empty() {
            return Ok(vec![]);
        }
        let known = self.git.existing(tips.iter()).await?;
        if !tips.iter().all(|t| known.contains(t)) {
            return Ok(vec![
                "an older bundle has commits that are missing here, so gm cannot tell which Git LFS files it needs and kept all of them; files of the purged history can be among them. Fetch it with `gm restore --from-remote`, or delete `lfs/` files with rclone".into(),
            ]);
        }
        let used = lfs::pointers(&self.git, tips, &[]).await?;
        let (mut gone, mut left) = (0, vec![]);
        for name in stored.keys().filter(|n| !used.iter().any(|f| f.oid == **n)) {
            if remote.delete(&format!("lfs/{name}")).await? {
                gone += 1;
            } else {
                left.push(name.as_str());
            }
        }
        let mut notes = vec![];
        if gone > 0 {
            notes.push(format!("deleted {gone} Git LFS file(s) that nothing uses any more"));
        }
        if !left.is_empty() {
            notes.push(format!(
                "the storage still has Git LFS files that can belong to the purged history; delete them with rclone: lfs/{}",
                left.join(", lfs/")
            ));
        }
        Ok(notes)
    }

    /// Deletes older bundles that hold purged history and nothing else that is missing in the
    /// newest one.
    pub async fn purge_older(&self, ctx: &Ctx, repo: &Repo, taint: &Taint) -> Result<Vec<String>> {
        let mut warnings = vec![];
        let Storage::Rclone(remote) = &self.storage else {
            return Ok(warnings);
        };
        if taint.is_empty() {
            return Ok(warnings);
        }
        if matches!(self.store, Store::Archive { .. }) {
            let now: Vec<String> = self.git.local_refs("refs/").await?.into_values().collect();
            return self.purge_lfs(remote, &now).await;
        }
        let (manifest, _) = remote.manifest(ctx, &self.git).await?;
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
        warnings.extend(remote.delete_bundles(&manifest, &gone).await?);
        // Older bundles with other history stay, and so do the files that they need.
        let kept = manifest.bundles.iter().filter(|b| !gone.contains(&b.file));
        let tips: std::collections::BTreeSet<String> = kept.flat_map(|b| b.refs.values().cloned()).collect();
        let tips: Vec<String> = tips.into_iter().collect();
        warnings.extend(self.purge_lfs(remote, &tips).await?);
        Ok(warnings)
    }

    async fn upload_archive(&self, remote: &Remote, refs: &Refs, old: &[String]) -> Result<Vec<String>> {
        let dir = self.work.path().join("repo");
        let tar = self.work.path().join("upload.tar.gz");
        let _ = std::fs::remove_dir_all(&dir);
        self.build(refs, &dir).await?;
        write_archive(&dir, &tar)?;
        let sum = sha1_file(&tar)?;
        let name = format!("repo-{sum}.tar.gz");
        remote.store(&tar, &name).await?;
        let copy = self.work.path().join("check.tar.gz");
        let same = match remote.fetch(&name, &copy).await {
            Ok(()) => sha1_file(&copy)? == sum,
            Err(_) => false,
        };
        let mut index: String = refs.iter().map(|(n, o)| format!("{o} {n}\n")).collect();
        let head = default_branch(refs).unwrap_or_else(|| "refs/heads/main".into());
        index.push_str(&format!("@{head} HEAD\n"));
        let written = same
            && remote.write("refs", index.clone().into_bytes()).await.is_ok()
            && remote.read("refs").await?.as_deref() == Some(index.as_str());
        if !written {
            if !same {
                // The list still names the old state, and the old archive is still there.
                let _ = remote.delete(&name).await;
            }
            return err(
                ErrorCode::BackupFailed,
                "the storage does not show what was uploaded; the previous archive was kept",
            );
        }
        let mut warnings = vec![];
        for f in old.iter().filter(|f| **f != name) {
            if !remote.delete(f).await? {
                warnings.push(format!(
                    "the old archive {f} was not deleted; git-remote-rclone refuses to work while two exist, and the next `gm push` or `gm sync` tries again"
                ));
            }
        }
        Ok(warnings)
    }

    /// The files that Git's plain HTTP transport and Git-IPFS-Remote-Bridge read. Every object is
    /// a file of its own, so a later state shares the unchanged ones.
    async fn build_tree(&self, refs: &Refs, dir: &Path) -> Result<()> {
        let path = dir.to_string_lossy().into_owned();
        let format = self.git.ok(["rev-parse", "--show-object-format"]).await?;
        let format = format!("--object-format={format}");
        self.git
            .ok(["init", "--quiet", "--bare", "--template=", &format, "--", &path])
            .await?;
        let git = self.git.clone().with_env("GIT_DIR", &path);
        if !refs.is_empty() {
            let from = self.dir.to_string_lossy();
            git.ok([
                "-c",
                "fetch.unpackLimit=2147483647",
                "fetch",
                "--quiet",
                "--no-write-fetch-head",
                "--no-auto-maintenance",
                "--",
                &from,
                "+refs/*:refs/*",
            ])
            .await?;
        }
        if git.local_refs("refs/").await? != *refs {
            return err(ErrorCode::BackupFailed, "the prepared repository is incomplete");
        }
        let head = default_branch(refs).unwrap_or_else(|| "refs/heads/main".into());
        git.ok(["symbolic-ref", "HEAD", &head]).await?;
        git.ok(["update-server-info"]).await?;
        git.ok(["fsck", "--connectivity-only", "--no-dangling", "--no-progress"])
            .await?;
        // Settings are not part of the repository, and an empty list keeps its place.
        std::fs::remove_file(dir.join("config"))?;
        for (f, text) in [("info/refs", ""), ("objects/info/packs", "\n")] {
            if !dir.join(f).exists() {
                std::fs::write(dir.join(f), text)?;
            }
        }
        Ok(())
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

/// Both come from the same address, so this cannot happen.
fn mismatch() -> GmError {
    GmError::new(ErrorCode::Internal, "the storage does not match its format")
}

/// The branch that a clone checks out, for storage that does not name one.
pub fn default_branch(refs: &Refs) -> Option<String> {
    // A saved commit is not where work goes on.
    let saved = |n: &str| n.split('/').any(|p| p.starts_with("op-2") && p.contains('T'));
    ["refs/heads/main", "refs/heads/master"]
        .iter()
        .find(|h| refs.contains_key(**h))
        .map(|h| (*h).to_owned())
        .or_else(|| {
            let mut heads = refs.keys().filter(|n| n.starts_with("refs/heads/"));
            let first = heads.clone().next();
            heads.find(|n| !saved(n)).or(first).cloned()
        })
}

fn sha1_file(path: &Path) -> Result<String> {
    Ok(digest::<Sha1>(&mut std::fs::File::open(path)?)?)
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
            ["repo", "objects", d, f] if d.len() == 2 && is_hex(d) && is_hex(f) => {
                take_loose(&mut entry, objects, d, f)?;
                continue;
            }
            _ => continue,
        };
        if !to.exists() {
            std::io::copy(&mut entry, &mut std::fs::File::create(&to)?).map_err(damaged)?;
        }
    }
    Ok(packs)
}

/// The same for a directory that came from IPFS. It can hold links, which are left out.
fn take_objects(from: &Path, objects: &Path) -> Result<Vec<PathBuf>> {
    let mut packs = vec![];
    for d in std::fs::read_dir(from)? {
        let d = d?;
        let dir = d.file_name().to_string_lossy().into_owned();
        if !d.file_type()?.is_dir() {
            continue;
        }
        for f in std::fs::read_dir(d.path())? {
            let f = f?;
            let name = f.file_name().to_string_lossy().into_owned();
            if !f.file_type()?.is_file() {
                continue;
            }
            if dir == "pack" && name.ends_with(".pack") {
                let to = objects.join(format!("pack/pack-ipfs-{}.pack", packs.len()));
                std::fs::copy(f.path(), &to)?;
                packs.push(to);
            } else if dir.len() == 2 && is_hex(&dir) && is_hex(&name) {
                take_loose(&mut std::fs::File::open(f.path())?, objects, &dir, &name)?;
            }
        }
    }
    Ok(packs)
}

fn is_hex(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Stores one object that has a file of its own. Git does not compare the content of such a file
/// with its name, so gm does.
fn take_loose(from: &mut dyn std::io::Read, objects: &Path, dir: &str, name: &str) -> Result<()> {
    let damaged = || {
        GmError::new(ErrorCode::BackupFailed, "a stored object does not match its ID").target(format!("{dir}{name}"))
    };
    let to = objects.join(dir).join(name);
    if to.exists() {
        return Ok(());
    }
    std::fs::create_dir_all(objects.join(dir))?;
    let part = to.with_extension("part");
    std::io::copy(from, &mut std::fs::File::create(&part)?)?;
    let mut content = flate2::read::ZlibDecoder::new(std::fs::File::open(&part)?);
    let sum = match name.len() + 2 {
        40 => digest::<Sha1>(&mut content),
        64 => digest::<sha2::Sha256>(&mut content),
        _ => return Err(damaged()),
    };
    if sum.map_err(|_| damaged())? != format!("{dir}{name}") {
        std::fs::remove_file(&part)?;
        return Err(damaged());
    }
    std::fs::rename(part, to)?;
    Ok(())
}

fn digest<D: Digest>(from: &mut dyn std::io::Read) -> std::io::Result<String> {
    let mut hash = D::new();
    let mut buf = vec![0u8; 256 << 10];
    loop {
        match from.read(&mut buf)? {
            0 => return Ok(hex::encode(hash.finalize())),
            n => hash.update(&buf[..n]),
        }
    }
}
