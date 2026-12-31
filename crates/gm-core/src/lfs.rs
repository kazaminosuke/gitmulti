//! Git LFS: Git stores a small pointer, and another server has the contents.
//!
//! gm reads the contents before a push and uploads exactly the files that it inspected. The
//! transfer itself is the work of the official `git-lfs` program.

use crate::error::{ErrorCode, GmError, Result};
use crate::exec::which;
use crate::git::{Git, Repo, git_error};
use crate::remote_url::RemoteUrl;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};

/// Larger objects cannot be pointers.
pub const POINTER_MAX: u64 = 1024;
const INSTALL: &str = "install git-lfs (`pacman -S git-lfs`, or https://git-lfs.com)";

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct LfsFile {
    /// SHA-256 of the contents.
    pub oid: String,
    pub size: u64,
    pub path: String,
}

/// Reads a pointer as `git-lfs` writes it. Anything else is an ordinary file.
pub fn parse_pointer(content: &[u8]) -> Option<(String, u64)> {
    if content.len() as u64 > POINTER_MAX {
        return None;
    }
    let text = std::str::from_utf8(content).ok()?;
    let version = text.lines().next()?.strip_prefix("version ")?;
    if !["https://git-lfs.github.com/spec/", "https://hawser.github.com/spec/"]
        .iter()
        .any(|v| version.starts_with(v))
    {
        return None;
    }
    let field = |name: &str| text.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix(' '));
    let oid = field("oid")?.strip_prefix("sha256:")?.trim();
    let valid = oid.len() == 64 && oid.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    let size = field("size")?.trim().parse().ok()?;
    valid.then(|| (oid.to_owned(), size))
}

/// Where this clone keeps the contents.
pub async fn store(repo: &Repo) -> Result<PathBuf> {
    let base = match repo.git.config_get("lfs.storage").await? {
        Some(s) if !s.is_empty() => repo.common_dir.join(s),
        _ => repo.common_dir.join("lfs"),
    };
    Ok(base.join("objects"))
}

/// `oid` was checked by [`parse_pointer`], so it cannot leave the directory.
pub fn object_path(store: &Path, oid: &str) -> PathBuf {
    store.join(&oid[..2]).join(&oid[2..4]).join(oid)
}

/// The contents, if they are here, not larger than `max` and really the ones that the pointer names.
pub fn read(store: &Path, oid: &str, max: u64) -> Result<Option<Contents>> {
    let path = object_path(store, oid);
    let file = match std::fs::File::open(&path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    if file.metadata()?.len() > max {
        return Ok(Some(Contents::TooLarge));
    }
    let mut data = vec![];
    file.take(max + 1).read_to_end(&mut data)?;
    if hex::encode(Sha256::digest(&data)) != oid {
        return Ok(Some(Contents::Damaged));
    }
    Ok(Some(Contents::Data(data)))
}

pub enum Contents {
    Data(Vec<u8>),
    TooLarge,
    Damaged,
}

/// Pointers in the files that `include` has and `exclude` does not have.
pub async fn pointers(git: &Git, include: &[String], exclude: &[String]) -> Result<Vec<LfsFile>> {
    pointers_in(git, &git.new_objects(include, exclude).await?).await
}

/// Pointers among these objects, given as `(object, path)`.
pub async fn pointers_in(git: &Git, objects: &[(String, String)]) -> Result<Vec<LfsFile>> {
    let oids: Vec<String> = objects.iter().map(|(o, _)| o.clone()).collect();
    if oids.is_empty() {
        return Ok(vec![]);
    }
    let small: Vec<_> = git
        .object_info(&oids)
        .await?
        .into_iter()
        .filter(|(_, kind, size)| kind == "blob" && *size <= POINTER_MAX)
        .collect();
    let paths: std::collections::HashMap<&String, &String> = objects.iter().map(|(o, p)| (o, p)).collect();
    let mut reader = crate::scan::ObjectReader::open(git, &small)?;
    let mut found = std::collections::BTreeMap::new();
    while let Some((index, content)) = reader.next().await? {
        if let Some((oid, size)) = parse_pointer(&content) {
            let path = paths.get(&small[index].0).map_or(String::new(), |p| (*p).clone());
            found.entry(oid.clone()).or_insert(LfsFile { oid, size, path });
        }
    }
    Ok(found.into_values().collect())
}

fn require() -> Result<()> {
    if which("git-lfs").is_some() {
        return Ok(());
    }
    Err(GmError::new(
        ErrorCode::DependencyMissing,
        "the data contains Git LFS files, but git-lfs is not installed",
    )
    .target("git-lfs")
    .hint(INSTALL))
}

/// Where the contents come from or go to.
#[derive(Debug, Clone, Copy)]
pub enum Server<'a> {
    /// A configured remote, with the LFS settings of the repository.
    Remote(&'a str),
    /// Any other address. The settings of the repository are left out, because `.lfsconfig`
    /// names the primary's server.
    Url(&'a RemoteUrl),
    /// An address that only a Git helper understands, with the settings that it needs.
    Helper(&'a RemoteUrl, &'a [(String, String)]),
}

/// The settings with which git-lfs reaches a Keybase repository: its Git helper moves the files.
pub(crate) fn keybase(url: &RemoteUrl) -> Vec<(String, String)> {
    if url.scheme != "keybase" {
        return vec![];
    }
    let agent = "lfs.customtransfer.keybase-lfs";
    vec![
        ("lfs.standalonetransferagent".into(), "keybase-lfs".into()),
        (format!("{agent}.path"), "git-remote-keybase".into()),
        (format!("{agent}.args"), format!("lfs origin {}", url.as_str())),
    ]
}

impl Server<'_> {
    /// Options for Git and the name that git-lfs gets.
    pub(crate) fn args(self) -> Result<(Vec<String>, String)> {
        match self {
            Self::Remote(r) => Ok((vec!["-c".into(), format!("remote.lfsdefault={r}")], r.to_owned())),
            Self::Helper(url, settings) => {
                let options = settings
                    .iter()
                    .flat_map(|(k, v)| ["-c".to_owned(), format!("{k}={v}")])
                    .chain(["-c".into(), format!("remote.lfsdefault={}", url.as_str())])
                    .collect();
                Ok((options, url.as_str().to_owned()))
            }
            Self::Url(url) => {
                let e = endpoint(url)
                    .ok_or_else(|| GmError::new(ErrorCode::NotFound, "no such directory").target(url.display()))?;
                let target = if url.is_local() {
                    e.clone()
                } else {
                    url.as_str().to_owned()
                };
                // git-lfs finds a `file://` address only through the remote.
                let options = [("lfs.url", &e), ("lfs.pushurl", &e), ("remote.lfsdefault", &target)]
                    .iter()
                    .flat_map(|(k, v)| ["-c".to_owned(), format!("{k}={v}")])
                    .collect();
                Ok((options, target))
            }
        }
    }
}

/// Downloads the contents of `files` that are not in this clone. Gets as many as it can and then
/// returns the first problem.
pub async fn fetch(git: &Git, store: &Path, server: Server<'_>, files: &[LfsFile]) -> Result<()> {
    let missing: Vec<&LfsFile> = files.iter().filter(|f| !object_path(store, &f.oid).exists()).collect();
    if missing.is_empty() {
        return Ok(());
    }
    require()?;
    let (options, _) = server.args()?;
    let mut problem = None;
    for some in missing.chunks(8) {
        let mut tasks = tokio::task::JoinSet::new();
        for f in some {
            // `git lfs fetch` works on commits. This asks for exactly one file and stores it.
            let pointer = format!(
                "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize {}\n",
                f.oid, f.size
            );
            let args = options.iter().cloned().chain(["lfs", "smudge"].map(String::from));
            tasks.spawn(git.cmd(args).stdin(pointer).stdout_to_null().output());
        }
        while let Some(done) = tasks.join_next().await {
            let out = done.map_err(|e| GmError::new(ErrorCode::Internal, "a download stopped").cause(e))?;
            match out {
                Ok(o) if o.ok() => {}
                Ok(o) => problem = problem.or(Some(git_error("git lfs smudge", &o.stderr))),
                Err(e) => problem = problem.or(Some(e)),
            }
        }
    }
    problem.map_or(Ok(()), Err)
}

/// The LFS server that belongs to a Git address, unless the repository names another one.
fn endpoint(url: &RemoteUrl) -> Option<String> {
    let raw = url.as_str();
    Some(match url.scheme.as_str() {
        "https" => format!("{}.git/info/lfs", raw.trim_end_matches('/').trim_end_matches(".git")),
        "file" if raw.starts_with("file:") => raw.to_owned(),
        "file" => format!("file://{}", std::fs::canonicalize(raw).ok()?.display()),
        _ => raw.to_owned(),
    })
}

/// Uploads the contents of `files`, before the commits that need them.
pub async fn push(git: &Git, server: Server<'_>, files: &[LfsFile]) -> Result<()> {
    if files.is_empty() {
        return Ok(());
    }
    require()?;
    let (mut args, target) = server.args()?;
    args.extend(["lfs", "push", "--object-id", &target, "--stdin"].map(String::from));
    let list: Vec<&str> = files.iter().map(|f| f.oid.as_str()).collect();
    let out = git.cmd(args).stdin(list.join("\n") + "\n").output().await?;
    if out.ok() {
        return Ok(());
    }
    let mut e = git_error("git lfs push", &format!("{}\n{}", out.text(), out.stderr));
    e.message = format!("the Git LFS files could not be uploaded: {}", e.message);
    Err(e.hint("the commits were not sent, because their files would be missing. If this service has no LFS storage, run `gm backup edit <name> --lfs false` to copy only the pointers"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_real_pointers_are_recognised() {
        let oid = "4".repeat(64);
        let good = format!("version https://git-lfs.github.com/spec/v1\noid sha256:{oid}\nsize 12\n");
        assert_eq!(parse_pointer(good.as_bytes()), Some((oid.clone(), 12)));
        for bad in [
            good.replace("sha256:4", "sha256:/"),
            good.replace("size 12", "size x"),
            good.replace("https", "http"),
            format!("text\n{good}"),
            good.clone() + &"x".repeat(2000),
        ] {
            assert_eq!(parse_pointer(bad.as_bytes()), None, "{bad}");
        }
    }

    #[test]
    fn each_address_has_its_own_server() {
        let e = |s: &str| endpoint(&RemoteUrl::parse(s, &[]).unwrap()).unwrap();
        assert_eq!(e("https://example.org/a/b.git"), "https://example.org/a/b.git/info/lfs");
        assert_eq!(e("https://example.org/a/b"), "https://example.org/a/b.git/info/lfs");
        assert_eq!(e("git@example.org:a/b.git"), "git@example.org:a/b.git");
        assert_eq!(e("file:///tmp/x.git"), "file:///tmp/x.git");
    }
}
