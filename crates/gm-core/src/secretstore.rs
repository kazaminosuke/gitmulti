//! Credentials held by GM. The only persistent backend is the operating system's store.

use crate::error::{ErrorCode, GmError, Result};
use crate::redact::register_secret;
use std::collections::HashMap;
use std::sync::Mutex;

/// A value that cannot be printed by accident.
#[derive(Clone)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        let value = value.into().trim().to_owned();
        register_secret(&value);
        Self(value)
    }
    pub fn expose(&self) -> &str {
        &self.0
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}
impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret([REDACTED])")
    }
}

pub trait SecretStore: Send + Sync {
    fn get(&self, key: &str) -> Result<Option<Secret>>;
    fn set(&self, key: &str, value: &Secret) -> Result<()>;
    /// Returns whether an entry existed.
    fn delete(&self, key: &str) -> Result<bool>;
    /// Whether the store can be reached at all.
    fn available(&self) -> Result<()>;
}

pub fn token_key(provider: &str, account: &str) -> String {
    format!("token:{provider}:{account}")
}
pub const BACKUP_KEY: &str = "backup-identity";
const SERVICE: &str = "gmulti";

pub struct OsStore;

fn unavailable(e: impl ToString) -> GmError {
    GmError::new(ErrorCode::KeyringUnavailable, "the system credential store is not available")
        .cause(e)
        .hint("on Linux, start and unlock a Secret Service provider such as gnome-keyring or KWallet; for automation, pass tokens through the documented GM_<PROVIDER>_TOKEN variable")
}

impl SecretStore for OsStore {
    fn get(&self, key: &str) -> Result<Option<Secret>> {
        let entry = keyring::v1::Entry::new(SERVICE, key).map_err(unavailable)?;
        match entry.get_password() {
            Ok(v) => Ok(Some(Secret::new(v))),
            Err(keyring::v1::Error::NoEntry) => Ok(None),
            Err(e) => Err(unavailable(e)),
        }
    }
    fn set(&self, key: &str, value: &Secret) -> Result<()> {
        keyring::v1::Entry::new(SERVICE, key)
            .and_then(|e| e.set_password(value.expose()))
            .map_err(unavailable)
    }
    fn delete(&self, key: &str) -> Result<bool> {
        let entry = keyring::v1::Entry::new(SERVICE, key).map_err(unavailable)?;
        match entry.delete_credential() {
            Ok(()) => Ok(true),
            Err(keyring::v1::Error::NoEntry) => Ok(false),
            Err(e) => Err(unavailable(e)),
        }
    }
    fn available(&self) -> Result<()> {
        keyring::v1::Entry::store_status()
            .as_ref()
            .map(|_| ())
            .map_err(unavailable)
    }
}

/// Keeps secrets for the lifetime of the process. Used by tests.
#[derive(Default)]
pub struct MemoryStore(Mutex<HashMap<String, String>>);

impl SecretStore for MemoryStore {
    fn get(&self, key: &str) -> Result<Option<Secret>> {
        Ok(self.0.lock().expect("lock").get(key).map(Secret::new))
    }
    fn set(&self, key: &str, value: &Secret) -> Result<()> {
        self.0.lock().expect("lock").insert(key.into(), value.expose().into());
        Ok(())
    }
    fn delete(&self, key: &str) -> Result<bool> {
        Ok(self.0.lock().expect("lock").remove(key).is_some())
    }
    fn available(&self) -> Result<()> {
        Ok(())
    }
}
