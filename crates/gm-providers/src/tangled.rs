use crate::*;
use async_trait::async_trait;
use gm_core::http::{Api, Auth, segment};
use serde_json::Value;

pub struct Tangled;

const RESOLVER: &str = "https://public.api.bsky.app";
const DIRECTORY: &str = "https://plc.directory";
const ACCOUNT: Feature =
    Feature::impossible("the identity is an account at your PDS (AT Protocol); create, move and recover it there");

static D: Descriptor = Descriptor {
    id: "tangled",
    name: "Tangled",
    kind: Kind::Decentralized,
    maturity: Maturity::Experimental,
    evidence: Evidence::ToolRun,
    default_enabled: false,
    public_only: false,
    permanent: false,
    hosts: &["tangled.org", "tangled.sh"],
    schemes: &[],
    homepage: "https://tangled.org",
    tools: &[
        Tool::new("tangled", "the official program from https://cli.tangled.org/install").version(
            &["--version"],
            "0.1.0",
            "0.1.0",
        ),
    ],
    token: None,
    limits: limits("depends on the knot that hosts the repository"),
    features: |c| match c {
        Capability::RepoList | Capability::Visibility | Capability::Clone | Capability::Fetch => Feature::SERVICE,
        Capability::RepoInfo => Feature::SERVICE,
        Capability::AuthStatus
        | Capability::Identities
        | Capability::Logout
        | Capability::RepoCreate
        | Capability::Push
        | Capability::ForcePush
        | Capability::BranchCreate
        | Capability::BranchDelete
        | Capability::Tags
        | Capability::Restore => Feature::MOCK,
        Capability::Login => Feature::MOCK.note("starts `tangled auth login`, which opens your browser"),
        Capability::IdentityCreate | Capability::IdentityExport | Capability::IdentityImport => ACCOUNT,
        Capability::PrivateRepos => Feature::MOCK.note("the guarantee depends on the knot"),
        Capability::Lfs => Feature::MOCK
            .note("knots have an LFS server, tangled.org only forwards Git: use the address of the knot or SSH"),
    },
    notes: &[
        "Repository metadata is published on the AT Protocol network.",
        "Run `tangled auth setup-git` in each checkout to push over HTTPS.",
    ],
};

fn api(ctx: &Ctx, base: &str) -> Result<Api> {
    let mut api = Api::new(base, Auth::None)?;
    api.cooldown = Some(gm_core::cooldown::Cooldown::new(ctx, &D));
    Ok(api)
}

/// The address of the server that keeps the account's public records.
async fn pds(ctx: &Ctx, did: &str) -> Result<String> {
    // One endpoint in the settings replaces every public service.
    let own = ctx.endpoint(D.id, "");
    let document = if let Some(host) = did.strip_prefix("did:web:") {
        let base = if own.is_empty() { format!("https://{host}") } else { own };
        api(ctx, &base)?.get("/.well-known/did.json").await?.body
    } else {
        let base = if own.is_empty() { DIRECTORY.into() } else { own };
        api(ctx, &base)?.get(&format!("/{}", segment(did))).await?.body
    };
    document["service"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|s| s["id"].as_str().is_some_and(|i| i.ends_with("#atproto_pds")))
        .and_then(|s| s["serviceEndpoint"].as_str())
        .map(Into::into)
        .ok_or_else(|| GmError::new(ErrorCode::NotFound, "the account names no server").target(did))
}

async fn did_of(ctx: &Ctx, owner: &str) -> Result<String> {
    if owner.starts_with("did:") {
        return Ok(owner.into());
    }
    let base = ctx.endpoint(D.id, RESOLVER);
    let path = format!(
        "/xrpc/com.atproto.identity.resolveHandle?handle={}",
        segment(owner.trim_start_matches('@'))
    );
    let body = api(ctx, &base)?.get(&path).await?.body;
    body["did"]
        .as_str()
        .map(Into::into)
        .ok_or_else(|| GmError::new(ErrorCode::NotFound, "no such account").target(owner))
}

fn record(owner: &str, r: &Value) -> RepoInfo {
    let key = r["uri"].as_str().and_then(|u| u.rsplit('/').next()).unwrap_or("");
    let name = r["value"]["name"].as_str().filter(|n| !n.is_empty()).unwrap_or(key);
    let web = format!("https://tangled.org/{owner}/{name}");
    let mut info = repo(format!("{owner}/{name}"), Some(web.clone()), Visibility::Unknown);
    info.web_url = Some(web);
    info
}

async fn records(ctx: &Ctx, owner: &str, limit: usize) -> Result<Vec<RepoInfo>> {
    let did = did_of(ctx, owner).await?;
    let server = api(ctx, &pds(ctx, &did).await?)?;
    let mut out = vec![];
    let mut cursor = String::new();
    while out.len() < limit {
        let path = format!(
            "/xrpc/com.atproto.repo.listRecords?repo={}&collection=sh.tangled.repo&limit=100{cursor}",
            segment(&did)
        );
        let body = server.get(&path).await?.body;
        let some = body["records"].as_array().ok_or_else(|| unknown_format(&D))?;
        out.extend(some.iter().map(|r| record(owner, r)));
        match body["cursor"].as_str().filter(|_| !some.is_empty()) {
            Some(c) => cursor = format!("&cursor={}", segment(c)),
            None => break,
        }
    }
    out.truncate(limit);
    Ok(out)
}

#[async_trait]
impl Provider for Tangled {
    fn descriptor(&self) -> &'static Descriptor {
        &D
    }

    fn auth_is_local(&self) -> bool {
        false
    }

    async fn auth_status(&self, ctx: &Ctx) -> Result<AuthStatus> {
        let ids = self.identities(ctx).await?;
        let mut s = key_status(&D, &ids);
        if ids.is_empty() {
            s.detail = Some("not logged in; `gm auth login tangled --account <handle>`".into());
        } else if !s.authenticated {
            s.detail = Some("the session has ended; `gm auth login tangled --account <handle>`".into());
        }
        Ok(s)
    }

    fn account_help(&self) -> Option<&'static str> {
        Some("run `gm auth login tangled --account <handle or DID>`, for example --account alice.tngl.sh")
    }

    fn check_login(&self, ctx: &Ctx, _with_token: bool) -> Result<()> {
        // The tool needs the handle and does not ask for it.
        let who = ctx.account(D.id);
        let good = who.starts_with("did:")
            || (who.contains('.')
                && who
                    .split('.')
                    .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')));
        if !good || who.starts_with('-') {
            return Err(GmError::new(ErrorCode::Usage, "Tangled needs your handle or DID")
                .hint("run `gm auth login tangled --account <handle or DID>`; a handle is a domain name such as alice.tngl.sh"));
        }
        Ok(())
    }

    async fn login(&self, ctx: &Ctx, token: Option<Secret>) -> Result<LoginOutcome> {
        refuse_token(&D, token.as_ref())?;
        self.check_login(ctx, false)?;
        let cmd = tool_cmd(ctx, &D)?.args(["auth", "login", "--", &ctx.account(D.id)]);
        Ok(LoginOutcome::RunInteractive(cmd))
    }

    async fn logout(&self, ctx: &Ctx) -> Result<String> {
        done(&D, "log out", tool_cmd(ctx, &D)?.args(["auth", "logout"])).await?;
        Ok("tangled removed the login of its current account.".into())
    }

    async fn identities(&self, ctx: &Ctx) -> Result<Vec<Identity>> {
        let out = tool(ctx, &D, &["auth", "status", "--template", "json"]).await?;
        // It also fails when one of several sessions has ended, after it printed all of them.
        let Ok(all) = tool_json(&D, &out) else {
            let e = tool_error(&D, "read the login state", &out);
            return match e.code {
                ErrorCode::AuthRequired => Ok(vec![]),
                _ => Err(e),
            };
        };
        Ok(all
            .as_array()
            .ok_or_else(|| unknown_format(&D))?
            .iter()
            .filter_map(|a| {
                let valid = a["valid"] == true;
                let state = a["status"].as_str().unwrap_or("unknown");
                Some(identity(
                    a["handle"].as_str()?,
                    a["did"].as_str().map(|d| format!("{d}, session {state}")),
                    a["current"] == true && valid,
                ))
            })
            .collect())
    }

    fn check_create(&self, r: &CreateRepo) -> Result<()> {
        check_repo_name(&r.name)?;
        is_private(&D, r).map(drop)
    }

    async fn replication(&self, _ctx: &Ctx, _url: &RemoteUrl, _announce: bool) -> Result<Replication> {
        // A knot is an ordinary Git server; there is one for each repository.
        Ok(Replication::new(CopyState::Sent, "the knot of the repository shows the commits").copies(1))
    }

    async fn create_repo(&self, ctx: &Ctx, r: &CreateRepo) -> Result<RepoInfo> {
        self.check_create(r)?;
        let (_, name) = check_repo_name(&r.name)?;
        let vis = r.visibility.as_str();
        let mut cmd = tool_cmd(ctx, &D)?.args(["repo", "create", "--visibility", vis, "--template", "json"]);
        if let Some(text) = &r.description {
            // A single dash would mean standard input.
            cmd = cmd.arg(format!("--description={text}"));
        }
        let v = tool_json(&D, &done(&D, "create the repository", cmd.arg(name)).await?)?;
        let mut info = repo(&r.name, v["url"].as_str().map(Into::into), r.visibility);
        info.web_url.clone_from(&info.clone_url);
        Ok(info)
    }

    async fn list_repos(&self, ctx: &Ctx, limit: usize) -> Result<Vec<RepoInfo>> {
        let ids = self.identities(ctx).await?;
        let owner = match ids.iter().find(|i| i.active).or(ids.first()) {
            Some(i) => i.id.clone(),
            // The records are public, so a handle is enough.
            None => match ctx.account(D.id).as_str() {
                "default" => {
                    return Err(GmError::new(ErrorCode::AuthRequired, "not logged in to Tangled")
                        .hint("run `gm auth login tangled --account <handle>`"));
                }
                a => a.into(),
            },
        };
        records(ctx, &owner, limit).await
    }

    async fn repo_info(&self, ctx: &Ctx, name: &str) -> Result<RepoInfo> {
        let name = name.trim_start_matches('@');
        // A DID has colons, which other names must not have.
        let (owner, short) = name
            .split_once('/')
            .ok_or_else(|| GmError::new(ErrorCode::Usage, "use OWNER/NAME").target(name))?;
        check_repo_name(short)?;
        check_repo_name(&owner.replace(':', "-"))?;
        let mut info = records(ctx, owner, usize::MAX)
            .await?
            .into_iter()
            .find(|r| r.name.rsplit('/').next() == Some(short))
            .ok_or_else(|| no_such_repo(&D, name))?;
        if let Some(url) = &info.clone_url {
            let seen = git_info(ctx, &D, &RemoteUrl::parse(url, &[])?).await?;
            info.visibility = seen.visibility;
            info.default_branch = seen.default_branch;
        }
        Ok(info)
    }

    async fn visibility(&self, ctx: &Ctx, url: &RemoteUrl) -> Result<Visibility> {
        let https = RemoteUrl::parse(&format!("https://tangled.org/{}", url.path), &[])?;
        anonymous_visibility(ctx, &https).await
    }
}
