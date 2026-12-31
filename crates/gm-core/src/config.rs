//! Global (`$XDG_CONFIG_HOME/gm/config.toml`) and repository (`.git/gm/config.toml`) settings.

use crate::error::{ErrorCode, GmError, Result};
use crate::fsutil::{Lock, write_atomic};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::BTreeMap;
use std::path::Path;

pub const VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Visibility {
    Public,
    /// Readable by anyone who has the link.
    Unlisted,
    Private,
    #[default]
    Unknown,
}

impl Visibility {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Unlisted => "unlisted",
            Self::Private => "private",
            Self::Unknown => "unknown",
        }
    }
    /// A target counts as exposed unless it is known to be private.
    pub fn exposes(self) -> bool {
        self != Self::Private
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct GlobalConfig {
    pub version: u32,
    pub defaults: Defaults,
    pub security: Security,
    pub network: Network,
    pub backup: BackupSettings,
    pub archive: ArchiveSettings,
    pub providers: BTreeMap<String, ProviderConfig>,
}

impl Default for GlobalConfig {
    fn default() -> Self {
        Self {
            version: VERSION,
            defaults: Defaults::default(),
            security: Security::default(),
            network: Network::default(),
            backup: BackupSettings::default(),
            archive: ArchiveSettings::default(),
            providers: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct Defaults {
    /// Suggested provider for `gm repo create`.
    pub provider: String,
    pub visibility: Visibility,
}
impl Default for Defaults {
    fn default() -> Self {
        Self {
            provider: "github".into(),
            visibility: Visibility::Private,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ScannerChoice {
    #[default]
    Auto,
    Gitleaks,
    Betterleaks,
    Builtin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum RequireExternal {
    Always,
    /// Required before anything is sent to a target that is not known to be private.
    #[default]
    Public,
    Never,
}

/// What happens to data that nobody can look into, for example encrypted archives.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Uninspectable {
    /// Nothing is sent until each file is accepted with `gm scan allow`.
    #[default]
    Refuse,
    /// A warning names the files, and they are sent.
    Warn,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct Security {
    pub scanner: ScannerChoice,
    pub require_external_scanner: RequireExternal,
    pub uninspectable: Uninspectable,
    /// Archives inside archives that are opened.
    pub max_archive_depth: usize,
    /// Bytes that one compressed file may expand to.
    pub max_unpacked_bytes: u64,
    /// Files that one archive may contain, including those of nested archives.
    pub max_unpacked_files: usize,
    /// Time to open one compressed file.
    pub max_unpack_secs: u64,
    /// Largest Git LFS file that is inspected. It is read into memory.
    pub max_lfs_file_bytes: u64,
    /// Extra remote-helper schemes accepted by the generic provider.
    pub allowed_schemes: Vec<String>,
}

impl Default for Security {
    fn default() -> Self {
        Self {
            scanner: ScannerChoice::default(),
            require_external_scanner: RequireExternal::default(),
            uninspectable: Uninspectable::default(),
            max_archive_depth: 5,
            max_unpacked_bytes: 512 << 20,
            max_unpacked_files: 50_000,
            max_unpack_secs: 120,
            max_lfs_file_bytes: 1 << 30,
            allowed_schemes: vec![],
        }
    }
}
impl Security {
    pub fn unpack_limits(&self) -> crate::unpack::Limits {
        crate::unpack::Limits {
            depth: self.max_archive_depth,
            bytes: self.max_unpacked_bytes,
            files: self.max_unpacked_files,
            time: std::time::Duration::from_secs(self.max_unpack_secs),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct Network {
    /// Longest time for one Git or tool command, including large transfers.
    pub timeout_secs: u64,
    pub retries: u32,
    /// Parallel synchronisations.
    pub jobs: usize,
}
impl Default for Network {
    fn default() -> Self {
        Self {
            timeout_secs: 1800,
            retries: 2,
            jobs: 4,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct BackupSettings {
    /// age recipients (`age1...`) for local encrypted backups. Public values.
    pub recipients: Vec<String>,
    /// Branch prefix for rescue refs on remotes.
    pub rescue_prefix: String,
    /// Bundles kept by an rclone target.
    pub keep_bundles: usize,
}
impl Default for BackupSettings {
    fn default() -> Self {
        Self {
            recipients: vec![],
            rescue_prefix: "gm-rescue".into(),
            keep_bundles: 10,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct ArchiveSettings {
    pub software_heritage: bool,
    pub endpoint: Option<String>,
    pub review_after_days: u32,
}
impl Default for ArchiveSettings {
    fn default() -> Self {
        Self {
            software_heritage: false,
            endpoint: None,
            review_after_days: 28,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(deny_unknown_fields, default)]
pub struct ProviderConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    /// Account name used for credentials that GM stores. Not a secret.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// Limits of your server or plan, when they differ from what gm knows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_push_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_object_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_repo_bytes: Option<u64>,
    /// Shortest time between two synchronisations that follow a push.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_sync_interval_secs: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct RepoConfig {
    pub version: u32,
    /// Name of the Git remote whose refs are the source for all backups.
    pub primary: String,
    /// Declared visibility of the primary when no API can tell.
    pub primary_visibility: Visibility,
    /// Paths whose files may be sent although nobody can look into them, such as
    /// `secrets/*.age`. `*` stands for any text.
    pub uninspectable_paths: Vec<String>,
    pub backups: Vec<BackupTarget>,
}
impl Default for RepoConfig {
    fn default() -> Self {
        Self {
            version: VERSION,
            primary: "origin".into(),
            primary_visibility: Visibility::Unknown,
            uninspectable_paths: vec![],
            backups: vec![],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BackupTarget {
    pub name: String,
    pub url: String,
    pub provider: String,
    #[serde(default)]
    pub visibility: Visibility,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// The user accepted that a private repository is copied to this non-private target.
    #[serde(default)]
    pub allow_public: bool,
    /// Whether `gm push` synchronises this target. It does when this is not set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_push: Option<bool>,
    /// Whether Git LFS files are copied too. They are when this is not set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lfs: Option<bool>,
}
fn yes() -> bool {
    true
}

pub trait Versioned: Serialize + DeserializeOwned + Default {
    fn version(&self) -> u32;
    fn validate(&self) -> Result<()>;
}

impl Versioned for GlobalConfig {
    fn version(&self) -> u32 {
        self.version
    }
    fn validate(&self) -> Result<()> {
        for (id, p) in &self.providers {
            crate::paths::validate_name("provider", id)?;
            if let Some(e) = &p.endpoint {
                crate::http::validate_endpoint(e)?;
            }
            if p.account
                .as_ref()
                .is_some_and(|a| a.contains(['\n', '\r', '\0']) || a.is_empty())
            {
                return Err(GmError::new(ErrorCode::InvalidConfig, "invalid account name").target(id));
            }
        }
        if let Some(e) = &self.archive.endpoint {
            crate::http::validate_endpoint(e)?;
        }
        crate::paths::validate_name("rescue prefix", &self.backup.rescue_prefix)?;
        for r in &self.backup.recipients {
            crate::backup::parse_recipient(r)?;
        }
        if self.network.jobs == 0 || self.network.jobs > 32 || self.network.timeout_secs == 0 {
            return Err(GmError::new(
                ErrorCode::InvalidConfig,
                "network.jobs must be 1-32 and network.timeout_secs positive",
            ));
        }
        if self.backup.keep_bundles == 0 {
            return Err(GmError::new(
                ErrorCode::InvalidConfig,
                "backup.keep_bundles must be at least 1",
            ));
        }
        Ok(())
    }
}

impl Versioned for RepoConfig {
    fn version(&self) -> u32 {
        self.version
    }
    fn validate(&self) -> Result<()> {
        crate::paths::validate_name("remote", &self.primary)?;
        let mut seen = std::collections::BTreeSet::new();
        for b in &self.backups {
            crate::paths::validate_name("backup", &b.name)?;
            if !seen.insert(&b.name) {
                return Err(GmError::new(
                    ErrorCode::InvalidConfig,
                    format!("backup {} is configured twice", b.name),
                ));
            }
        }
        Ok(())
    }
}

pub fn parse<T: Versioned>(text: &str, origin: &str) -> Result<T> {
    #[derive(Deserialize)]
    struct Head {
        version: Option<u32>,
    }
    let invalid = |e: toml::de::Error| {
        // `message()` leaves out the quoted source line, which could hold a secret.
        GmError::new(ErrorCode::InvalidConfig, format!("{origin} is not valid"))
            .cause(e.message())
            .hint("fix the file, replace it with `gm config import`, or move it away to start from the defaults")
    };
    let head: Head = toml::from_str(text).map_err(invalid)?;
    if let Some(v) = head.version
        && v > VERSION
    {
        return Err(GmError::new(
            ErrorCode::InvalidConfig,
            format!("{origin} uses schema version {v}, but this gm supports up to {VERSION}"),
        )
        .hint("update gm; the file was not changed"));
    }
    let config: T = toml::from_str(text).map_err(invalid)?;
    config.validate()?;
    Ok(config)
}

pub fn load<T: Versioned>(path: &Path) -> Result<T> {
    match std::fs::read_to_string(path) {
        Ok(text) => parse(&text, &path.display().to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(GmError::new(ErrorCode::InvalidConfig, format!("cannot read {}", path.display())).cause(e)),
    }
}

pub fn save<T: Versioned>(path: &Path, config: &T) -> Result<()> {
    write_atomic(path, to_text(config)?.as_bytes())
}

/// Serialises a valid configuration and refuses to include anything that looks like a credential.
pub fn to_text<T: Versioned>(config: &T) -> Result<String> {
    config.validate()?;
    let text = toml::to_string_pretty(config)
        .map_err(|e| GmError::new(ErrorCode::Internal, "cannot serialise configuration").cause(e))?;
    if crate::redact::redact(&text) != text {
        return Err(GmError::new(
            ErrorCode::InvalidConfig,
            "the configuration would contain a credential, so it was not saved",
        )
        .hint("store credentials with `gm auth login <provider>`"));
    }
    Ok(text)
}

/// Reads, changes and writes a file while holding its lock.
pub fn update<T: Versioned, R>(path: &Path, change: impl FnOnce(&mut T) -> Result<R>) -> Result<R> {
    let _lock = Lock::acquire(&path.with_extension("lock"), "the configuration")?;
    let mut config: T = load(path)?;
    let result = change(&mut config)?;
    save(path, &config)?;
    Ok(result)
}

/// Replaces a file, even when the old one cannot be read any more.
pub fn replace<T: Versioned>(path: &Path, config: &T) -> Result<()> {
    let _lock = Lock::acquire(&path.with_extension("lock"), "the configuration")?;
    save(path, config)
}

/// Dotted-key access for `gm config`.
pub fn get_key<T: Versioned>(config: &T, key: &str) -> Result<serde_json::Value> {
    let value = serde_json::to_value(config)?;
    key.split('.')
        .try_fold(&value, |v, k| v.get(k))
        .cloned()
        .ok_or_else(|| GmError::new(ErrorCode::NotFound, format!("no such setting: {key}")))
}

pub fn set_key<T: Versioned>(config: &T, key: &str, raw: Option<&[String]>) -> Result<T> {
    let mut value = serde_json::to_value(config)?;
    let unknown = || {
        GmError::new(ErrorCode::Usage, format!("no such setting: {key}")).hint("`gm config list` shows the settings")
    };
    let parts: Vec<&str> = key.split('.').collect();
    let (last, parents) = parts.split_last().ok_or_else(unknown)?;
    let mut node = &mut value;
    for (i, p) in parents.iter().enumerate() {
        // Provider tables are created on demand.
        if i == 1 && parents[0] == "providers" && node.get(*p).is_none() {
            node[*p] = serde_json::json!({});
        }
        node = node.get_mut(*p).ok_or_else(unknown)?;
    }
    let map = node.as_object_mut().ok_or_else(unknown)?;
    match raw {
        None => {
            map.remove(*last);
        }
        Some(values) => {
            let current = map.get(*last);
            let one = || {
                values
                    .first()
                    .filter(|_| values.len() == 1)
                    .ok_or_else(|| GmError::new(ErrorCode::Usage, format!("{key} takes exactly one value")))
            };
            let new = match current {
                Some(serde_json::Value::Array(_)) => serde_json::json!(values),
                Some(serde_json::Value::Bool(_)) => serde_json::json!(parse_bool(one()?)?),
                _ if last.starts_with("max_")
                    || last.starts_with("min_")
                    || matches!(current, Some(serde_json::Value::Number(_))) =>
                {
                    serde_json::json!(
                        one()?
                            .parse::<u64>()
                            .map_err(|_| GmError::new(ErrorCode::Usage, format!("{key} needs a number")))?
                    )
                }
                _ if *last == "enabled" => serde_json::json!(parse_bool(one()?)?),
                _ => serde_json::json!(one()?),
            };
            map.insert((*last).to_owned(), new);
        }
    }
    let changed: T = serde_json::from_value(value)
        .map_err(|e| GmError::new(ErrorCode::Usage, format!("{key} was not changed")).cause(e))?;
    changed.validate()?;
    Ok(changed)
}

fn parse_bool(s: &str) -> Result<bool> {
    match s {
        "true" | "yes" | "on" | "1" => Ok(true),
        "false" | "no" | "off" | "0" => Ok(false),
        _ => Err(GmError::new(ErrorCode::Usage, "expected true or false")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_schema_is_refused() {
        let e = parse::<GlobalConfig>("version = 99\nnew_field = 1", "x").unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidConfig);
        assert!(e.message.contains("99"));
    }

    #[test]
    fn round_trip_and_dotted_keys() {
        let c = GlobalConfig::default();
        let c = set_key(&c, "providers.rebasely.enabled", Some(&["true".into()])).unwrap();
        let c = set_key(&c, "network.retries", Some(&["5".into()])).unwrap();
        let text = toml::to_string_pretty(&c).unwrap();
        assert_eq!(parse::<GlobalConfig>(&text, "x").unwrap(), c);
        assert_eq!(get_key(&c, "network.retries").unwrap(), 5);
        assert!(set_key(&c, "network.nope", Some(&["1".into()])).is_err());
        assert!(set_key(&c, "providers.x.endpoint", Some(&["http://evil.example".into()])).is_err());
        let reset = set_key(&c, "network.retries", None).unwrap();
        assert_eq!(reset.network.retries, 2);
    }

    #[test]
    fn secrets_are_never_written() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.toml");
        let mut c = GlobalConfig::default();
        c.providers.insert(
            "x".into(),
            ProviderConfig {
                account: Some(format!("ghp_{}", "a1B2".repeat(9))),
                ..Default::default()
            },
        );
        assert_eq!(save(&path, &c).unwrap_err().code, ErrorCode::InvalidConfig);
        assert!(!path.exists());
    }

    #[test]
    fn repo_config_rejects_unsafe_names() {
        let text = "[[backups]]\nname = \"../x\"\nurl = \"/a\"\nprovider = \"generic\"";
        assert!(parse::<RepoConfig>(text, "x").is_err());
    }
}
