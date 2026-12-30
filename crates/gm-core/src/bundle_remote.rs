//! Backups on rclone storage as versioned Git bundles.
//!
//! URL form: `rclone-bundle://<rclone remote>/<path>`. A bundle keeps every ref and the exact
//! commit IDs, and an old state is never overwritten.

use crate::ctx::Ctx;
use crate::error::{ErrorCode, GmError, Result, err};
use crate::exec::{Cmd, require};
use crate::fsutil;
use crate::git::{Refs, Repo};
use crate::journal::now;
use crate::paths::random_hex;
use crate::remote_url::RemoteUrl;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const SCHEME: &str = "rclone-bundle";
const MANIFEST: &str = "gm-manifest.json";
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
                .hint("use rclone-bundle://<rclone remote>/<path>")
        };
        if url.scheme != SCHEME {
            return Err(bad("not an rclone-bundle URL"));
        }
        let name = url.host.clone().unwrap_or_default();
        // A colon or comma would let the name carry an rclone connection string.
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'+'))
        {
            return Err(bad("invalid rclone remote name"));
        }
        if url.path.is_empty() || url.path.split('/').any(|p| p.is_empty() || p == "." || p == "..") {
            return Err(bad("invalid path"));
        }
        Ok(Self {
            program: require("rclone", "pacman -S rclone, or https://rclone.org/downloads/")?,
            name,
            path: url.path.clone(),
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

    pub async fn manifest(&self) -> Result<Manifest> {
        let out = self.cmd().arg("cat").arg(self.at(MANIFEST)).output().await?;
        match out.code {
            Some(0) if !out.stdout.is_empty() => {
                let m: Manifest = serde_json::from_slice(&out.stdout).map_err(|_| {
                    GmError::new(ErrorCode::ExternalToolFailed, "the backup manifest is damaged")
                        .target(self.at(MANIFEST))
                })?;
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
                Ok(m)
            }
            // 3 and 4: directory or file not found.
            Some(0 | 3 | 4) => Ok(Manifest {
                version: 1,
                bundles: vec![],
            }),
            _ => Err(self.fail("read the backup manifest", &out.stderr)),
        }
    }

    /// Uploads one bundle with exactly `refs`.
    pub async fn upload(&self, ctx: &Ctx, repo: &Repo, refs: &Refs, manifest: &Manifest) -> Result<Vec<String>> {
        let mut warnings = vec![];
        fsutil::private_dir(&ctx.paths.cache)?;
        let work = tempfile::Builder::new()
            .prefix("bundle-")
            .tempdir_in(&ctx.paths.cache)?;
        let file = format!(
            "gm-{}-{}.bundle",
            jiff::Timestamp::now().strftime("%Y%m%dT%H%M%SZ"),
            random_hex(4)?
        );
        let local = work.path().join(&file);
        make_bundle(repo, refs, work.path(), &local).await?;
        let (size, sha256) = crate::backup::sha256_file(&local)?;

        let out = self
            .cmd()
            .args(["copyto", "--immutable"])
            .arg(&local)
            .arg(self.at(&file))
            .output()
            .await?;
        if !out.ok() {
            return Err(self.fail("upload the bundle", &out.stderr));
        }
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

        let mut next = manifest.clone();
        next.version = 1;
        next.bundles.push(Entry {
            file,
            created_at: now(),
            size,
            sha256,
            refs: refs.clone(),
        });
        let keep = ctx.config.backup.keep_bundles.max(1);
        let old: Vec<Entry> = next.bundles.drain(..next.bundles.len().saturating_sub(keep)).collect();
        // The manifest changes before old files go, so it never names a missing file.
        let out = self
            .cmd()
            .arg("rcat")
            .arg(self.at(MANIFEST))
            .stdin(serde_json::to_vec_pretty(&next)?)
            .output()
            .await?;
        if !out.ok() {
            return Err(self.fail("write the backup manifest", &out.stderr));
        }
        for entry in old {
            let out = self.cmd().arg("deletefile").arg(self.at(&entry.file)).output().await?;
            if !out.ok() {
                warnings.push(format!("the old bundle {} was not deleted", entry.file));
            }
        }
        Ok(warnings)
    }

    async fn fetch(&self, file: &str, to: &Path) -> Result<()> {
        let out = self.cmd().arg("copyto").arg(self.at(file)).arg(to).output().await?;
        if out.ok() {
            Ok(())
        } else {
            Err(self.fail("download the bundle", &out.stderr))
        }
    }

    /// Downloads a bundle and checks it. The newest one by default.
    pub async fn download(&self, dir: &Path, file: Option<&str>) -> Result<(PathBuf, Entry)> {
        let manifest = self.manifest().await?;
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
async fn make_bundle(repo: &Repo, refs: &Refs, work: &Path, to: &Path) -> Result<()> {
    if refs.is_empty() {
        return err(ErrorCode::BackupFailed, "there are no refs to back up");
    }
    let dir = work.join("repo.git");
    let format = repo.git.ok(["rev-parse", "--show-object-format"]).await?;
    let path = dir.to_string_lossy().into_owned();
    repo.git
        .ok([
            "init",
            "--quiet",
            "--bare",
            "--template=",
            &format!("--object-format={format}"),
            "--",
            &path,
        ])
        .await?;
    std::fs::write(
        dir.join("objects/info/alternates"),
        format!("{}\n", repo.common_dir.join("objects").display()),
    )
    .or_else(|_| {
        std::fs::create_dir_all(dir.join("objects/info"))?;
        std::fs::write(
            dir.join("objects/info/alternates"),
            format!("{}\n", repo.common_dir.join("objects").display()),
        )
    })?;
    let input: String = refs.iter().map(|(n, o)| format!("create {n} {o}\n")).collect();
    let git = |args: &[&str]| {
        repo.git
            .cmd(args.iter().copied())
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
