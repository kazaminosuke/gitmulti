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
    if let Some(recipient) = key_public(ctx)?
        && !ctx.config.backup.recipients.contains(&recipient)
    {
        // An earlier run stored the key and stopped before it changed the configuration.
        add_recipient(ctx, &recipient)?;
        return Ok(recipient);
    }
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
    add_recipient(ctx, &recipient)?;
    Ok(recipient)
}

fn add_recipient(ctx: &Ctx, recipient: &str) -> Result<()> {
    config::update::<GlobalConfig, _>(&ctx.paths.global_config(), |c| {
        if !c.backup.recipients.iter().any(|r| r == recipient) {
            c.backup.recipients.push(recipient.into());
        }
        Ok(())
    })
}

/// Whether new backups can be read back here, with the key in the credential store.
pub fn can_decrypt(ctx: &Ctx) -> bool {
    key_public(ctx)
        .ok()
        .flatten()
        .is_some_and(|k| ctx.config.backup.recipients.contains(&k))
}

fn export_record(ctx: &Ctx) -> PathBuf {
    ctx.paths.state.join("backup-key-exports.json")
}

/// A warning when the only private key lies in this computer's credential store.
pub fn key_notice(ctx: &Ctx) -> Option<String> {
    let own = key_public(ctx).ok().flatten()?;
    let recipients = &ctx.config.backup.recipients;
    let exported: Vec<String> = read_json(&export_record(ctx)).ok().flatten().unwrap_or_default();
    if recipients.iter().any(|r| *r != own) || !recipients.contains(&own) || exported.contains(&own) {
        return None;
    }
    Some("the only backup key is in this computer's credential store. If the computer is lost, no backup can be read: run `gm backup key export --to <file> --confirm-secret-export` and keep the file somewhere else".into())
}

pub fn shallow_error() -> GmError {
    GmError::new(
        ErrorCode::BackupFailed,
        "this is a shallow clone, so a backup of it could not be restored",
    )
    .hint("run `git fetch --unshallow`, then retry")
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
    if let Some(own) = key_public(ctx)? {
        let mut exported: Vec<String> = read_json(&export_record(ctx)).ok().flatten().unwrap_or_default();
        if !exported.contains(&own) {
            exported.push(own);
            write_json(&export_record(ctx), &exported)?;
        }
    }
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
    let id = format!("bk-{}-{}", crate::journal::stamp(), random_hex(4)?);
    if repo.git.is_shallow().await? {
        return Err(shallow_error());
    }
    let mut refs = repo.git.local_refs("refs/").await?;
    refs.retain(|n, _| !is_temporary(n));
    let unnamed = unnamed_commits(repo).await?;
    let mut temporary = vec![];
    for (i, oid) in extra.values().chain(unnamed.values()).enumerate() {
        let name = format!("refs/gm/tmp/{id}/{i}");
        repo.git.update_ref(&name, oid).await?;
        temporary.push(name);
    }
    refs.extend(unnamed);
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

/// Refs that exist only while an operation runs.
pub fn is_temporary(name: &str) -> bool {
    name.starts_with("refs/gm/tmp/") || name.starts_with("refs/gm/purge/")
}

pub const STASH: &str = "refs/gm/stash/";
pub const DETACHED: &str = "refs/gm/detached-head";

/// Commits that no ref names: older stash entries and a detached HEAD.
async fn unnamed_commits(repo: &Repo) -> Result<Refs> {
    let mut out = Refs::new();
    let log = repo
        .git
        .output(["log", "--walk-reflogs", "--format=%H", "refs/stash", "--"])
        .await?;
    if log.ok() {
        for (i, oid) in log.text().lines().enumerate() {
            out.insert(format!("{STASH}{i:06}"), oid.into());
        }
    }
    if !repo.git.output(["symbolic-ref", "--quiet", "HEAD"]).await?.ok()
        && let Some(oid) = repo.git.rev_parse("HEAD").await?
    {
        out.insert(DETACHED.into(), oid);
    }
    Ok(out)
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
        GmError::new(ErrorCode::NotFound, format!("no such local backup: {id}")).hint("`gm backup local` shows them")
    })
}

/// Rebuilds the repository in a temporary directory, which is the only proof that a backup works.
pub async fn verify(ctx: &Ctx, meta: &Meta, identity_file: Option<&Path>) -> Result<()> {
    let work = fsutil::WorkDir::new(&ctx.paths.cache)?;
    crate::restore::backup_to_dir(ctx, meta, identity_file, &work.path().join("check"))
        .await
        .map(drop)
        .map_err(|e| match e.code {
            ErrorCode::GitFailed => GmError::new(
                ErrorCode::BackupFailed,
                format!("backup {} is readable, but it cannot be restored", meta.id),
            )
            .cause(&e)
            .hint("it was probably made from a shallow or damaged clone; make a new backup from a complete one"),
            _ => e,
        })
}

/// Decrypts a backup into a temporary bundle that is deleted with the returned directory.
pub async fn open_bundle(
    ctx: &Ctx,
    repo: &Repo,
    meta: &Meta,
    identity_file: Option<&Path>,
) -> Result<(fsutil::WorkDir, PathBuf)> {
    let work = fsutil::WorkDir::new(&ctx.paths.cache)?;
    let bundle = work.path().join("backup.bundle");
    decrypt(ctx, meta, identity_file, &mut create_private(&bundle)?)?;
    let path = bundle.to_string_lossy().into_owned();
    repo.git
        .ok(["bundle", "verify", "--quiet", &path])
        .await
        .map_err(|e| GmError::new(ErrorCode::BackupFailed, "the backup does not contain a valid bundle").cause(e))?;
    Ok((work, bundle))
}
