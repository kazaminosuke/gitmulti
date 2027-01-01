//! Everything an operation needs besides its arguments.

use crate::config::{self, GlobalConfig};
use crate::error::Result;
use crate::paths::Paths;
use crate::provider::{Descriptor, Limits};
use crate::secretstore::{Secret, SecretStore, token_key};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone)]
pub struct Ctx {
    pub paths: Paths,
    pub config: GlobalConfig,
    pub secrets: Arc<dyn SecretStore>,
    /// The gm executable, which Git calls as a credential helper.
    pub helper_exe: Option<PathBuf>,
    pub non_interactive: bool,
    /// `(host, provider id)` pairs whose Git credentials come from GM.
    pub token_hosts: Vec<(String, String)>,
    /// Variables for the Git helpers of the enabled providers.
    pub tool_env: Vec<(String, String)>,
    /// The SSH agent of this session, if one runs.
    pub ssh_agent: Option<crate::agent::Agent>,
    /// Git settings of the enabled providers.
    pub git_config: Vec<(String, String)>,
    /// Hands tokens from the environment to the credential helper.
    pub token_relay: Option<Arc<crate::relay::Relay>>,
    /// Follows and stops a long operation.
    pub watch: crate::watch::Watch,
}

impl Ctx {
    pub fn new(paths: Paths, secrets: Arc<dyn SecretStore>) -> Result<Self> {
        let config = config::load(&paths.global_config())?;
        Ok(Self::with_config(paths, config, secrets))
    }

    pub fn with_config(paths: Paths, config: GlobalConfig, secrets: Arc<dyn SecretStore>) -> Self {
        Self {
            paths,
            config,
            secrets,
            helper_exe: None,
            non_interactive: true,
            token_hosts: vec![],
            tool_env: vec![],
            ssh_agent: None,
            git_config: vec![],
            token_relay: None,
            watch: Default::default(),
        }
    }

    pub fn timeout(&self) -> Duration {
        Duration::from_secs(self.config.network.timeout_secs)
    }

    pub fn account(&self, provider: &str) -> String {
        self.config
            .providers
            .get(provider)
            .and_then(|p| p.account.clone())
            .unwrap_or_else(|| "default".into())
    }

    pub fn endpoint(&self, provider: &str, default: &str) -> String {
        self.config
            .providers
            .get(provider)
            .and_then(|p| p.endpoint.clone())
            .unwrap_or_else(|| default.to_owned())
    }

    /// Limits of a provider, with the user's own values first.
    pub fn limits(&self, d: &Descriptor) -> Limits {
        let own = self.config.providers.get(d.id);
        Limits {
            max_push_bytes: own.and_then(|p| p.max_push_bytes).or(d.limits.max_push_bytes),
            max_object_bytes: own.and_then(|p| p.max_object_bytes).or(d.limits.max_object_bytes),
            max_repo_bytes: own.and_then(|p| p.max_repo_bytes).or(d.limits.max_repo_bytes),
            note: d.limits.note,
        }
    }

    /// The token GM holds for a provider, and where it came from.
    pub fn token(&self, d: &Descriptor) -> Result<Option<(Secret, &'static str)>> {
        let Some(auth) = d.token else { return Ok(None) };
        if let Ok(v) = std::env::var(auth.env)
            && !v.trim().is_empty()
        {
            return Ok(Some((Secret::new(v), "environment")));
        }
        if let Some(v) = crate::relay::ask(d.id) {
            return Ok(Some((v, "environment")));
        }
        // A login records the account name. Without one there is nothing to look up, and
        // public requests work on machines that have no credential store.
        if self
            .config
            .providers
            .get(d.id)
            .and_then(|p| p.account.as_ref())
            .is_none()
        {
            return Ok(None);
        }
        Ok(self
            .secrets
            .get(&token_key(d.id, &self.account(d.id)))?
            .map(|s| (s, "gm")))
    }
}
