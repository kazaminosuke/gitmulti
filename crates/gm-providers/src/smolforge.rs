//! SmolForge through its official CLI `sf`, which keeps the session and gives Git its credentials.

use crate::rest::{text, visibility};
use crate::{SERVER_ACCOUNT, check_repo_name, tool_cmd, tool_error, tool_json};
use async_trait::async_trait;
use gm_core::config::Visibility;
use gm_core::exec::{Output, which};
use gm_core::provider::*;
use gm_core::remote_url::RemoteUrl;
use gm_core::secretstore::{Secret, token_key};
use gm_core::{Ctx, ErrorCode, GmError, Result};
use serde_json::Value;

pub struct SmolForge;

const SITE: &str = "https://forge.smol.ai";
/// The user's variables and settings could otherwise send a request to another server.
const BASE: &str = "--base-url=https://forge.smol.ai";

static D: Descriptor = Descriptor {
    id: "smolforge",
    name: "SmolForge",
    kind: Kind::Hosted,
    maturity: Maturity::Experimental,
    evidence: Evidence::ServiceRoundTrip,
    default_enabled: false,
    public_only: false,
    permanent: false,
    evicts: false,
    hosts: &["forge.smol.ai"],
    schemes: &[],
    homepage: SITE,
    // Versions before 0.8 print their help instead of a version.
    tools: &[Tool::new("sf", "npm install -g @smolai/forge").version(&["--version"], "0.9.0", "0.9.0")],
    token: None,
    limits: Limits {
        max_push_bytes: Some(500 << 20),
        max_object_bytes: None,
        max_repo_bytes: None,
        note: "the documentation states 500 MiB per push",
    },
    features: |c| match c {
        Capability::Login => {
            Feature::MOCK.note("starts `sf auth login`; `sf` keeps the session, and gm stores nothing")
        }
        Capability::Logout => {
            Feature::MOCK.note("`sf auth logout`, which also revokes the Git credentials that `sf` made")
        }
        Capability::RepoCreate => Feature::SERVICE
            .note("in the own account; `sf` has no command that creates a repository in an organisation"),
        Capability::IdentityCreate | Capability::IdentityExport | Capability::IdentityImport => SERVER_ACCOUNT,
        Capability::Lfs => Feature::MOCK,
        _ => Feature::SERVICE,
    },
    notes: &[
        "The service calls itself a preview; do not keep the only copy there.",
        "Unlisted repositories can be read by anyone who has the URL.",
        "Git gets its credential from `sf`, for this one service and only while gm runs Git. `sf` makes one for each repository when it is needed; it is valid for 7 days.",
        "It runs the workflows in `.github/workflows` of a copy too, and a push to the default branch cannot switch that off. When a repository has a directory `.forge/workflows`, SmolForge reads only that one.",
        "Addresses must end in `.git`: `sf` gives no credential for others.",
    ],
};

fn info(v: &Value) -> RepoInfo {
    let owner = text(&v["owner"], "username").or_else(|| text(v, "owner_username"));
    let name = owner.zip(text(v, "name")).map(|(o, n)| format!("{o}/{n}"));
    RepoInfo {
        clone_url: name.as_ref().map(|n| format!("{SITE}/{n}.git")),
        web_url: name.as_ref().map(|n| format!("{SITE}/{n}")),
        name: name.unwrap_or_default(),
        visibility: visibility(v),
        default_branch: text(v, "default_branch"),
        size_bytes: v["size_bytes"].as_u64(),
    }
}

/// The same for an answer that names no owner, as the list and the creation do. What belongs to an
/// organisation has its ID there.
fn owned(v: &Value, me: &str) -> RepoInfo {
    let found = info(v);
    if !found.name.is_empty() || !v["org_id"].is_null() {
        return found;
    }
    let mut v = v.clone();
    v["owner_username"] = me.into();
    info(&v)
}

/// `sf` ends each failure with an object that names the kind of problem.
fn failure(what: &str, out: &Output) -> GmError {
    let Ok(v) = serde_json::from_slice::<Value>(&out.stdout) else {
        return tool_error(&D, what, out);
    };
    let message = text(&v, "message").unwrap_or_default();
    let (code, hint) = match v["code"].as_str().unwrap_or("") {
        "AUTH_REQUIRED" => (
            ErrorCode::AuthRequired,
            "run `gm auth login smolforge`, or `sf auth login`",
        ),
        "AUTHORIZATION_DENIED" => (ErrorCode::AuthFailed, "the account lacks permission for this"),
        "NOT_FOUND" => (
            ErrorCode::NotFound,
            "check the name; private repositories look missing without permission",
        ),
        "CONFLICT" => (ErrorCode::Rejected, "see `gm repo list --provider smolforge`"),
        _ if message.starts_with("429") => (ErrorCode::RateLimited, "wait, then retry"),
        "TRANSPORT_FAILURE" | "EDGE_REJECTED" | "TRANSIENT_INFRASTRUCTURE_FAILURE" => {
            (ErrorCode::Network, gm_core::http::OUT_OF_REACH)
        }
        _ => (ErrorCode::ExternalToolFailed, "`sf help` describes the commands"),
    };
    GmError::new(code, format!("SmolForge could not {what}"))
        .cause(message)
        .target(D.id)
        .hint(hint)
}

async fn sf(ctx: &Ctx, what: &str, args: &[&str]) -> Result<Value> {
    let (command, rest) = args.split_at(2.min(args.len()));
    let out = tool_cmd(ctx, &D)?
        .args(command)
        .args(["--json", BASE])
        .args(rest)
        .output()
        .await?;
    if !out.ok() {
        return Err(failure(what, &out));
    }
    tool_json(&D, &out)
}

async fn username(ctx: &Ctx) -> Result<String> {
    // Unlike `sf auth status`, this does not look at the repository in the current directory.
    let v = sf(ctx, "read its login state", &["whoami"]).await?;
    text(&v["user"], "username")
        .ok_or_else(|| GmError::new(ErrorCode::ExternalToolFailed, "sf did not name the account").target(D.id))
}

#[async_trait]
impl Provider for SmolForge {
    fn descriptor(&self) -> &'static Descriptor {
        &D
    }

    fn shared_jobs(&self) -> &'static [&'static str] {
        &[".forge/workflows", ".github/workflows"]
    }

    fn git_config(&self, _ctx: &Ctx) -> Vec<(String, String)> {
        let Some(sf) = which("sf") else { return vec![] };
        let sf = sf.to_string_lossy().replace('\'', r"'\''");
        let key = |k: &str| format!("credential.{SITE}.{k}");
        vec![
            // The empty value clears other helpers. They would get a copy of the credential.
            (key("helper"), String::new()),
            (key("helper"), format!("!'{sf}' auth git-credential-helper {BASE}")),
            (key("useHttpPath"), "true".into()),
        ]
    }

    async fn auth_status(&self, ctx: &Ctx) -> Result<AuthStatus> {
        let account = match username(ctx).await {
            Ok(name) => Some(name),
            Err(e) if e.code == ErrorCode::AuthRequired => None,
            Err(e) => return Err(e),
        };
        Ok(AuthStatus {
            authenticated: account.is_some(),
            detail: account.is_none().then(|| "sf has no valid session".into()),
            account,
            managed_by: "sf".into(),
        })
    }

    fn check_login(&self, _ctx: &Ctx, with_token: bool) -> Result<()> {
        if with_token {
            return Err(
                GmError::new(ErrorCode::Usage, "SmolForge does not use a token through gm")
                    .hint("run `gm auth login smolforge` without --token-stdin; it starts `sf auth login`"),
            );
        }
        Ok(())
    }

    fn check_address(&self, url: &RemoteUrl) -> Result<()> {
        if url.scheme != "https" || url.as_str().trim_end_matches('/').ends_with(".git") {
            return Ok(());
        }
        Err(GmError::new(
            ErrorCode::InvalidUrl,
            "the address has to end in `.git`, or `sf` gives Git no credential",
        )
        .target(url.display())
        .hint(format!("use {SITE}/{}.git", url.path)))
    }

    async fn login(&self, ctx: &Ctx, token: Option<Secret>) -> Result<LoginOutcome> {
        self.check_login(ctx, token.is_some())?;
        Ok(LoginOutcome::RunInteractive(
            tool_cmd(ctx, &D)?.args(["auth", "login", BASE]),
        ))
    }

    async fn logout(&self, ctx: &Ctx) -> Result<String> {
        sf(ctx, "log out", &["auth", "logout"]).await?;
        // Older versions of gm kept a token of their own and wrote down its account.
        let old = ctx.config.providers.get(D.id).is_some_and(|p| p.account.is_some());
        if old && ctx.secrets.delete(&token_key(D.id, &ctx.account(D.id)))? {
            return Ok("sf ended its session. gm also removed the token that an older version had stored; revoke it on the website.".into());
        }
        Ok("sf ended its session and revoked its Git credentials.".into())
    }

    async fn identities(&self, ctx: &Ctx) -> Result<Vec<Identity>> {
        Ok(vec![crate::identity(username(ctx).await?, None, true)])
    }

    fn check_create(&self, r: &CreateRepo) -> Result<()> {
        check_repo_name(&r.name)?;
        if r.visibility == Visibility::Unknown {
            return Err(GmError::new(ErrorCode::Usage, "choose a visibility"));
        }
        Ok(())
    }

    async fn create_repo(&self, ctx: &Ctx, r: &CreateRepo) -> Result<RepoInfo> {
        self.check_create(r)?;
        let (owner, name) = check_repo_name(&r.name)?;
        if let Some(o) = owner {
            let me = username(ctx).await?;
            if o != me {
                return Err(GmError::new(
                    ErrorCode::Unsupported,
                    format!("sf creates repositories only in the own account, which is {me}"),
                )
                .target(&r.name)
                .hint("create it on the website, then use its address"));
            }
        }
        let kind = format!("--visibility={}", r.visibility.as_str());
        let about = r.description.as_ref().map(|d| format!("--description={d}"));
        let mut args = vec!["repo", "create", &kind];
        args.extend(about.as_deref());
        args.extend(["--", name]);
        // The answer names only the ID of the owner.
        let me = username(ctx).await?;
        let made = owned(&sf(ctx, "create the repository", &args).await?["repository"], &me);
        if made.name.is_empty() {
            return Err(GmError::new(
                ErrorCode::ExternalToolFailed,
                "sf reported success, but did not name the new repository",
            )
            .target(&r.name)
            .hint("look at `sf repo list` before you try again"));
        }
        Ok(made)
    }

    async fn list_repos(&self, ctx: &Ctx, limit: usize) -> Result<Vec<RepoInfo>> {
        let v = sf(ctx, "list repositories", &["repo", "list"]).await?;
        let all = v["repositories"].as_array().ok_or_else(|| crate::unknown_format(&D))?;
        let me = username(ctx).await?;
        let mut found = vec![];
        for r in all.iter().take(limit) {
            let mut one = owned(r, &me);
            if one.name.is_empty() {
                one.name = text(r, "name").ok_or_else(|| crate::unknown_format(&D))?;
            }
            found.push(one);
        }
        Ok(found)
    }

    async fn repo_info(&self, ctx: &Ctx, name: &str) -> Result<RepoInfo> {
        if check_repo_name(name)?.0.is_none() {
            return Err(GmError::new(ErrorCode::Usage, "use OWNER/NAME").target(name));
        }
        let v = sf(ctx, "read the repository", &["repo", "get", "--", name]).await?;
        let found = info(&v["repository"]);
        if found.name.is_empty() {
            return Err(crate::unknown_format(&D));
        }
        Ok(found)
    }
}
