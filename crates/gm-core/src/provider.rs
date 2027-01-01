//! The contract between the core and hosting services.

use crate::config::Visibility;
use crate::copies::{ReadBack, Replication};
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

/// What the code for this provider was written from. [`Verification`] says how it was tested.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Evidence {
    /// Round trip with the real service, with an account that exists for it.
    ServiceRoundTrip,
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
    IdentityCreate => "identity_create",
    IdentityExport => "identity_export",
    IdentityImport => "identity_import",
    RepoCreate => "repo_create",
    RepoList => "repo_list",
    RepoInfo => "repo_info",
    Visibility => "visibility",
    Clone => "clone",
    Fetch => "fetch",
    Push => "push",
    ForcePush => "force_push",
    BranchCreate => "branch_create",
    BranchDelete => "branch_delete",
    Tags => "tags",
    PrivateRepos => "private_repos",
    Lfs => "lfs",
    Restore => "restore",
}

/// How much of a feature gm has. It says nothing about tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Implementation {
    Implemented,
    /// Something is still missing in gm.
    Partial,
    /// Possible, but not written yet.
    Missing,
    /// The service offers no legitimate way to do it. The note says why.
    Unsupported,
}

/// The strongest test of a feature. It says nothing about completeness.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verification {
    /// Seen to work with the real service.
    Service,
    /// Seen to work with the real programs on an isolated computer.
    Tool,
    /// Tested against a substitute that answers like the documentation or the source code.
    Mock,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Feature {
    pub implementation: Implementation,
    pub verification: Verification,
    /// A condition of the service, or the reason why it cannot be done.
    pub note: &'static str,
}

impl Feature {
    pub const SERVICE: Self = Self::checked(Verification::Service);
    pub const TOOL: Self = Self::checked(Verification::Tool);
    pub const MOCK: Self = Self::checked(Verification::Mock);
    pub const UNTESTED: Self = Self::checked(Verification::None);

    const fn checked(verification: Verification) -> Self {
        Self {
            implementation: Implementation::Implemented,
            verification,
            note: "",
        }
    }
    pub const fn note(self, note: &'static str) -> Self {
        Self { note, ..self }
    }
    pub const fn impossible(reason: &'static str) -> Self {
        Self {
            implementation: Implementation::Unsupported,
            verification: Verification::None,
            note: reason,
        }
    }
}

/// Whether gm offers a feature at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "support", content = "reason", rename_all = "snake_case")]
pub enum Support {
    Yes,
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
    /// Arguments that print the version. Empty when the program has no such option.
    pub version_args: &'static [&'static str],
    /// Older versions lack something that gm uses.
    pub minimum: &'static str,
    /// The version that gm was tested with.
    pub tested: &'static str,
}

impl Tool {
    pub const fn new(name: &'static str, install: &'static str) -> Self {
        Self {
            name,
            install,
            version_args: &[],
            minimum: "",
            tested: "",
        }
    }
    pub const fn version(self, args: &'static [&'static str], minimum: &'static str, tested: &'static str) -> Self {
        Self {
            version_args: args,
            minimum,
            tested,
            ..self
        }
    }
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
    /// Whether strangers keep copies of everything that was sent, so that nobody can withdraw it.
    pub permanent: bool,
    /// The network drops data that nobody asks for. A copy that came back today may be gone later.
    pub evicts: bool,
    pub hosts: &'static [&'static str],
    pub schemes: &'static [&'static str],
    pub homepage: &'static str,
    pub tools: &'static [Tool],
    pub token: Option<TokenAuth>,
    pub limits: Limits,
    #[serde(skip)]
    pub features: fn(Capability) -> Feature,
    pub notes: &'static [&'static str],
}

impl Descriptor {
    pub fn support(&self, capability: Capability) -> Support {
        let f = self.feature(capability);
        match f.implementation {
            Implementation::Implemented => Support::Yes,
            Implementation::Partial => Support::Partial(f.note),
            Implementation::Missing | Implementation::Unsupported => Support::No(f.note),
        }
    }
    pub fn feature(&self, capability: Capability) -> Feature {
        (self.features)(capability)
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

#[derive(Debug, Clone, Default)]
pub struct NewIdentity {
    pub name: String,
    pub email: Option<String>,
    /// Protects the key file, if the network has that.
    pub passphrase: Option<Secret>,
}

/// The program of a network that has to run so that others can get the repositories.
#[derive(Debug, Clone, Serialize)]
pub struct NodeState {
    pub running: bool,
    /// Its public identifier on the network, if it runs.
    pub id: Option<String>,
    /// Other nodes that it is connected to.
    pub connections: usize,
    /// It starts only with the passphrase of the key, which gm does not keep.
    pub needs_passphrase: bool,
}

pub enum LoginOutcome {
    Done(AuthStatus),
    /// The CLI should run this official program with the terminal attached.
    RunInteractive(crate::exec::Cmd),
}

/// What a service needs when gm synchronises it. Every enabled target follows each push of the
/// primary; a provider changes that only when its terms forbid it.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct Pacing {
    /// Whether `gm push` also synchronises this kind of target. `gm sync` always does.
    pub after_push: bool,
    /// Shortest time between two synchronisations that follow a push. 0 means no break.
    pub min_interval_secs: u64,
    /// Sent with each synchronisation, for example to keep the service from starting CI jobs.
    pub push_options: &'static [&'static str],
}

fn no_node(d: &Descriptor) -> GmError {
    GmError::new(
        ErrorCode::Unsupported,
        format!("{} has no node that gm can start or stop", d.name),
    )
    .target(d.id)
}

#[async_trait]
pub trait Provider: Send + Sync {
    fn descriptor(&self) -> &'static Descriptor;

    fn pacing(&self) -> Pacing {
        Pacing {
            after_push: true,
            min_interval_secs: 0,
            push_options: &[],
        }
    }

    /// Directories of a repository whose workflows the service runs after a push, although they
    /// may be made for another service. It reads the first one that exists.
    fn shared_jobs(&self) -> &'static [&'static str] {
        &[]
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
    /// Whether [`Self::unlock`] exists.
    fn unlocks(&self) -> bool {
        false
    }
    /// Opens a key that a passphrase protects, for as long as the agent of the system keeps it.
    async fn unlock(&self, _ctx: &Ctx, _phrase: &Secret) -> Result<AuthStatus> {
        let name = self.descriptor().name;
        Err(GmError::new(
            ErrorCode::Unsupported,
            format!("{name} has no key that gm can unlock"),
        ))
    }
    /// Whether the network has a program of its own that gm can start and stop.
    fn has_node(&self) -> bool {
        false
    }
    async fn node(&self, _ctx: &Ctx) -> Result<NodeState> {
        Err(no_node(self.descriptor()))
    }
    /// Starts it with the official tool. `phrase` opens the key, if it has one.
    async fn start_node(&self, _ctx: &Ctx, _phrase: Option<&Secret>) -> Result<NodeState> {
        Err(no_node(self.descriptor()))
    }
    async fn stop_node(&self, _ctx: &Ctx) -> Result<NodeState> {
        Err(no_node(self.descriptor()))
    }
    /// Ends the session of the official tool. Never deletes a key that is the identity itself.
    /// Returns what happened. Tokens that gm holds are removed by the caller.
    async fn logout(&self, _ctx: &Ctx) -> Result<String> {
        Err(self.descriptor().unsupported(Capability::Logout))
    }
    async fn identities(&self, _ctx: &Ctx) -> Result<Vec<Identity>> {
        Err(self.descriptor().unsupported(Capability::Identities))
    }
    /// Makes a new identity. Must fail when that would replace one.
    async fn create_identity(&self, _ctx: &Ctx, _new: &NewIdentity) -> Result<LoginOutcome> {
        Err(self.descriptor().unsupported(Capability::IdentityCreate))
    }
    /// Takes over an identity that [`Provider::export_identity`] wrote. Must fail when that would
    /// replace one.
    async fn import_identity(&self, _ctx: &Ctx, _from: &Path, _new: &NewIdentity) -> Result<LoginOutcome> {
        Err(self.descriptor().unsupported(Capability::IdentityImport))
    }
    /// Writes the private identity to a new file.
    /// `passphrase` protects the file, for tools that export only encrypted keys.
    async fn export_identity(&self, _ctx: &Ctx, _to: &Path, _passphrase: Option<&Secret>) -> Result<()> {
        Err(self.descriptor().unsupported(Capability::IdentityExport))
    }
    /// Runs after the file of an export is complete, so that gm need not warn any longer.
    async fn exported(&self, _ctx: &Ctx) -> Result<()> {
        Ok(())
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
            Support::No(_) => anonymous_visibility(ctx, url).await,
            _ => Ok(self.repo_info(ctx, &self.repo_name(url)).await?.visibility),
        }
    }
    /// The checks of a login that need neither the service nor a change. `--dry-run` stops after them.
    fn check_login(&self, _ctx: &Ctx, _with_token: bool) -> Result<()> {
        Ok(())
    }
    /// The same for a new identity, or for the import of the file `from`. Only reads.
    async fn check_identity(&self, _ctx: &Ctx, _new: &NewIdentity, _from: Option<&Path>) -> Result<()> {
        Ok(())
    }
    /// The same for a new repository.
    fn check_create(&self, _request: &CreateRepo) -> Result<()> {
        Ok(())
    }
    /// Refuses an address that the service or its tool cannot use for a push.
    fn check_address(&self, _url: &RemoteUrl) -> Result<()> {
        Ok(())
    }
    /// How a person gets an account, with every argument that the command needs. `None`: the
    /// general advice is enough.
    fn account_help(&self) -> Option<&'static str> {
        None
    }
    /// Runs before gm clones, fetches or restores. For networks whose Git helper reads only what
    /// another command brought to this computer.
    async fn before_read(&self, _ctx: &Ctx, _url: &RemoteUrl) -> Result<()> {
        Ok(())
    }
    /// Whether the present state of the repository exists outside of this computer, as the official
    /// tool or the network says. With `announce`, others are told about it first.
    async fn replication(&self, _ctx: &Ctx, url: &RemoteUrl, _announce: bool) -> Result<Replication> {
        Ok(crate::copies::usual(self.descriptor().kind, url))
    }
    /// How to read the repository from outside, without anything that this computer has kept. `work`
    /// is an empty directory.
    async fn read_back(&self, _ctx: &Ctx, _url: &RemoteUrl, _work: &Path) -> Result<ReadBack> {
        Ok(ReadBack::Restore(vec![]))
    }
    /// Whether the login state can be read without asking a server.
    fn auth_is_local(&self) -> bool {
        self.descriptor().kind != Kind::Hosted
    }
    /// Whether `gm account use` can choose between several identities.
    fn selects_accounts(&self) -> bool {
        self.descriptor().token.is_some()
    }
    /// Variables that make the official tool and its Git helper use the same settings.
    fn environment(&self, _ctx: &Ctx) -> Vec<(String, String)> {
        vec![]
    }
    /// Settings for each Git command of gm, such as the credential helper of the official tool.
    /// They exist only for that command: gm never writes them into the user's configuration.
    fn git_config(&self, _ctx: &Ctx) -> Vec<(String, String)> {
        vec![]
    }
    /// What this provider needs besides its programs and an account. Reads only. `online` allows
    /// a question to the service.
    async fn diagnose(&self, _ctx: &Ctx, _online: bool) -> Result<Vec<Step>> {
        Ok(vec![])
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StepStatus {
    Ok,
    /// Works, but a person should know something.
    Note,
    /// Has to be done before the provider works.
    Todo,
}

/// One line of a diagnosis.
#[derive(Debug, Clone, Serialize)]
pub struct Step {
    pub name: String,
    pub status: StepStatus,
    pub detail: String,
    /// A command or an action that solves it.
    pub fix: Option<String>,
}

impl Step {
    pub fn ok(name: &str, detail: impl Into<String>) -> Self {
        Self::with(name, StepStatus::Ok, detail, None)
    }
    pub fn note(name: &str, detail: impl Into<String>, fix: impl Into<String>) -> Self {
        Self::with(name, StepStatus::Note, detail, Some(fix.into()))
    }
    pub fn todo(name: &str, detail: impl Into<String>, fix: impl Into<String>) -> Self {
        Self::with(name, StepStatus::Todo, detail, Some(fix.into()))
    }
    fn with(name: &str, status: StepStatus, detail: impl Into<String>, fix: Option<String>) -> Self {
        Self {
            name: name.into(),
            status,
            detail: detail.into(),
            fix,
        }
    }
}

/// Asks a server for the refs without any credential. If it answers, everyone can read them.
/// Silence proves nothing: the repository can be private, missing or out of reach.
pub async fn anonymous_visibility(ctx: &Ctx, url: &RemoteUrl) -> Result<Visibility> {
    Ok(match anonymous_refs(ctx, url).await? {
        Some(_) => Visibility::Public,
        None => Visibility::Unknown,
    })
}

/// What a stranger sees there, or `None` without an answer.
pub async fn anonymous_refs(ctx: &Ctx, url: &RemoteUrl) -> Result<Option<crate::git::Refs>> {
    if url.scheme != "https" {
        return Ok(None);
    }
    // No settings, no helpers and no home directory, where libcurl looks for passwords.
    let out = crate::exec::Cmd::new(crate::exec::require("git", "https://git-scm.com/downloads")?)
        .args(["ls-remote", "--quiet", "--", url.as_str()])
        .env("GIT_DIR", "/dev/null/none")
        .env("HOME", "/dev/null/none")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_COUNT", "0")
        .env("GIT_ASKPASS", "")
        .env("SSH_ASKPASS", "")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .timeout(ctx.timeout())
        .output()
        .await?;
    Ok(out.ok().then(|| crate::git::parse_refs(&out.text())))
}

#[derive(Clone)]
pub struct Registry(pub Vec<Arc<dyn Provider>>);

impl Registry {
    pub fn get(&self, id: &str) -> Result<Arc<dyn Provider>> {
        if let Some(p) = self.0.iter().find(|p| p.descriptor().id == id) {
            return Ok(p.clone());
        }
        Err(match crate::retired::by_id(id) {
            Some(r) => r.error(),
            None => GmError::new(ErrorCode::NotFound, format!("unknown provider: {id}"))
                .hint("`gm provider list` shows the known providers"),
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
    let why = if d.permanent {
        "nobody can withdraw what was sent there"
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
