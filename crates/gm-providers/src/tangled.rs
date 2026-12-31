use crate::*;
use async_trait::async_trait;
use gm_core::exec::which;
use gm_core::http::{Api, Auth, segment};
use serde_json::Value;

pub struct Tangled;

const RESOLVER: &str = "https://public.api.bsky.app";
const DIRECTORY: &str = "https://plc.directory";
/// Tangled's own knots, the servers that really have the repositories. tangled.org sends Git there.
const KNOTS: &str = ".tangled.sh";
/// A repository has a DID of its own, and a record with its name tells the DID. Records of the
/// older kind are still there for repositories from before the change.
const RECORDS: [&str; 2] = ["org.tangled.repo.declaration", "sh.tangled.repo"];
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
    features: |c| {
        match c {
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
        Capability::PrivateRepos => Feature::MOCK.note(
            "their address names the knot, because tangled.org does not show them even to their owner; the guarantee depends on the knot",
        ),
        Capability::Lfs => Feature::MOCK
            .note("knots have an LFS server, tangled.org only forwards Git: use the address of the knot or SSH"),
    }
    },
    notes: &[
        "Repository metadata is published on the AT Protocol network, also the names of private repositories.",
        "Git gets its credential for Tangled's own knots from `tangled`, only while gm runs Git. For another knot, run `tangled auth setup-git` in the checkout.",
    ],
};

fn api(ctx: &Ctx, base: &str) -> Result<Api> {
    let mut api = Api::new(base, Auth::None)?;
    api.cooldown = Some(gm_core::cooldown::Cooldown::new(ctx, &D));
    Ok(api)
}

/// The host without its port.
fn host(url: &RemoteUrl) -> &str {
    let web = matches!(url.scheme.as_str(), "https" | "ssh");
    let host = url.host.as_deref().filter(|_| web).unwrap_or("");
    host.split(':').next().unwrap_or(host)
}

fn is_knot(url: &RemoteUrl) -> bool {
    host(url).ends_with(KNOTS)
}

/// The address of a service in the public document of an account or a repository.
async fn service(ctx: &Ctx, did: &str, kind: &str) -> Result<String> {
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
        .find(|s| s["id"].as_str().is_some_and(|i| i.ends_with(kind)))
        .and_then(|s| s["serviceEndpoint"].as_str())
        .map(Into::into)
        .ok_or_else(|| GmError::new(ErrorCode::NotFound, "its public document names no server").target(did))
}

/// The address of a repository on its knot. There the owner can also read a private one.
async fn on_knot(ctx: &Ctx, did: &str) -> Result<RemoteUrl> {
    let server = service(ctx, did, "#tangled_knot").await?;
    let host = server
        .strip_prefix("https://")
        .and_then(|s| s.split('/').next())
        .ok_or_else(|| unknown_format(&D))?;
    RemoteUrl::parse(&format!("https://{host}/{did}"), &[])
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

struct Record {
    name: String,
    /// The repository's own DID.
    did: Option<String>,
}

impl Record {
    fn read(r: &Value) -> Self {
        let key = r["uri"].as_str().and_then(|u| u.rsplit('/').next()).unwrap_or("");
        let v = &r["value"];
        Self {
            name: v["name"].as_str().filter(|n| !n.is_empty()).unwrap_or(key).into(),
            did: v["repo"].as_str().or(v["repoDid"].as_str()).map(Into::into),
        }
    }
    fn info(&self, owner: &str) -> RepoInfo {
        let web = format!("https://tangled.org/{owner}/{}", self.name);
        let mut info = repo(format!("{owner}/{}", self.name), Some(web.clone()), Visibility::Unknown);
        info.web_url = Some(web);
        info
    }
}

async fn records(ctx: &Ctx, owner: &str, limit: usize) -> Result<Vec<Record>> {
    let did = did_of(ctx, owner).await?;
    let server = api(ctx, &service(ctx, &did, "#atproto_pds").await?)?;
    let mut out: Vec<Record> = vec![];
    for kind in RECORDS {
        let mut cursor = String::new();
        while out.len() < limit {
            let path = format!(
                "/xrpc/com.atproto.repo.listRecords?repo={}&collection={kind}&limit=100{cursor}",
                segment(&did)
            );
            let body = server.get(&path).await?.body;
            let some = body["records"].as_array().ok_or_else(|| unknown_format(&D))?;
            for r in some.iter().map(Record::read) {
                if !out.iter().any(|o| o.name == r.name) {
                    out.push(r);
                }
            }
            match body["cursor"].as_str().filter(|_| !some.is_empty()) {
                Some(c) => cursor = format!("&cursor={}", segment(c)),
                None => break,
            }
        }
    }
    out.truncate(limit);
    Ok(out)
}

impl Tangled {
    /// The account whose repositories are meant when nobody is named.
    async fn me(&self, ctx: &Ctx) -> Result<String> {
        let ids = self.identities(ctx).await?;
        match ids.iter().find(|i| i.active).or(ids.first()) {
            Some(i) => Ok(i.id.clone()),
            // The records are public, so a handle is enough.
            None => match ctx.account(D.id).as_str() {
                "default" => Err(GmError::new(ErrorCode::AuthRequired, "not logged in to Tangled")
                    .hint("run `gm auth login tangled --account <handle>`")),
                a => Ok(a.into()),
            },
        }
    }
}

#[async_trait]
impl Provider for Tangled {
    fn descriptor(&self) -> &'static Descriptor {
        &D
    }

    fn auth_is_local(&self) -> bool {
        false
    }

    fn matches(&self, url: &RemoteUrl) -> bool {
        is_knot(url) || D.hosts.contains(&host(url))
    }

    fn git_config(&self, _ctx: &Ctx) -> Vec<(String, String)> {
        let Some(tool) = which("tangled") else { return vec![] };
        let tool = tool.to_string_lossy().replace('\'', r"'\''");
        // `tangled auth setup-git` writes the same for one knot into one checkout.
        let key = format!("credential.https://*{KNOTS}.helper");
        vec![
            // The empty value clears other helpers. They would get a copy of the credential.
            (key.clone(), String::new()),
            (key, format!("!'{tool}' git credential")),
        ]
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
        let me = self.me(ctx).await?;
        let mut info = repo(format!("{me}/{name}"), v["url"].as_str().map(Into::into), r.visibility);
        info.web_url.clone_from(&info.clone_url);
        if r.visibility == Visibility::Private {
            let all = records(ctx, &me, usize::MAX).await?;
            let did = all.iter().find(|x| x.name == name).and_then(|x| x.did.as_deref());
            let did = did.ok_or_else(|| {
                GmError::new(ErrorCode::NotFound, "the new repository has no public record yet")
                    .target(&info.name)
                    .hint("wait a minute, then run the command again")
            })?;
            info.clone_url = Some(on_knot(ctx, did).await?.as_str().into());
        }
        Ok(info)
    }

    async fn list_repos(&self, ctx: &Ctx, limit: usize) -> Result<Vec<RepoInfo>> {
        let owner = self.me(ctx).await?;
        let all = records(ctx, &owner, limit).await?;
        Ok(all.iter().map(|r| r.info(&owner)).collect())
    }

    async fn repo_info(&self, ctx: &Ctx, name: &str) -> Result<RepoInfo> {
        let name = name.trim_start_matches('@');
        // The address on a knot has the DID of the repository, and no owner.
        let of_repo = (name.starts_with("did:") && !name.contains('/')).then_some(name);
        let (owner, short) = match (of_repo, name.split_once('/')) {
            (Some(_), _) => (self.me(ctx).await?, ""),
            // A DID has colons, which other names must not have.
            (None, Some((o, n))) => {
                check_repo_name(n)?;
                check_repo_name(&o.replace(':', "-"))?;
                (o.to_owned(), n)
            }
            (None, None) => return Err(GmError::new(ErrorCode::Usage, "use OWNER/NAME").target(name)),
        };
        let all = records(ctx, &owner, usize::MAX).await?;
        let found = all
            .iter()
            .find(|r| of_repo.map_or(r.name == short, |d| r.did.as_deref() == Some(d)));
        let mut info = match (found, of_repo) {
            (Some(r), _) => r.info(&owner),
            // Somebody else's: only the knot is known.
            (None, Some(did)) => repo(did, None, Visibility::Unknown),
            (None, None) => return Err(no_such_repo(&D, name)),
        };
        let site = info
            .clone_url
            .as_deref()
            .map(|u| RemoteUrl::parse(u, &[]))
            .transpose()?;
        let seen = match site {
            Some(u) => git_info(ctx, &D, &u).await,
            None => Err(no_such_repo(&D, name)),
        };
        let seen = match (seen, found.and_then(|r| r.did.as_deref()).or(of_repo)) {
            (Err(e), Some(did)) if e.code == ErrorCode::NotFound => {
                let mut there = git_info(ctx, &D, &on_knot(ctx, did).await?).await?;
                // The knot answers the owner, a stranger gets nothing there, and tangled.org said
                // that it has no such repository.
                if found.is_some() && there.visibility == Visibility::Unknown {
                    there.visibility = Visibility::Private;
                }
                info.clone_url = there.clone_url.take();
                there
            }
            (seen, _) => seen?,
        };
        info.visibility = seen.visibility;
        info.default_branch = seen.default_branch;
        Ok(info)
    }

    async fn visibility(&self, ctx: &Ctx, url: &RemoteUrl) -> Result<Visibility> {
        if is_knot(url) {
            return match anonymous_visibility(ctx, url).await? {
                Visibility::Unknown => match self.repo_info(ctx, &self.repo_name(url)).await {
                    Err(e) if matches!(e.code, ErrorCode::NotFound | ErrorCode::AuthRequired) => {
                        Ok(Visibility::Unknown)
                    }
                    other => Ok(other?.visibility),
                },
                known => Ok(known),
            };
        }
        let https = RemoteUrl::parse(&format!("https://tangled.org/{}", url.path), &[])?;
        anonymous_visibility(ctx, &https).await
    }
}
