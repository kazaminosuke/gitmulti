//! Private files, atomic replacement and locks.

use crate::error::{ErrorCode, GmError, Result};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Creates a directory tree whose last component only the user can enter.
pub fn private_dir(path: &Path) -> Result<()> {
    let fail = |e: std::io::Error| {
        GmError::new(
            ErrorCode::Internal,
            format!("cannot create directory {}", path.display()),
        )
        .cause(e)
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path)
            .map_err(fail)?;
        let mode = fs::metadata(path).map_err(fail)?.permissions().mode();
        if mode & 0o077 != 0 {
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).map_err(fail)?;
        }
    }
    #[cfg(not(unix))]
    fs::create_dir_all(path).map_err(fail)?;
    Ok(())
}

/// Replaces a file so that readers see either the old or the new content, never a part.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| GmError::new(ErrorCode::Internal, "path has no parent"))?;
    private_dir(dir)?;
    // tempfile creates the file with mode 0600.
    let mut tmp = tempfile::Builder::new().prefix(".gm-tmp-").tempfile_in(dir)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)
        .map_err(|e| GmError::new(ErrorCode::Internal, format!("cannot write {}", path.display())).cause(e.error))?;
    #[cfg(unix)]
    if let Ok(d) = File::open(dir) {
        let _ = d.sync_all();
    }
    Ok(())
}

pub fn write_json(path: &Path, value: &impl serde::Serialize) -> Result<()> {
    let mut json = serde_json::to_value(value)?;
    crate::redact::redact_json(&mut json);
    write_atomic(path, &serde_json::to_vec_pretty(&json)?)
}

pub fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map(Some).map_err(|e| {
            GmError::new(
                ErrorCode::InvalidConfig,
                format!("state file is damaged: {}", path.display()),
            )
            .cause(format!("line {} column {}", e.line(), e.column()))
            .hint("restore the file from a backup of your state directory, or move it away and retry: gm then starts without what it recorded there")
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Creates a new file that only the user can read. Fails if it exists.
pub fn create_private(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path).map_err(|e| {
        let exists = e.kind() == std::io::ErrorKind::AlreadyExists;
        let code = if exists {
            ErrorCode::Rejected
        } else {
            ErrorCode::Internal
        };
        let error = GmError::new(code, format!("cannot create {}", path.display())).cause(e);
        if exists {
            error.hint("gm never overwrites this kind of file; choose another path")
        } else {
            error
        }
    })
}

/// A private directory for temporary plaintext. It is deleted when dropped. What a killed process
/// left behind is deleted by the next process that makes one.
#[derive(Debug)]
pub struct WorkDir {
    // Dropped in this order: the directory must be gone before the lock is.
    dir: tempfile::TempDir,
    _lock: File,
}

impl WorkDir {
    pub fn new(cache: &Path) -> Result<Self> {
        private_dir(cache)?;
        Self::sweep(cache)?;
        let lock = Self::lock_file(cache)?;
        lock.lock_shared()?;
        let root = cache.join("work");
        private_dir(&root)?;
        let dir = tempfile::Builder::new().prefix("w-").tempdir_in(&root)?;
        Ok(Self { dir, _lock: lock })
    }

    /// Deletes the directories of processes that no longer run.
    pub fn sweep(cache: &Path) -> Result<()> {
        let root = cache.join("work");
        if !root.exists() {
            return Ok(());
        }
        let lock = Self::lock_file(cache)?;
        // Every live directory holds a shared lock, so an exclusive one proves that all are stale.
        if lock.try_lock().is_ok() {
            fs::remove_dir_all(&root)?;
        }
        Ok(())
    }

    fn lock_file(cache: &Path) -> Result<File> {
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        Ok(options.open(cache.join("work.lock"))?)
    }

    pub fn path(&self) -> &Path {
        self.dir.path()
    }
}

/// An advisory lock that the operating system releases when the process ends.
#[derive(Debug)]
pub struct Lock {
    _file: File,
    path: PathBuf,
}

impl Lock {
    /// For a change of settings, which takes a moment: waits for the other process instead of
    /// giving up at once.
    pub fn wait(path: &Path, what: &str) -> Result<Self> {
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            match Self::acquire(path, what) {
                Err(e) if e.code == ErrorCode::Locked && Instant::now() < end => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                done => return done,
            }
        }
    }

    pub fn acquire(path: &Path, what: &str) -> Result<Self> {
        if let Some(dir) = path.parent() {
            private_dir(dir)?;
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        match file.try_lock() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => {
                let holder = fs::read_to_string(holder_path(path)).unwrap_or_default();
                return Err(
                    GmError::new(ErrorCode::Locked, format!("another gm process is changing {what}"))
                        .cause(holder)
                        .hint("wait for it to finish, then run the command again"),
                );
            }
            Err(fs::TryLockError::Error(e)) => return Err(e.into()),
        }
        let _ = fs::write(holder_path(path), format!("pid {}", std::process::id()));
        Ok(Self {
            _file: file,
            path: path.to_owned(),
        })
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = fs::remove_file(holder_path(&self.path));
    }
}

fn holder_path(path: &Path) -> PathBuf {
    path.with_extension("holder")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_is_private_and_replaces() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a/b.json");
        write_atomic(&path, b"one").unwrap();
        write_atomic(&path, b"two").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"two");
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
            let dir_mode = fs::metadata(path.parent().unwrap()).unwrap().permissions().mode();
            assert_eq!(dir_mode & 0o777, 0o700);
        }
    }

    #[test]
    fn second_lock_is_refused_until_release() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lock");
        let first = Lock::acquire(&path, "x").unwrap();
        assert_eq!(Lock::acquire(&path, "x").unwrap_err().code, ErrorCode::Locked);
        drop(first);
        Lock::acquire(&path, "x").unwrap();
    }

    #[test]
    fn work_directories_of_dead_processes_are_removed() {
        let dir = tempfile::tempdir().unwrap();
        let stale = dir.path().join("work/w-old");
        fs::create_dir_all(&stale).unwrap();
        let first = WorkDir::new(dir.path()).unwrap();
        assert!(!stale.exists());
        let second = WorkDir::new(dir.path()).unwrap();
        assert!(first.path().exists() && second.path().exists());
        let path = first.path().to_owned();
        drop(first);
        assert!(!path.exists() && second.path().exists());
    }
}
