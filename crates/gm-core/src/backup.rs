//! Encrypted local backups: a Git bundle inside an age file. The plaintext never touches the disk
//! while a backup is made.

use crate::config::{self, GlobalConfig};
use crate::ctx::Ctx;
use crate::error::{ErrorCode, GmError, Result, err};
use crate::fsutil::{self, create_private, read_json, write_json};
use crate::git::{Refs, Repo, git_error};
use crate::journal::now;
use crate::paths::random_hex;
use crate::secretstore::{BACKUP_KEY, Secret};
use age::secrecy::ExposeSecret;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::str::FromStr;
use tokio::io::AsyncReadExt;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Meta {
    pub id: String,
    pub created_at: String,
    pub reason: String,
    /// Holds history that was removed from remotes on purpose. Never upload it.
    pub sensitive: bool,
    pub file: PathBuf,
    pub size: u64,
    pub sha256: String,
    pub plaintext_sha256: String,
    pub recipients: Vec<String>,
    pub refs: Refs,
    /// Extra commits that were on a remote, by their original ref name.
    pub extra: Refs,
    /// `decrypted` when the file was read back with the private key, otherwise `written`.
    pub verified: String,
}

// Classic recipients are still accepted, because users may have existing age keys.
#[allow(deprecated)]
pub fn parse_recipient(s: &str) -> Result<Box<dyn age::Recipient + Send>> {
    if let Ok(r) = age::x25519::Recipient::from_str(s) {
        return Ok(Box::new(r));
    }
    if let Ok(r) = age::pq::Recipient::from_str(s) {
        return Ok(Box::new(r));
    }
    Err(GmError::new(ErrorCode::InvalidConfig, "invalid age recipient")
        .hint("a recipient is a public value that starts with `age1`; never put an AGE-SECRET-KEY here"))
}

/// Creates the backup key in the system credential store and returns its public recipient.
pub fn key_init(ctx: &Ctx) -> Result<String> {
    if ctx.secrets.get(BACKUP_KEY)?.is_some() {
        return Err(
            GmError::new(ErrorCode::Rejected, "a backup key already exists; it was not replaced").hint(
                "replacing it would make existing backups unreadable; `gm backup key show` prints the public recipient",
            ),
        );
    }
    let identity = age::pq::Identity::generate();
    let recipient = identity.to_public().to_string();
    let secret = Secret::new(identity.to_string().expose_secret());
    ctx.secrets.set(BACKUP_KEY, &secret)?;
    if ctx.secrets.get(BACKUP_KEY)?.map(|s| s.expose().to_owned()).as_deref() != Some(secret.expose()) {
        return err(
            ErrorCode::KeyringUnavailable,
            "the credential store did not keep the backup key",
        );
    }
    config::update::<GlobalConfig, _>(&ctx.paths.global_config(), |c| {
        if !c.backup.recipients.contains(&recipient) {
            c.backup.recipients.push(recipient.clone());
        }
        Ok(())
    })?;
    Ok(recipient)
}

/// The recipient that belongs to the key in the credential store.
pub fn key_public(ctx: &Ctx) -> Result<Option<String>> {
    Ok(ctx.secrets.get(BACKUP_KEY)?.and_then(|s| {
        let pq = age::pq::Identity::from_str(s.expose())
            .map(|i| i.to_public().to_string())
            .ok();
        pq.or_else(|| {
            age::x25519::Identity::from_str(s.expose())
                .map(|i| i.to_public().to_string())
                .ok()
        })
    }))
}

pub fn key_export(ctx: &Ctx, to: &Path) -> Result<()> {
    let secret = ctx.secrets.get(BACKUP_KEY)?.ok_or_else(|| {
        GmError::new(ErrorCode::NotFound, "there is no backup key in the credential store")
            .hint("run `gm backup key init`")
    })?;
    let mut f = create_private(to)?;
    writeln!(f, "{}", secret.expose())?;
    f.sync_all()?;
    Ok(())
}

fn identities(ctx: &Ctx, file: Option<&Path>) -> Result<Vec<Box<dyn age::Identity>>> {
    let texts: Vec<String> = match file {
        Some(p) => {
            let text = std::fs::read_to_string(p)
                .map_err(|e| GmError::new(ErrorCode::NotFound, "cannot read the identity file").cause(e))?;
            text.lines()
                .map(str::trim)
                .filter(|l| l.starts_with("AGE-SECRET-KEY-"))
                .map(str::to_owned)
                .collect()
        }
        None => ctx
            .secrets
            .get(BACKUP_KEY)?
            .map(|s| s.expose().to_owned())
            .into_iter()
            .collect(),
    };
    let mut out: Vec<Box<dyn age::Identity>> = vec![];
    for t in &texts {
        if let Ok(i) = age::x25519::Identity::from_str(t) {
            out.push(Box::new(i));
        } else if let Ok(i) = age::pq::Identity::from_str(t) {
            out.push(Box::new(i));
        }
    }
    if out.is_empty() {
        return Err(
            GmError::new(ErrorCode::AuthRequired, "no key is available to decrypt the backup")
                .hint("pass the age identity file with --identity-file, or unlock the system credential store"),
        );
    }
    Ok(out)
}

fn dir(ctx: &Ctx, repo: &Repo) -> PathBuf {
    ctx.paths.repo_backups(&repo.id)
}

/// Backs up every local ref plus `extra` commits, which must exist locally.
pub async fn create(ctx: &Ctx, repo: &Repo, extra: &Refs, reason: &str, sensitive: bool) -> Result<Meta> {
    let recipients = &ctx.config.backup.recipients;
    if recipients.is_empty() {
        return Err(GmError::new(
            ErrorCode::BackupFailed,
            "no encryption recipient is configured, so no backup was made",
        )
        .hint("run `gm backup key init`, or set backup.recipients to an age public key you control"));
    }
    let parsed = recipients
        .iter()
        .map(|r| parse_recipient(r))
        .collect::<Result<Vec<_>>>()?;
    let id = format!(
        "bk-{}-{}",
        jiff::Timestamp::now().strftime("%Y%m%dT%H%M%SZ"),
        random_hex(4)?
    );
    let refs = repo.git.local_refs("refs/").await?;
    let mut temporary = vec![];
    for (i, oid) in extra.values().enumerate() {
        let name = format!("refs/gm/tmp/{id}/{i}");
        repo.git.update_ref(&name, oid).await?;
        temporary.push(name);
    }
    let folder = dir(ctx, repo);
    fsutil::private_dir(&folder)?;
    let file = folder.join(format!("{id}.bundle.age"));
    let result = write_bundle(repo, &parsed, &file).await;
    for name in &temporary {
        if let Err(error) = repo.git.delete_ref(name).await {
            tracing::warn!(%error, name, "temporary ref was not removed");
        }
    }
    let (size, sha256, plaintext_sha256) = result.inspect_err(|_| {
        let _ = std::fs::remove_file(&file);
    })?;
    let mut meta = Meta {
        id: id.clone(),
        created_at: now(),
        reason: reason.into(),
        sensitive,
        file,
        size,
        sha256,
        plaintext_sha256,
        recipients: recipients.clone(),
        refs,
        extra: extra.clone(),
        verified: "written".into(),
    };
    // Read back with the key when it is at hand. Without it, compare the stored bytes.
    let own_key = key_public(ctx).ok().flatten();
    if own_key.is_some_and(|k| recipients.contains(&k)) {
        decrypt(ctx, &meta, None, &mut std::io::sink())?;
        meta.verified = "decrypted".into();
    } else {
        check_stored(&meta)?;
    }
    write_json(&folder.join(format!("{id}.json")), &meta)?;
    Ok(meta)
}

async fn write_bundle(
    repo: &Repo,
    recipients: &[Box<dyn age::Recipient + Send>],
    file: &Path,
) -> Result<(u64, String, String)> {
    let failed = |e: &dyn std::fmt::Display| {
        GmError::new(ErrorCode::BackupFailed, "the encrypted backup could not be written").cause(e)
    };
    let mut output = HashingWriter {
        inner: create_private(file)?,
        hash: Sha256::new(),
        size: 0,
    };
    let encryptor = age::Encryptor::with_recipients(recipients.iter().map(|r| &**r as &dyn age::Recipient))
        .map_err(|e| failed(&e))?;
    let mut writer = encryptor.wrap_output(&mut output).map_err(|e| failed(&e))?;

    let mut child = repo
        .git
        .cmd(["bundle", "create", "--quiet", "-", "--all"])
        .command()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut stdout = child.stdout.take().expect("piped");
    let mut stderr = child.stderr.take().expect("piped");
    let errors = tokio::spawn(async move {
        let mut s = String::new();
        let _ = stderr.read_to_string(&mut s).await;
        s
    });
    let mut plain = Sha256::new();
    let mut buf = vec![0u8; 256 << 10];
    let mut total = 0;
    loop {
        let n = stdout.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        total += n;
        plain.update(&buf[..n]);
        writer.write_all(&buf[..n]).map_err(|e| failed(&e))?;
    }
    let status = child.wait().await?;
    let stderr = errors.await.unwrap_or_default();
    if !status.success() || total == 0 {
        let e = git_error("git bundle create", &stderr);
        return Err(failed(&e));
    }
    writer.finish().map_err(|e| failed(&e))?;
    output.inner.sync_all().map_err(|e| failed(&e))?;
    Ok((
        output.size,
        hex::encode(output.hash.finalize()),
        hex::encode(plain.finalize()),
    ))
}

struct HashingWriter<W> {
    inner: W,
    hash: Sha256,
    size: u64,
}
impl<W: Write> Write for HashingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.hash.update(&buf[..n]);
        self.size += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

pub fn sha256_file(path: &Path) -> Result<(u64, String)> {
    let mut f = std::fs::File::open(path)
        .map_err(|e| GmError::new(ErrorCode::NotFound, format!("cannot read {}", path.display())).cause(e))?;
    let mut h = HashingWriter {
        inner: std::io::sink(),
        hash: Sha256::new(),
        size: 0,
    };
    std::io::copy(&mut f, &mut h)?;
    Ok((h.size, hex::encode(h.hash.finalize())))
}

pub fn check_stored(meta: &Meta) -> Result<()> {
    let (size, hash) = sha256_file(&meta.file)?;
    if size != meta.size || hash != meta.sha256 {
        return Err(
            GmError::new(ErrorCode::BackupFailed, format!("backup {} is damaged", meta.id))
                .cause("its size or checksum differs from the record"),
        );
    }
    Ok(())
}

/// Decrypts into `out` and checks the content. `out` is only trustworthy after `Ok`.
pub fn decrypt(ctx: &Ctx, meta: &Meta, identity_file: Option<&Path>, out: &mut dyn Write) -> Result<()> {
    check_stored(meta)?;
    let bad = |e: &dyn std::fmt::Display| {
        GmError::new(
            ErrorCode::BackupFailed,
            format!("backup {} cannot be decrypted", meta.id),
        )
        .cause(e)
    };
    let ids = identities(ctx, identity_file)?;
    let input = std::io::BufReader::new(std::fs::File::open(&meta.file)?);
    let decryptor = age::Decryptor::new_buffered(input).map_err(|e| bad(&e))?;
    let mut reader = decryptor.decrypt(ids.iter().map(|i| &**i)).map_err(|e| bad(&e))?;
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 256 << 10];
    loop {
        let n = reader.read(&mut buf).map_err(|e| bad(&e))?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        out.write_all(&buf[..n])?;
    }
    if hex::encode(hash.finalize()) != meta.plaintext_sha256 {
        return Err(bad(&"the content checksum differs"));
    }
    Ok(())
}

pub fn list(ctx: &Ctx, repo: &Repo) -> Result<Vec<Meta>> {
    let mut all: Vec<Meta> = vec![];
    if let Ok(entries) = std::fs::read_dir(dir(ctx, repo)) {
        for p in entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "json"))
        {
            if let Some(m) = read_json(&p)? {
                all.push(m);
            }
        }
    }
    all.sort_by(|a, b| b.id.cmp(&a.id));
    Ok(all)
}

pub fn get(ctx: &Ctx, repo: &Repo, id: &str) -> Result<Meta> {
    crate::paths::validate_name("backup", id)?;
    read_json(&dir(ctx, repo).join(format!("{id}.json")))?.ok_or_else(|| {
        GmError::new(ErrorCode::NotFound, format!("no such local backup: {id}"))
            .hint("`gm backup local list` shows them")
    })
}

/// Decrypts a backup into a private temporary bundle that is deleted with the returned guard.
pub async fn open_bundle(
    ctx: &Ctx,
    repo: &Repo,
    meta: &Meta,
    identity_file: Option<&Path>,
) -> Result<tempfile::NamedTempFile> {
    let folder = dir(ctx, repo);
    fsutil::private_dir(&folder)?;
    let mut tmp = tempfile::Builder::new()
        .prefix(".restore-")
        .suffix(".bundle")
        .tempfile_in(&folder)?;
    decrypt(ctx, meta, identity_file, tmp.as_file_mut())?;
    tmp.as_file_mut().flush()?;
    let path = tmp.path().to_string_lossy().into_owned();
    repo.git
        .ok(["bundle", "verify", "--quiet", &path])
        .await
        .map_err(|e| GmError::new(ErrorCode::BackupFailed, "the backup does not contain a valid bundle").cause(e))?;
    Ok(tmp)
}
