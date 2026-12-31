//! A repository on IPFS behind an IPNS key: `ipfs://<key>`.
//!
//! The layout is the one of Git-IPFS-Remote-Bridge and of Git's plain HTTP transport, so both can
//! read it. gm writes it itself with the `ipfs` program, because the bridge publishes only the
//! refs of the current push and thereby drops every other branch and tag.

use crate::ctx::Ctx;
use crate::error::{ErrorCode, GmError, Result, err};
use crate::exec::{Cmd, Output, require};
use crate::git::{Refs, check_ref_name, is_oid};
use crate::lfs::{self, LfsFile};
use crate::remote_url::RemoteUrl;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

pub const SCHEME: &str = "ipfs";
pub const INSTALL: &str = "pacman -S kubo, or https://docs.ipfs.tech/install/";

#[derive(Debug, Clone)]
pub struct Key {
    pub id: String,
    pub name: String,
}

pub struct Ipfs {
    program: PathBuf,
    timeout: Duration,
    id: String,
    /// Files of Git LFS that wait for the next publication: checksum and address.
    pending: Mutex<BTreeMap<String, String>>,
}

fn cmd(ctx: &Ctx) -> Result<Cmd> {
    Ok(Cmd::new(require("ipfs", INSTALL)?).timeout(ctx.timeout()))
}

fn fail(what: &str, out: &Output) -> GmError {
    let s = out.stderr.to_ascii_lowercase();
    let (code, hint) = if s.contains("no ipfs repo found") {
        (ErrorCode::DependencyMissing, "run `ipfs init` once")
    } else if s.contains("already exists") {
        (ErrorCode::Rejected, "choose another name")
    } else if s.contains("could not resolve name") {
        (
            ErrorCode::NotFound,
            "start `ipfs daemon` on this computer and on one that has the key; names expire when nobody republishes them",
        )
    } else if s.contains("deadline") || s.contains("timeout") || s.contains("dial") {
        (ErrorCode::Network, "check that `ipfs daemon` runs and has peers")
    } else {
        (
            ErrorCode::ExternalToolFailed,
            "`gm provider setup ipfs` checks the installation",
        )
    };
    GmError::new(code, format!("ipfs could not {what}"))
        .cause(&out.stderr)
        .hint(hint)
}

/// Every key of the node, without `self`, which names the node and not a repository.
pub async fn keys(ctx: &Ctx) -> Result<Vec<Key>> {
    let out = cmd(ctx)?.args(["key", "list", "-l"]).output().await?;
    if !out.ok() {
        return Err(fail("list its keys", &out));
    }
    Ok(out
        .text()
        .lines()
        .filter_map(|l| l.split_once(' '))
        .map(|(id, name)| Key {
            id: id.into(),
            name: name.trim().into(),
        })
        .filter(|k| k.name != "self")
        .collect())
}

/// Creates a key and publishes an empty repository under it. Later a name that does not resolve
/// is therefore always an error, and never a reason to replace what may be there.
pub async fn create(ctx: &Ctx, name: &str) -> Result<Key> {
    crate::paths::validate_name("key", name)?;
    let out = cmd(ctx)?.args(["key", "gen", name]).output().await?;
    if !out.ok() {
        return Err(fail("create the key", &out));
    }
    let key = Key {
        id: out.text().trim().into(),
        name: name.into(),
    };
    let work = crate::fsutil::WorkDir::new(&ctx.paths.cache)?;
    let tree = work.path().join("tree");
    for d in ["objects/info", "refs/heads", "refs/tags", "info"] {
        std::fs::create_dir_all(tree.join(d))?;
    }
    for (f, text) in [
        ("HEAD", "ref: refs/heads/main\n"),
        ("info/refs", ""),
        ("objects/info/packs", "\n"),
    ] {
        std::fs::write(tree.join(f), text)?;
    }
    let storage = Ipfs::with_id(ctx, &key.id)?;
    let cid = storage.add(&tree).await?;
    storage.publish(&key.name, &cid).await?;
    Ok(key)
}

pub async fn export_key(ctx: &Ctx, name: &str, to: &Path) -> Result<()> {
    crate::paths::validate_name("key", name)?;
    let out = cmd(ctx)?
        .args(["key", "export", "-o"])
        .arg(to)
        .arg(name)
        .output()
        .await?;
    if out.ok() {
        Ok(())
    } else {
        Err(fail("export the key", &out))
    }
}

pub async fn import_key(ctx: &Ctx, name: &str, from: &Path) -> Result<Key> {
    crate::paths::validate_name("key", name)?;
    let out = cmd(ctx)?.args(["key", "import", name]).arg(from).output().await?;
    if !out.ok() {
        return Err(fail("import the key", &out));
    }
    Ok(Key {
        id: out.text().trim().into(),
        name: name.into(),
    })
}

/// Whether a daemon runs and how many peers it has. Without one only this computer has the data.
pub async fn peers(ctx: &Ctx) -> Result<Option<usize>> {
    let out = cmd(ctx)?.args(["swarm", "peers"]).output().await?;
    Ok(out.ok().then(|| out.text().lines().count()))
}

impl Ipfs {
    pub fn new(ctx: &Ctx, url: &RemoteUrl) -> Result<Self> {
        let raw = url.as_str();
        let id = raw
            .strip_prefix("ipfs://")
            .or_else(|| raw.strip_prefix("ipfs::"))
            .unwrap_or(raw)
            .trim_end_matches('/');
        // A name with a dot would be looked up in the DNS, where others decide what it means.
        if id.len() < 40 || !id.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(GmError::new(ErrorCode::InvalidUrl, "not an IPNS key or IPFS address")
                .target(raw)
                .hint("use ipfs://<key>; `gm repo create <name> --provider ipfs` prints it"));
        }
        Self::with_id(ctx, id)
    }

    fn with_id(ctx: &Ctx, id: &str) -> Result<Self> {
        Ok(Self {
            program: require("ipfs", INSTALL)?,
            timeout: ctx.timeout(),
            id: id.into(),
            pending: Mutex::default(),
        })
    }

    fn cmd(&self) -> Cmd {
        Cmd::new(&self.program).timeout(self.timeout)
    }

    async fn ok(&self, what: &str, c: Cmd) -> Result<String> {
        let out = c.output().await?;
        if out.ok() {
            Ok(out.text().trim().to_owned())
        } else {
            Err(fail(what, &out))
        }
    }

    async fn key_name(&self) -> Result<Option<String>> {
        let out = self.cmd().args(["key", "list", "-l"]).output().await?;
        if !out.ok() {
            return Err(fail("list its keys", &out));
        }
        Ok(out
            .text()
            .lines()
            .filter_map(|l| l.split_once(' '))
            .find(|(id, _)| *id == self.id)
            .map(|(_, n)| n.trim().to_owned()))
    }

    /// The address of the present content.
    pub async fn resolve(&self) -> Result<String> {
        // Version 1 content addresses. They name one state for ever.
        if self.id.starts_with("baf") {
            return Ok(self.id.clone());
        }
        let name = format!("/ipns/{}", self.id);
        let out = self.cmd().args(["name", "resolve", &name]).output().await?;
        if !out.ok() {
            return Err(fail("find the repository", &out).target(format!("ipfs://{}", self.id)));
        }
        let cid = out.text().trim().trim_start_matches("/ipfs/").to_owned();
        if cid.is_empty() || !cid.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return err(ErrorCode::ExternalToolFailed, "ipfs printed an unknown address");
        }
        Ok(cid)
    }

    /// Copies one path of the tree to `to`. `false` when the tree does not have it.
    async fn get(&self, cid: &str, path: &str, to: &Path) -> Result<bool> {
        let out = self
            .cmd()
            .args(["get", "-o"])
            .arg(to)
            .arg(format!("/ipfs/{cid}/{path}"))
            .output()
            .await?;
        if out.ok() {
            Ok(true)
        } else if out.stderr.contains("no link named") {
            Ok(false)
        } else {
            Err(fail("read the repository", &out))
        }
    }

    pub async fn refs(&self, ctx: &Ctx, cid: &str) -> Result<Refs> {
        let work = crate::fsutil::WorkDir::new(&ctx.paths.cache)?;
        let mut refs = Refs::new();
        let packed = work.path().join("packed");
        // Only a repository that somebody added by hand has this file.
        if self.get(cid, "packed-refs", &packed).await? && is_file(&packed) {
            for l in std::fs::read_to_string(&packed)?.lines() {
                if let Some((oid, name)) = l.split_once(' ')
                    && is_oid(oid)
                {
                    check_ref_name(name)?;
                    refs.insert(name.into(), oid.into());
                }
            }
        }
        let dir = work.path().join("refs");
        if self.get(cid, "refs", &dir).await? {
            let mut open = vec![(dir, "refs".to_owned())];
            while let Some((dir, prefix)) = open.pop() {
                for e in std::fs::read_dir(dir)? {
                    let e = e?;
                    let name = format!("{prefix}/{}", e.file_name().to_string_lossy());
                    let kind = e.file_type()?;
                    if kind.is_dir() {
                        open.push((e.path(), name));
                    } else if kind.is_file() {
                        let text = std::fs::read_to_string(e.path()).unwrap_or_default();
                        if !is_oid(text.trim()) {
                            return Err(
                                GmError::new(ErrorCode::ExternalToolFailed, "a stored ref is damaged").target(name)
                            );
                        }
                        check_ref_name(&name)?;
                        refs.insert(name, text.trim().into());
                    }
                }
            }
        }
        Ok(refs)
    }

    /// Puts the stored object files into a new directory below `work`.
    pub async fn objects(&self, cid: &str, work: &Path) -> Result<Option<PathBuf>> {
        let to = work.join("ipfs-objects");
        Ok(self.get(cid, "objects", &to).await?.then_some(to))
    }

    async fn add(&self, path: &Path) -> Result<String> {
        let c = self
            .cmd()
            .timeout(Duration::from_secs(3600))
            .args(["add", "-r", "-Q", "--cid-version=1"])
            .arg(path);
        self.ok("add the repository", c).await
    }

    async fn publish(&self, key: &str, cid: &str) -> Result<()> {
        // Without a daemon the name is only known here until one runs.
        let c = self.cmd().args(["name", "publish", "--allow-offline", "--quieter"]);
        self.ok(
            "publish the repository",
            c.arg(format!("--key={key}")).arg(format!("/ipfs/{cid}")),
        )
        .await?;
        if self.resolve().await? != cid {
            return err(
                ErrorCode::BackupFailed,
                "the IPNS name does not show what was published",
            );
        }
        Ok(())
    }

    /// Publishes the directory `tree` in place of `old`. The files of Git LFS come from `keep`, or
    /// from the whole old state when that is `None`.
    pub async fn replace(&self, tree: &Path, old: &str, keep: Option<&[LfsFile]>) -> Result<Vec<String>> {
        let Some(key) = self.key_name().await? else {
            return Err(
                GmError::new(ErrorCode::AuthRequired, "this node does not have the key of the repository")
                    .target(format!("ipfs://{}", self.id))
                    .hint("import it with `gm account import ipfs --from <file> --name <name>`; without the key a repository can only be read"),
            );
        };
        let mut cid = self.add(tree).await?;
        let pending = self.pending.lock().map(|p| p.clone()).unwrap_or_default();
        let mut files: BTreeMap<String, String> = pending;
        if let Some(keep) = keep {
            files.retain(|oid, _| keep.iter().any(|f| f.oid == *oid));
            for f in keep.iter().filter(|f| !files.contains_key(&f.oid)).collect::<Vec<_>>() {
                if let Some(at) = self.stat(&format!("/ipfs/{old}/{}", object(&f.oid))).await? {
                    files.insert(f.oid.clone(), at);
                }
            }
        }
        let all = match keep {
            None => self.stat(&format!("/ipfs/{old}/lfs")).await?,
            Some(_) => None,
        };
        if all.is_some() || !files.is_empty() {
            let desk = format!("/gmulti-{}", crate::paths::random_hex(8)?);
            let combined = self.combine(&desk, &cid, all.as_deref(), &files).await;
            let _ = self.cmd().args(["files", "rm", "-r", "--", &desk]).output().await;
            let new = combined?;
            self.ok("keep the repository", self.cmd().args(["pin", "add", &new]))
                .await?;
            let _ = self.cmd().args(["pin", "rm", &cid]).output().await;
            cid = new;
        }
        self.publish(&key, &cid).await?;
        if let Ok(mut p) = self.pending.lock() {
            p.clear();
        }
        // Only the pin goes. The blocks stay until the node collects its garbage.
        if cid != old {
            let _ = self.cmd().args(["pin", "rm", old]).output().await;
        }
        Ok(match self.cmd().args(["swarm", "peers"]).output().await? {
            o if o.ok() => vec![],
            _ => vec!["no `ipfs daemon` runs here, so the new state is only on this computer until one does".into()],
        })
    }

    /// Joins the tree and the files of Git LFS on a private desk of the node.
    async fn combine(
        &self,
        desk: &str,
        tree: &str,
        lfs: Option<&str>,
        files: &BTreeMap<String, String>,
    ) -> Result<String> {
        let what = "combine the repository";
        let root = format!("{desk}/t");
        self.ok(what, self.cmd().args(["files", "mkdir", "-p", desk])).await?;
        let copy = |from: String, to: String| self.cmd().args(["files", "cp", "-p", &from, &to]);
        self.ok(what, copy(format!("/ipfs/{tree}"), root.clone())).await?;
        if let Some(cid) = lfs {
            self.ok(what, copy(format!("/ipfs/{cid}"), format!("{root}/lfs")))
                .await?;
        }
        for (oid, cid) in files {
            let to = format!("{root}/{}", object(oid));
            if self.stat(&to).await?.is_none() {
                self.ok(what, copy(format!("/ipfs/{cid}"), to)).await?;
            }
        }
        self.ok(what, self.cmd().args(["files", "stat", "--hash", &root])).await
    }

    async fn stat(&self, path: &str) -> Result<Option<String>> {
        let out = self.cmd().args(["files", "stat", "--hash", path]).output().await?;
        if out.ok() {
            return Ok(Some(out.text().trim().to_owned()));
        }
        let s = &out.stderr;
        if s.contains("no link named") || s.contains("does not exist") {
            Ok(None)
        } else {
            Err(fail("look into the repository", &out))
        }
    }

    /// Adds files to the node. They become part of the repository with the next publication.
    pub async fn upload_lfs(&self, store: &Path, files: &[LfsFile]) -> Result<()> {
        if files.is_empty() {
            return Ok(());
        }
        let now = self.resolve().await?;
        for f in files {
            if self.stat(&format!("/ipfs/{now}/{}", object(&f.oid))).await?.is_some() {
                continue;
            }
            let cid = self.add(&lfs::object_path(store, &f.oid)).await?;
            if let Ok(mut p) = self.pending.lock() {
                p.insert(f.oid.clone(), cid);
            }
        }
        Ok(())
    }

    pub fn has_pending(&self) -> bool {
        self.pending.lock().is_ok_and(|p| !p.is_empty())
    }

    pub async fn download_lfs(&self, store: &Path, files: &[LfsFile]) -> Result<Vec<LfsFile>> {
        let mut missing = vec![];
        if files.is_empty() {
            return Ok(missing);
        }
        let now = self.resolve().await?;
        for f in files {
            let to = lfs::object_path(store, &f.oid);
            if to.exists() {
                continue;
            }
            if let Some(dir) = to.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let part = to.with_extension("part");
            if !self.get(&now, &object(&f.oid), &part).await? {
                missing.push(f.clone());
                continue;
            }
            if !is_file(&part) || crate::backup::sha256_file(&part)?.1 != f.oid {
                let _ = std::fs::remove_file(&part);
                return Err(GmError::new(ErrorCode::BackupFailed, "a stored Git LFS file is damaged").target(&f.oid));
            }
            std::fs::rename(&part, &to)?;
        }
        Ok(missing)
    }
}

/// Where a file of Git LFS lies in the tree, as in every Git directory.
fn object(oid: &str) -> String {
    lfs::object_path(Path::new("lfs/objects"), oid)
        .to_string_lossy()
        .into_owned()
}

/// IPFS trees can hold links, which must not lead gm to other files of this computer.
fn is_file(p: &Path) -> bool {
    p.symlink_metadata().is_ok_and(|m| m.is_file())
}
