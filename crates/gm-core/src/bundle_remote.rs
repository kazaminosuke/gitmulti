//! Backups on rclone storage as versioned Git bundles.
//!
//! URL form: `rclone-bundle://<rclone remote>/<path>`. A bundle keeps every ref and the exact
//! commit IDs, and an old state is never overwritten.
//!
//! Storage has no locks, so two computers may write at the same time. The truth is therefore in
//! immutable files: each bundle has a record next to it (`<bundle>.json`). The manifest is only
//! an index, and gm rebuilds it when it is missing, damaged or incomplete.

use crate::ctx::Ctx;
use crate::error::{ErrorCode, GmError, Result, err};
use crate::exec::{Cmd, Output, require};
use crate::git::{Git, Refs, Repo};
use crate::journal::now;
use crate::lfs::{self, LfsFile};
use crate::paths::random_hex;
use crate::remote_url::RemoteUrl;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const SCHEME: &str = "rclone-bundle";
pub const MANIFEST: &str = "gm-manifest.json";
/// Above this size the upload is checked by size only instead of being downloaded again.
const READ_BACK: u64 = 256 << 20;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    pub file: String,
    pub created_at: String,
    pub size: u64,
    pub sha256: String,
    pub refs: Refs,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Manifest {
    pub version: u32,
    /// Newest last.
    pub bundles: Vec<Entry>,
}

pub struct Remote {
    program: PathBuf,
    name: String,
    path: String,
    timeout: std::time::Duration,
}

impl Remote {
    pub fn new(ctx: &Ctx, url: &RemoteUrl) -> Result<Self> {
        let bad = |m: &str| {
            GmError::new(ErrorCode::InvalidUrl, m)
                .target(url.as_str())
                .hint("use rclone-bundle://<rclone remote>/<path>, or rclone://<rclone remote>/<path> for the format of git-remote-rclone")
        };
        let (name, path) = match url.scheme.as_str() {
            SCHEME => (url.host.clone().unwrap_or_default(), url.path.clone()),
            crate::stage::ARCHIVE_SCHEME => {
                let raw = url.as_str();
                let raw = raw.strip_prefix("rclone::").unwrap_or(raw);
                match raw.strip_prefix("rclone://") {
                    // git-remote-rclone keeps the slash, which matters for local disks and SFTP.
                    Some(rest) => {
                        let (name, path) = rest.split_once('/').unwrap_or((rest, ""));
                        (name.to_owned(), format!("/{path}"))
                    }
                    None => {
                        let (name, path) = raw.split_once(':').ok_or_else(|| bad("no rclone remote"))?;
                        (name.to_owned(), path.to_owned())
                    }
                }
            }
            _ => return Err(bad("not an address of rclone storage")),
        };
        // A colon or comma would let the name carry an rclone connection string.
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'+'))
        {
            return Err(bad("invalid rclone remote name"));
        }
        let path = path.trim_end_matches('/').to_owned();
        let inner = path.strip_prefix('/').unwrap_or(&path);
        if inner.is_empty() || inner.split('/').any(|p| p.is_empty() || p == "." || p == "..") {
            return Err(bad("invalid path"));
        }
        Ok(Self {
            program: require("rclone", "pacman -S rclone, or https://rclone.org/downloads/")?,
            name,
            path,
            timeout: ctx.timeout(),
        })
    }

    fn cmd(&self) -> Cmd {
        Cmd::new(&self.program)
            .timeout(self.timeout)
            .env("RCLONE_ASK_PASSWORD", "false")
    }
    fn at(&self, file: &str) -> String {
        format!("{}:{}/{file}", self.name, self.path)
    }

    fn fail(&self, what: &str, stderr: &str) -> GmError {
        let s = stderr.to_ascii_lowercase();
        let code = if s.contains("no such host") || s.contains("dial tcp") || s.contains("timeout") {
            ErrorCode::Network
        } else if s.contains("quota") || s.contains("insufficient storage") {
            ErrorCode::LimitExceeded
        } else if s.contains("unauthorized") || s.contains("token") || s.contains("accessdenied") || s.contains("403") {
            ErrorCode::AuthFailed
        } else {
            ErrorCode::ExternalToolFailed
        };
        GmError::new(code, format!("rclone could not {what}"))
            .cause(stderr)
            .target(format!("{}:{}", self.name, self.path))
    }

    /// Type of the configured remote, for example `crypt`.
    pub async fn kind(&self) -> Result<String> {
        let out = self.cmd().args(["listremotes", "--json"]).output().await?;
        if !out.ok() {
            return Err(self.fail("list its remotes", &out.stderr));
        }
        let all: Vec<serde_json::Value> = serde_json::from_slice(&out.stdout).map_err(|_| {
            GmError::new(ErrorCode::ExternalToolFailed, "rclone printed an unknown format")
                .hint("update rclone to 1.68 or later")
        })?;
        all.iter()
            .find(|r| r["name"] == self.name.as_str())
            .and_then(|r| r["type"].as_str().map(str::to_owned))
            .ok_or_else(|| {
                GmError::new(ErrorCode::NotFound, format!("rclone has no remote named {}", self.name))
                    .hint("create it with `rclone config`")
            })
    }

    /// The index file as it is stored, or `None` when it cannot be used.
    async fn index(&self) -> Result<Option<Manifest>> {
        let out = self.cmd().arg("cat").arg(self.at(MANIFEST)).output().await?;
        match out.code {
            Some(0) => {
                let Ok(m) = serde_json::from_slice::<Manifest>(&out.stdout) else {
                    return Ok(None);
                };
                if m.version != 1 {
                    return err(
                        ErrorCode::Unsupported,
                        format!("the backup uses manifest version {}", m.version),
                    );
                }
                if m.bundles.iter().any(|b| !valid_file(&b.file)) {
                    return err(
                        ErrorCode::ExternalToolFailed,
                        "the backup manifest names an unexpected file",
                    );
                }
                Ok(Some(m))
            }
            // 3 and 4: directory or file not found.
            Some(3 | 4) => Ok(None),
            _ => Err(self.fail("read the backup manifest", &out.stderr)),
        }
    }

    /// Creates the directory. Storage without directories does nothing.
    pub async fn make(&self) -> Result<()> {
        let out = self
            .cmd()
            .arg("mkdir")
            .arg(self.at("").trim_end_matches('/'))
            .output()
            .await?;
        if out.ok() {
            Ok(())
        } else {
            Err(self.fail("create the directory", &out.stderr))
        }
    }

    pub async fn is_empty(&self) -> Result<bool> {
        Ok(self.files().await?.is_empty())
    }

    pub async fn size(&self) -> Result<u64> {
        Ok(self.files().await?.values().sum())
    }

    /// Names and sizes of the stored files.
    async fn files(&self) -> Result<BTreeMap<String, u64>> {
        self.list("").await
    }

    pub(crate) async fn list(&self, below: &str) -> Result<BTreeMap<String, u64>> {
        let out = self
            .cmd()
            .args(["lsjson", "--files-only", "--no-modtime"])
            .arg(self.at(below).trim_end_matches('/'))
            .output()
            .await?;
        match out.code {
            Some(0) => {}
            Some(3) => return Ok(BTreeMap::new()),
            _ => return Err(self.fail("list the backup", &out.stderr)),
        }
        let list: Vec<serde_json::Value> = serde_json::from_slice(&out.stdout)
            .map_err(|_| GmError::new(ErrorCode::ExternalToolFailed, "rclone printed an unknown format"))?;
        Ok(list
            .iter()
            .filter_map(|f| Some((f["Name"].as_str()?.to_owned(), f["Size"].as_u64().unwrap_or(0))))
            .collect())
    }

    async fn record(&self, file: &str) -> Option<Entry> {
        let out = self
            .cmd()
            .arg("cat")
            .arg(self.at(&format!("{file}.json")))
            .output()
            .await
            .ok()
            .filter(Output::ok)?;
        let entry: Entry = serde_json::from_slice(&out.stdout).ok()?;
        (entry.file == file).then_some(entry)
    }

    /// Reads a bundle that has no record. Bundles of older gm versions have none.
    async fn adopt(&self, ctx: &Ctx, git: &Git, file: &str) -> Result<Entry> {
        let work = crate::fsutil::WorkDir::new(&ctx.paths.cache)?;
        let local = work.path().join("bundle");
        self.fetch(file, &local).await?;
        let (size, sha256) = crate::backup::sha256_file(&local)?;
        let path = local.to_string_lossy().into_owned();
        let mut refs: Refs = git
            .ok(["bundle", "list-heads", &path])
            .await?
            .lines()
            .filter_map(|l| l.split_once(' '))
            .map(|(o, n)| (n.to_owned(), o.to_owned()))
            .collect();
        refs.retain(|n, _| n.starts_with("refs/"));
        // Restoring it once is the only proof that it is complete.
        crate::restore::bundle_to_dir(
            ctx,
            &local,
            &refs,
            &work.path().join("check"),
            file,
            crate::restore::LfsSource::Nowhere,
        )
        .await?;
        Ok(Entry {
            file: file.into(),
            created_at: now(),
            size,
            sha256,
            refs,
        })
    }

    /// The stored bundles, newest last, and what a person should know about them.
    pub async fn manifest(&self, ctx: &Ctx, git: &Git) -> Result<(Manifest, Vec<String>)> {
        let index = self.index().await?;
        let usable = index.is_some();
        let files = self.files().await?;
        let mut warnings = vec![];
        let mut found: BTreeMap<String, Entry> = index
            .map(|m| m.bundles)
            .unwrap_or_default()
            .into_iter()
            .map(|b| (b.file.clone(), b))
            .collect();
        let listed = found.len();
        found.retain(|f, _| files.contains_key(f));
        if found.len() < listed {
            warnings.push(format!(
                "{} bundle(s) named in the manifest no longer exist on the storage",
                listed - found.len()
            ));
        }
        for file in files.keys().filter(|f| valid_file(f)) {
            if found.contains_key(file) {
                continue;
            }
            let entry = match self.record(file).await {
                Some(e) => Ok(e),
                // Another computer may be uploading it right now.
                None if usable => Err(GmError::new(
                    ErrorCode::NotFound,
                    "it has no record; the upload may be incomplete",
                )),
                None => self.adopt(ctx, git, file).await,
            };
            match entry {
                Ok(e) => {
                    warnings.push(format!("the manifest did not name the bundle {file}; gm uses it again"));
                    found.insert(file.clone(), e);
                }
                Err(e) => warnings.push(format!("the bundle {file} was left out: {e}")),
            }
        }
        // The file names contain the time and sort by it.
        let bundles = found.into_values().collect();
        Ok((Manifest { version: 1, bundles }, warnings))
    }

    /// A small file, or nothing when it does not exist.
    pub(crate) async fn read(&self, file: &str) -> Result<Option<String>> {
        let out = self.cmd().arg("cat").arg(self.at(file)).output().await?;
        match out.code {
            Some(0) => Ok(Some(out.text())),
            // 3 and 4: directory or file not found.
            Some(3 | 4) => Ok(None),
            _ => Err(self.fail("read the storage", &out.stderr)),
        }
    }

    /// Uploads a file that did not exist before.
    pub(crate) async fn store(&self, local: &Path, file: &str) -> Result<()> {
        let out = self
            .cmd()
            .args(["copyto", "--immutable"])
            .arg(local)
            .arg(self.at(file))
            .output()
            .await?;
        if out.ok() {
            Ok(())
        } else {
            Err(self.fail("upload to the storage", &out.stderr))
        }
    }

    pub(crate) async fn delete(&self, file: &str) -> Result<bool> {
        Ok(self.cmd().arg("deletefile").arg(self.at(file)).output().await?.ok())
    }

    async fn put(&self, file: &str, value: &impl Serialize) -> Result<()> {
        self.write(file, serde_json::to_vec_pretty(value)?).await
    }

    pub(crate) async fn write(&self, file: &str, content: Vec<u8>) -> Result<()> {
        let out = self
            .cmd()
            .arg("rcat")
            .arg(self.at(file))
            .stdin(content)
            .output()
            .await?;
        if out.ok() {
            Ok(())
        } else {
            Err(self.fail("write to the storage", &out.stderr))
        }
    }

    /// Old bundles that hold nothing beyond the new one. The others stay, whatever their number.
    async fn redundant(&self, git: &Git, all: &[Entry], refs: &Refs, keep: usize) -> Result<Vec<String>> {
        let newest: Vec<String> = refs.values().cloned().collect();
        let mut out = vec![];
        for entry in &all[..all.len().saturating_sub(keep)] {
            let tips: Vec<String> = entry.refs.values().cloned().collect();
            let known = git.existing(&tips).await?;
            if tips.iter().all(|t| known.contains(t)) && git.new_objects(&tips, &newest).await?.is_empty() {
                out.push(entry.file.clone());
            }
        }
        Ok(out)
    }

    /// Uploads one bundle with exactly `refs`, whose commits are in the directory `objects`.
    pub async fn upload(
        &self,
        ctx: &Ctx,
        git: &Git,
        objects: &Path,
        refs: &Refs,
        manifest: &Manifest,
    ) -> Result<Vec<String>> {
        let mut warnings = vec![];
        let work = crate::fsutil::WorkDir::new(&ctx.paths.cache)?;
        let file = format!("gm-{}-{}.bundle", crate::journal::stamp(), random_hex(4)?);
        let local = work.path().join(&file);
        make_bundle(git, objects, refs, work.path(), &local).await?;
        let (size, sha256) = crate::backup::sha256_file(&local)?;

        self.store(&local, &file).await?;
        if size <= READ_BACK {
            let copy = work.path().join("check");
            self.fetch(&file, &copy).await?;
            if crate::backup::sha256_file(&copy)? != (size, sha256.clone()) {
                return err(
                    ErrorCode::BackupFailed,
                    "the uploaded bundle differs from the local one",
                );
            }
        } else {
            let out = self
                .cmd()
                .args(["lsjson", "--no-modtime"])
                .arg(self.at(&file))
                .output()
                .await?;
            let list: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
            if list[0]["Size"].as_u64() != Some(size) {
                return err(ErrorCode::BackupFailed, "the uploaded bundle has the wrong size");
            }
            warnings.push("the uploaded bundle is large, so only its size was compared".into());
        }

        let entry = Entry {
            file: file.clone(),
            created_at: now(),
            size,
            sha256,
            refs: refs.clone(),
        };
        self.put(&format!("{file}.json"), &entry).await?;

        let keep = ctx.config.backup.keep_bundles.max(1);
        let mut next = manifest.clone();
        next.bundles.push(entry);
        let old = self.redundant(git, &next.bundles, refs, keep).await?;
        // Another computer may write its own manifest at the same time. The records keep both
        // bundles; the loop makes it likely that the manifest also names both.
        let mut complete = false;
        for _ in 0..3 {
            next.version = 1;
            next.bundles.sort_by(|a, b| a.file.cmp(&b.file));
            next.bundles.dedup_by(|a, b| a.file == b.file);
            // The manifest changes before old files go, so it never names a missing file.
            next.bundles.retain(|b| !old.contains(&b.file));
            self.put(MANIFEST, &next).await?;
            let Some(stored) = self.index().await? else { continue };
            complete = next
                .bundles
                .iter()
                .all(|b| stored.bundles.iter().any(|s| s.file == b.file));
            if complete {
                break;
            }
            next.bundles.extend(stored.bundles);
        }
        if !complete {
            warnings.push(
                "the manifest does not name the new bundle yet; the next `gm sync` adds it from the bundle's own record"
                    .into(),
            );
        }
        warnings.extend(self.drop_files(&old).await?);
        if !old.is_empty() {
            warnings.push(format!(
                "deleted {} older bundle(s), because the new one contains everything in them",
                old.len()
            ));
        }
        if next.bundles.len() > keep {
            warnings.push(format!(
                "{} bundles are stored, more than backup.keep_bundles = {keep}, because the older ones hold commits that the new one does not have",
                next.bundles.len()
            ));
        }
        Ok(warnings)
    }

    /// Stores the files of Git LFS next to the bundles, each one once and under its checksum.
    pub async fn upload_lfs(&self, repo: &Repo, files: &[LfsFile]) -> Result<()> {
        if files.is_empty() {
            return Ok(());
        }
        let there = self.list("lfs").await?;
        let store = lfs::store(repo).await?;
        for f in files.iter().filter(|f| there.get(&f.oid) != Some(&f.size)) {
            self.store(&lfs::object_path(&store, &f.oid), &format!("lfs/{}", f.oid))
                .await?;
        }
        Ok(())
    }

    /// Gets files of Git LFS back into `store`. Returns those that the storage does not have.
    pub async fn download_lfs(&self, store: &Path, files: &[LfsFile]) -> Result<Vec<LfsFile>> {
        let mut missing = vec![];
        if files.is_empty() {
            return Ok(missing);
        }
        let there = self.list("lfs").await?;
        for f in files {
            let to = lfs::object_path(store, &f.oid);
            if to.exists() {
                continue;
            }
            if !there.contains_key(&f.oid) {
                missing.push(f.clone());
                continue;
            }
            let part = to.with_extension("part");
            if let Some(dir) = to.parent() {
                std::fs::create_dir_all(dir)?;
            }
            self.fetch(&format!("lfs/{}", f.oid), &part).await?;
            if crate::backup::sha256_file(&part)?.1 != f.oid {
                std::fs::remove_file(&part)?;
                return Err(GmError::new(ErrorCode::BackupFailed, "a stored Git LFS file is damaged").target(&f.oid));
            }
            std::fs::rename(&part, &to)?;
        }
        Ok(missing)
    }

    /// Deletes bundles and takes them out of the manifest.
    pub(crate) async fn delete_bundles(&self, manifest: &Manifest, files: &[String]) -> Result<Vec<String>> {
        if files.is_empty() {
            return Ok(vec![]);
        }
        let mut next = manifest.clone();
        next.bundles.retain(|b| !files.contains(&b.file));
        self.put(MANIFEST, &next).await?;
        let mut notes = self.drop_files(files).await?;
        notes.push(format!("deleted {} older bundle(s) with purged history", files.len()));
        Ok(notes)
    }

    async fn drop_files(&self, files: &[String]) -> Result<Vec<String>> {
        let mut warnings = vec![];
        for name in files {
            if self.delete(name).await? {
                // Older gm versions wrote no record.
                self.delete(&format!("{name}.json")).await?;
            } else {
                warnings.push(format!("the old bundle {name} was not deleted"));
            }
        }
        Ok(warnings)
    }

    pub(crate) async fn fetch(&self, file: &str, to: &Path) -> Result<()> {
        let out = self.cmd().arg("copyto").arg(self.at(file)).arg(to).output().await?;
        if out.ok() {
            Ok(())
        } else {
            Err(self.fail("download the bundle", &out.stderr))
        }
    }

    /// Downloads a bundle and checks it. The newest one by default.
    pub async fn download(&self, ctx: &Ctx, git: &Git, dir: &Path, file: Option<&str>) -> Result<(PathBuf, Entry)> {
        let (manifest, _) = self.manifest(ctx, git).await?;
        let entry = match file {
            Some(f) => manifest.bundles.iter().find(|b| b.file == f),
            None => manifest.bundles.last(),
        }
        .cloned()
        .ok_or_else(|| GmError::new(ErrorCode::NotFound, "no such bundle in this backup").target(self.at("")))?;
        let to = dir.join("download.bundle");
        self.fetch(&entry.file, &to).await?;
        if crate::backup::sha256_file(&to)? != (entry.size, entry.sha256.clone()) {
            return err(ErrorCode::BackupFailed, "the downloaded bundle is damaged");
        }
        Ok((to, entry))
    }
}

fn valid_file(f: &str) -> bool {
    f.starts_with("gm-")
        && f.ends_with(".bundle")
        && f.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
        && !f.contains("..")
}

/// Uses a temporary repository that borrows the objects, so the bundle has the wanted ref names.
async fn make_bundle(git: &Git, objects: &Path, refs: &Refs, work: &Path, to: &Path) -> Result<()> {
    if refs.is_empty() {
        return err(ErrorCode::BackupFailed, "there are no refs to back up");
    }
    let dir = work.join("repo.git");
    let format = git.ok(["rev-parse", "--show-object-format"]).await?;
    let path = dir.to_string_lossy().into_owned();
    git.ok([
        "init",
        "--quiet",
        "--bare",
        "--template=",
        &format!("--object-format={format}"),
        "--",
        &path,
    ])
    .await?;
    std::fs::create_dir_all(dir.join("objects/info"))?;
    std::fs::write(dir.join("objects/info/alternates"), format!("{}\n", objects.display()))?;
    let input: String = refs.iter().map(|(n, o)| format!("create {n} {o}\n")).collect();
    let git = |args: &[&str]| {
        git.cmd(args.iter().copied())
            .env("GIT_DIR", &dir)
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
    };
    let out = git(&["update-ref", "--stdin"]).stdin(input).output().await?;
    if !out.ok() {
        return Err(crate::git::git_error("git update-ref", &out.stderr));
    }
    let out = git(&["bundle", "create", "--quiet", &to.to_string_lossy(), "--all"])
        .timeout(std::time::Duration::from_secs(3600))
        .output()
        .await?;
    if !out.ok() {
        return Err(GmError::new(ErrorCode::BackupFailed, "the bundle could not be created").cause(&out.stderr));
    }
    Ok(())
}
