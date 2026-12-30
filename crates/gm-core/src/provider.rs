//! The contract between the core and hosting services.

use crate::config::Visibility;
use crate::ctx::Ctx;
use crate::error::{ErrorCode, GmError, Result};
use crate::remote_url::RemoteUrl;
use crate::secretstore::Secret;
use async_trait::async_trait;
use serde::Serialize;
use std::path::Path;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Hosted,
    Decentralized,
    Helper,
    Storage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Maturity {
    Stable,
    Experimental,
}

/// The strongest check that was made for this provider. Shown to users as is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Evidence {
    /// Round trip with the real tool in an isolated environment.
    LocalRoundTrip,
    /// The real tool or public API was run, but nothing was written to the service.
    ToolRun,
    /// The upstream source code was read.
    SourceRead,
    /// Only the service's own documentation was read. Expect surprises.
    DocsOnly,
}

macro_rules! capabilities {
    ($($variant:ident => $name:literal),* $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
        #[serde(rename_all = "snake_case")]
        pub enum Capability { $($variant),* }
        impl Capability {
            pub const ALL: &'static [Capability] = &[$(Self::$variant),*];
            pub fn as_str(self) -> &'static str { match self { $(Self::$variant => $name),* } }
        }
    };
}
capabilities! {
    AuthStatus => "auth_status",
    Login => "login",
    Logout => "logout",
    Identities => "identities",
    IdentityExport => "identity_export",
    RepoCreate => "repo_create",
    RepoList => "repo_list",
    RepoInfo => "repo_info",
    Clone => "clone",
    Fetch => "fetch",
    Push => "push",
    ForcePush => "force_push",
    BranchCreate => "branch_create",
    BranchDelete => "branch_delete",
    Tags => "tags",
    PrivateRepos => "private_repos",
    Lfs => "lfs",
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "support", content = "reason", rename_all = "snake_case")]
pub enum Support {
    Yes,
    /// Works with a limitation, or was not verified.
    Partial(&'static str),
    No(&'static str),
}

#[derive(Debug, Clone, Copy, Serialize, Default)]
pub struct Limits {
    pub max_push_bytes: Option<u64>,
    pub max_object_bytes: Option<u64>,
    pub max_repo_bytes: Option<u64>,
    pub note: &'static str,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Tool {
    pub name: &'static str,
    pub install: &'static str,
}

/// Credentials that GM stores itself, as opposed to those of an official CLI.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct TokenAuth {
    pub env: &'static str,
    /// Host that receives the token over Git's HTTPS transport.
    pub git_host: &'static str,
    /// User name for Git. `None` means the configured account name.
    pub git_user: Option<&'static str>,
    /// Where the user creates the token, and which scopes it needs.
    pub help: &'static str,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Descriptor {
    pub id: &'static str,
    pub name: &'static str,
    pub kind: Kind,
    pub maturity: Maturity,
    pub evidence: Evidence,
    pub default_enabled: bool,
    /// Everything pushed can be read by anyone, whatever the user asks for.
    pub public_only: bool,
    pub hosts: &'static [&'static str],
    pub schemes: &'static [&'static str],
    pub homepage: &'static str,
    pub tools: &'static [Tool],
    pub token: Option<TokenAuth>,
    pub limits: Limits,
    pub capabilities: &'static [(Capability, Support)],
    pub notes: &'static [&'static str],
}

impl Descriptor {
    pub fn support(&self, capability: Capability) -> Support {
        self.capabilities
            .iter()
            .find(|(c, _)| *c == capability)
            .map_or(Support::No("not implemented in gm"), |(_, s)| *s)
    }
    pub fn unsupported(&self, capability: Capability) -> GmError {
        let reason = match self.support(capability) {
            Support::No(r) | Support::Partial(r) => r,
            Support::Yes => "not available in this situation",
        };
        GmError::new(
            ErrorCode::Unsupported,
            format!("{} does not support {} through gm", self.name, capability.as_str()),
        )
        .cause(reason)
        .target(self.id)
        .hint(format!("`gm provider info {}` lists what is supported", self.id))
    }
    pub fn require(&self, capability: Capability) -> Result<()> {
        match self.support(capability) {
            Support::No(_) => Err(self.unsupported(capability)),
            _ => Ok(()),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct AuthStatus {
    pub authenticated: bool,
    /// Public name of the account or identity.
    pub account: Option<String>,
    /// `gm`, `environment`, or the name of the official CLI that owns the credential.
    pub managed_by: String,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Identity {
    /// Public identifier: user name, npub, DID.
    pub id: String,
    pub label: Option<String>,
    pub active: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct RepoInfo {
    pub name: String,
    pub clone_url: Option<String>,
    pub web_url: Option<String>,
    pub visibility: Visibility,
    pub default_branch: Option<String>,
    pub size_bytes: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct CreateRepo {
    /// `owner/name` or `name`.
    pub name: String,
    pub visibility: Visibility,
    pub description: Option<String>,
    /// Local repository, needed by networks that publish from a working copy.
    pub repo_dir: Option<std::path::PathBuf>,
}

pub enum LoginOutcome {
    Done(AuthStatus),
    /// The CLI should run this official program with the terminal attached.
    RunInteractive(crate::exec::Cmd),
}

/// How often gm may send data without being asked for each time.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct Pacing {
    /// Whether `gm push` also synchronises this kind of target. `gm sync` always does.
    pub after_push: bool,
    /// Shortest time between two synchronisations that follow a push.
    pub min_interval_secs: u64,
    /// Sent with each synchronisation, for example to keep the service from starting CI jobs.
    pub push_options: &'static [&'static str],
}

#[async_trait]
pub trait Provider: Send + Sync {
    fn descriptor(&self) -> &'static Descriptor;

    fn pacing(&self) -> Pacing {
        let (after_push, min_interval_secs) = match self.descriptor().kind {
            // Every synchronisation publishes events or transactions that stay forever.
            Kind::Decentralized => (false, 600),
            Kind::Hosted => (true, 60),
            // Every synchronisation uploads the whole repository.
            Kind::Storage => (true, 600),
            Kind::Helper => (true, 0),
        };
        Pacing {
            after_push,
            min_interval_secs,
            push_options: &[],
        }
    }

    fn matches(&self, url: &RemoteUrl) -> bool {
        let d = self.descriptor();
        d.schemes.contains(&url.scheme.as_str())
            || (matches!(url.scheme.as_str(), "https" | "ssh")
                && url
                    .host
                    .as_deref()
                    .is_some_and(|h| d.hosts.contains(&h) || d.hosts.contains(&h.split(':').next().unwrap_or(h))))
    }

    /// The name that `repo_info` expects for a URL.
    fn repo_name(&self, url: &RemoteUrl) -> String {
        url.slug().to_owned()
    }

    async fn auth_status(&self, _ctx: &Ctx) -> Result<AuthStatus> {
        Err(self.descriptor().unsupported(Capability::AuthStatus))
    }
    /// `token` is present when the user supplied one on standard input.
    async fn login(&self, _ctx: &Ctx, _token: Option<Secret>) -> Result<LoginOutcome> {
        Err(self.descriptor().unsupported(Capability::Login))
    }
    async fn identities(&self, _ctx: &Ctx) -> Result<Vec<Identity>> {
        Err(self.descriptor().unsupported(Capability::Identities))
    }
    /// Writes the private identity to a new file.
    async fn export_identity(&self, _ctx: &Ctx, _to: &Path) -> Result<()> {
        Err(self.descriptor().unsupported(Capability::IdentityExport))
    }
    async fn create_repo(&self, _ctx: &Ctx, _request: &CreateRepo) -> Result<RepoInfo> {
        Err(self.descriptor().unsupported(Capability::RepoCreate))
    }
    async fn list_repos(&self, _ctx: &Ctx, _limit: usize) -> Result<Vec<RepoInfo>> {
        Err(self.descriptor().unsupported(Capability::RepoList))
    }
    async fn repo_info(&self, _ctx: &Ctx, _name: &str) -> Result<RepoInfo> {
        Err(self.descriptor().unsupported(Capability::RepoInfo))
    }
    /// Current visibility of the repository behind a URL.
    async fn visibility(&self, ctx: &Ctx, url: &RemoteUrl) -> Result<Visibility> {
        if self.descriptor().public_only {
            return Ok(Visibility::Public);
        }
        match self.descriptor().support(Capability::RepoInfo) {
            Support::No(_) => Ok(Visibility::Unknown),
            _ => Ok(self.repo_info(ctx, &self.repo_name(url)).await?.visibility),
        }
    }
    /// Provider-specific checks for `gm doctor` and `gm provider check`.
    async fn check(&self, _ctx: &Ctx) -> Result<Vec<String>> {
        Ok(vec![])
    }
}

#[derive(Clone)]
pub struct Registry(pub Vec<Arc<dyn Provider>>);

impl Registry {
    pub fn get(&self, id: &str) -> Result<Arc<dyn Provider>> {
        self.0.iter().find(|p| p.descriptor().id == id).cloned().ok_or_else(|| {
            GmError::new(ErrorCode::NotFound, format!("unknown provider: {id}"))
                .hint("`gm provider list` shows the known providers")
        })
    }
    /// The provider for a URL. `generic` accepts whatever nobody else claims.
    pub fn for_url(&self, url: &RemoteUrl) -> Result<Arc<dyn Provider>> {
        match self.0.iter().find(|p| p.matches(url)) {
            Some(p) => Ok(p.clone()),
            None => self.get("generic"),
        }
    }
}

pub fn is_enabled(ctx: &Ctx, d: &Descriptor) -> bool {
    ctx.config
        .providers
        .get(d.id)
        .and_then(|p| p.enabled)
        .unwrap_or(d.default_enabled)
}

pub fn require_enabled(ctx: &Ctx, d: &Descriptor) -> Result<()> {
    if is_enabled(ctx, d) {
        return Ok(());
    }
    let why = if d.public_only {
        "it publishes everything irrevocably"
    } else if d.maturity == Maturity::Experimental {
        "it is experimental"
    } else {
        "it is turned off"
    };
    Err(GmError::new(
        ErrorCode::ProviderDisabled,
        format!("{} is disabled because {why}", d.name),
    )
    .target(d.id)
    .hint(format!(
        "read `gm provider info {0}`, then run `gm provider enable {0}`",
        d.id
    )))
}
