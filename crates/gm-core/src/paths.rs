//! XDG Base Directory layout. Absolute overrides only, as the specification requires.

use crate::error::{ErrorCode, GmError, Result};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Paths {
    pub config: PathBuf,
    pub cache: PathBuf,
    pub state: PathBuf,
    /// Local encrypted backups (XDG data).
    pub data: PathBuf,
}

const APP: &str = "gm";

impl Paths {
    pub fn from_env() -> Result<Self> {
        let var = |name: &str| std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
        #[cfg(windows)]
        {
            let missing = || GmError::new(ErrorCode::InvalidConfig, "APPDATA is not set");
            let roaming = var("APPDATA").ok_or_else(missing)?;
            let local = var("LOCALAPPDATA").unwrap_or_else(|| roaming.clone());
            Ok(Self {
                config: roaming.join(APP).join("config"),
                cache: local.join(APP).join("cache"),
                state: local.join(APP).join("state"),
                data: local.join(APP).join("data"),
            })
        }
        #[cfg(not(windows))]
        {
            let home = std::env::home_dir().filter(|p| p.is_absolute());
            let pick = |name: &str, fallback: &str| -> Result<PathBuf> {
                var(name)
                    .or_else(|| home.as_ref().map(|h| h.join(fallback)))
                    .map(|p| p.join(APP))
                    .ok_or_else(|| {
                        GmError::new(ErrorCode::InvalidConfig, "HOME is not set")
                            .hint(format!("set HOME or {name} to an absolute path"))
                    })
            };
            Ok(Self {
                config: pick("XDG_CONFIG_HOME", ".config")?,
                cache: pick("XDG_CACHE_HOME", ".cache")?,
                state: pick("XDG_STATE_HOME", ".local/state")?,
                data: pick("XDG_DATA_HOME", ".local/share")?,
            })
        }
    }

    pub fn under(root: &Path) -> Self {
        Self {
            config: root.join("config"),
            cache: root.join("cache"),
            state: root.join("state"),
            data: root.join("data"),
        }
    }

    pub fn global_config(&self) -> PathBuf {
        self.config.join("config.toml")
    }
    pub fn logs(&self) -> PathBuf {
        self.state.join("log")
    }
    pub fn repo_state(&self, id: &RepoId) -> PathBuf {
        self.state.join("repos").join(id.as_str())
    }
    pub fn repo_backups(&self, id: &RepoId) -> PathBuf {
        self.data.join("backups").join(id.as_str())
    }
}

/// Identifies one local repository. Validated, because it becomes a path component.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct RepoId(String);

impl RepoId {
    pub fn generate() -> Result<Self> {
        Ok(Self(random_hex(8)?))
    }
    pub fn parse(s: &str) -> Option<Self> {
        (s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()))
            .then(|| Self(s.to_owned()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

pub fn random_hex(bytes: usize) -> Result<String> {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).map_err(|e| GmError::new(ErrorCode::Internal, "no system randomness").cause(e))?;
    Ok(hex::encode(buf))
}

/// Names of backup targets, operations and files that GM turns into paths or refs.
pub fn validate_name(kind: &str, name: &str) -> Result<()> {
    let ok = !name.is_empty()
        && name.len() <= 64
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && !name.ends_with('.')
        && !name.contains("..")
        && !name.ends_with(".lock")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
    if ok {
        Ok(())
    } else {
        Err(GmError::new(ErrorCode::Usage, format!("invalid {kind} name: {name:?}"))
            .hint("use 1-64 letters, digits, '-', '_' or '.', starting with a letter or digit"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_path_traversal() {
        for bad in ["", "..", "../x", "a/b", "/etc", "-x", "a..b", "x.lock", "a\0"] {
            assert!(validate_name("target", bad).is_err(), "{bad:?}");
            assert!(RepoId::parse(bad).is_none());
        }
        validate_name("target", "my-backup_1.x").unwrap();
        let id = RepoId::generate().unwrap();
        assert_eq!(RepoId::parse(id.as_str()), Some(id));
    }
}
