use crate::*;
use async_trait::async_trait;
use gm_core::http::{Api, Auth, segment};
use serde_json::Value;

pub struct Twigpine;

const NODE: &str = "https://node.twigpine.com";

static D: Descriptor = Descriptor {
    id: "twigpine",
    name: "Twigpine (formerly Gitlawb)",
    kind: Kind::Decentralized,
    maturity: Maturity::Experimental,
    evidence: Evidence::ToolRun,
    default_enabled: false,
    public_only: false,
    permanent: false,
    hosts: &[],
    schemes: &["twigpine", "gitlawb"],
    homepage: "https://twigpine.com",
    tools: &[
        Tool::new("twigpine", "npm install -g @twigpine/cli").version(&["--version"], "0.10.0", "0.10.1"),
        Tool::new("git-remote-twigpine", "installed together with twigpine").version(
            &["--version"],
            "0.10.0",
            "0.10.1",
        ),
    ],
    token: None,
    limits: limits("depends on the node"),
    features: |c| match c {
        Capability::AuthStatus
        | Capability::Identities
        | Capability::IdentityCreate
        | Capability::IdentityExport
        | Capability::IdentityImport => Feature::TOOL,
        Capability::Login => Feature::MOCK.note("registers your identity at the node"),
        Capability::RepoList | Capability::RepoInfo | Capability::Visibility => Feature::MOCK,
        Capability::RepoCreate
        | Capability::Clone
        | Capability::Fetch
        | Capability::Push
        | Capability::ForcePush
        | Capability::BranchCreate
        | Capability::BranchDelete
        | Capability::Tags
        | Capability::Restore => Feature::MOCK,
        Capability::PrivateRepos => Feature::MOCK.note("the operator of the node can read the data"),
        Capability::Logout => KEY_IS_ACCOUNT,
        Capability::Lfs => NO_LFS,
    },
    notes: &[
        "Addresses with gitlawb:// need the old program git-remote-gitlawb; twigpine:// with the same path names the same repository.",
        "providers.twigpine.endpoint selects the node for gm, the twigpine CLI and its Git helper; without it gm uses TWIGPINE_NODE or https://node.twigpine.com.",
        "A node on this computer does not count as a backup.",
        "The identity is one unencrypted key file (~/.twigpine/identity.pem). Back it up; it cannot be recovered.",
    ],
};

fn node(ctx: &Ctx) -> String {
    let own = std::env::var("TWIGPINE_NODE").ok().filter(|v| !v.is_empty());
    ctx.endpoint(D.id, own.as_deref().unwrap_or(NODE))
}

/// The CLI and the Git helper have different defaults, so both always get the same node.
fn cli(ctx: &Ctx) -> Result<Cmd> {
    Ok(tool_cmd(ctx, &D)?.env("TWIGPINE_NODE", node(ctx)))
}

fn info(v: &Value) -> RepoInfo {
    let text = |k: &str| v[k].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
    let name = text("name").unwrap_or_default();
    let owner = text("owner_did").unwrap_or_default();
    let mut r = repo(
        format!("{owner}/{name}"),
        Some(format!("twigpine://{owner}/{name}")),
        match v["is_public"].as_bool() {
            Some(true) => Visibility::Public,
            Some(false) => Visibility::Private,
            None => Visibility::Unknown,
        },
    );
    r.default_branch = text("default_branch");
    r
}

/// The private ones in what `twigpine repo list` prints: a name, `public` or `private`, a date and
/// a description in each line.
fn private_names(list: &str) -> impl Iterator<Item = &str> {
    list.lines().filter_map(|l| {
        let mut words = l.strip_prefix("  ")?.split_whitespace();
        let name = words.next()?;
        (words.next()? == "private" && check_repo_name(name).is_ok()).then_some(name)
    })
}

fn private_repo(owner: &str, name: &str, branch: Option<&str>) -> RepoInfo {
    let mut r = repo(
        format!("{owner}/{name}"),
        Some(format!("twigpine://{owner}/{name}")),
        Visibility::Private,
    );
    r.default_branch = branch.map(Into::into);
    r
}

impl Twigpine {
    async fn me(&self, ctx: &Ctx) -> Result<String> {
        self.identities(ctx)
            .await?
            .into_iter()
            .next()
            .map(|i| i.id)
            .ok_or_else(|| {
                GmError::new(ErrorCode::AuthRequired, "there is no Twigpine identity")
                    .hint("run `gm account create twigpine`")
            })
    }

    async fn repos(&self, ctx: &Ctx, path: &str) -> Result<Value> {
        let mut api = Api::new(&node(ctx), Auth::None)?;
        api.cooldown = Some(gm_core::cooldown::Cooldown::new(ctx, &D));
        Ok(api.get(path).await?.body)
    }
}

/// The node knows owners by the last part of the DID.
fn short(did: &str) -> &str {
    did.rsplit(':').next().unwrap_or(did)
}

fn on_this_computer(node: &str) -> bool {
    let host = node.split_once("://").map_or(node, |(_, h)| h);
    let host = host.split('/').next().unwrap_or("");
    host.starts_with("127.") || host.starts_with("[::1]") || host.split(':').next() == Some("localhost")
}

#[async_trait]
impl Provider for Twigpine {
    fn descriptor(&self) -> &'static Descriptor {
        &D
    }

    fn environment(&self, ctx: &Ctx) -> Vec<(String, String)> {
        vec![("TWIGPINE_NODE".into(), node(ctx))]
    }

    async fn auth_status(&self, ctx: &Ctx) -> Result<AuthStatus> {
        Ok(key_status(&D, &self.identities(ctx).await?))
    }

    async fn login(&self, ctx: &Ctx, token: Option<Secret>) -> Result<LoginOutcome> {
        refuse_token(&D, token.as_ref())?;
        let me = self.me(ctx).await?;
        done(&D, "register at the node", cli(ctx)?.arg("register")).await?;
        Ok(LoginOutcome::Done(AuthStatus {
            authenticated: true,
            account: Some(me),
            managed_by: "twigpine".into(),
            detail: Some(format!("registered at {}", node(ctx))),
        }))
    }

    async fn identities(&self, ctx: &Ctx) -> Result<Vec<Identity>> {
        // `whoami` would ask the node.
        let out = cli(ctx)?.args(["identity", "show"]).output().await?;
        if !out.ok() {
            let e = tool_error(&D, "read the identity", &out);
            return match e.code {
                ErrorCode::AuthRequired | ErrorCode::NotFound => Ok(vec![]),
                _ => Err(e),
            };
        }
        Ok(out
            .text()
            .split_whitespace()
            .find(|w| w.starts_with("did:"))
            .map(|d| identity(d, None, true))
            .into_iter()
            .collect())
    }

    fn account_help(&self) -> Option<&'static str> {
        Some(
            "run `gm account create twigpine`, or `gm account import twigpine --from <file>` for an existing one, and then `gm auth login twigpine`, which registers it at the node",
        )
    }

    async fn check_identity(&self, ctx: &Ctx, _new: &NewIdentity, from: Option<&Path>) -> Result<()> {
        refuse_second(&D, &self.identities(ctx).await?)?;
        from.map_or(Ok(()), |from| {
            key_file(from, "an identity backup of twigpine", |c| {
                serde_json::from_slice::<serde_json::Value>(c).is_ok_and(|v| v["identity_pem"].is_string())
            })
        })
    }

    async fn create_identity(&self, ctx: &Ctx, new: &NewIdentity) -> Result<LoginOutcome> {
        self.check_identity(ctx, new, None).await?;
        done(&D, "create the identity", cli(ctx)?.args(["identity", "new"])).await?;
        Ok(LoginOutcome::Done(self.auth_status(ctx).await?))
    }

    async fn import_identity(&self, ctx: &Ctx, from: &Path, new: &NewIdentity) -> Result<LoginOutcome> {
        self.check_identity(ctx, new, Some(from)).await?;
        let cmd = cli(ctx)?.args(["identity", "restore"]).arg(from);
        done(&D, "import the identity", cmd).await?;
        Ok(LoginOutcome::Done(self.auth_status(ctx).await?))
    }

    async fn export_identity(&self, ctx: &Ctx, to: &Path, _phrase: Option<&Secret>) -> Result<()> {
        let cmd = cli(ctx)?.args(["identity", "backup", "--out"]).arg(to);
        done(&D, "export the identity", cmd).await?;
        Ok(())
    }

    fn check_create(&self, r: &CreateRepo) -> Result<()> {
        check_repo_name(&r.name)?;
        is_private(&D, r).map(drop)
    }

    async fn create_repo(&self, ctx: &Ctx, r: &CreateRepo) -> Result<RepoInfo> {
        self.check_create(r)?;
        let (_, name) = check_repo_name(&r.name)?;
        let me = self.me(ctx).await?;
        let mut cmd = cli(ctx)?.args(["repo", "create", name]);
        if let Some(text) = &r.description {
            cmd = cmd.args(["--description", text]);
        }
        if is_private(&D, r)? {
            cmd = cmd.arg("--private");
        }
        done(&D, "create the repository", cmd).await?;
        Ok(repo(&r.name, Some(format!("twigpine://{me}/{name}")), r.visibility))
    }

    async fn list_repos(&self, ctx: &Ctx, limit: usize) -> Result<Vec<RepoInfo>> {
        let me = self.me(ctx).await?;
        let body = self
            .repos(ctx, &format!("/api/v1/repos?owner={}", segment(short(&me))))
            .await?;
        let list = body.as_array().or_else(|| body["repos"].as_array());
        let mut all: Vec<RepoInfo> = list.ok_or_else(|| unknown_format(&D))?.iter().map(info).collect();
        // The node tells strangers nothing about private repositories. The CLI signs its question.
        let out = done(&D, "list the repositories", cli(ctx)?.args(["repo", "list"])).await?;
        for name in private_names(&out.text()) {
            all.push(private_repo(&me, name, None));
        }
        all.truncate(limit);
        Ok(all)
    }

    async fn repo_info(&self, ctx: &Ctx, name: &str) -> Result<RepoInfo> {
        let name = name.trim_start_matches("twigpine://").trim_start_matches("gitlawb://");
        let (owner, short_name) = match name.rsplit_once('/') {
            Some((o, n)) => (o.to_owned(), n),
            None => (self.me(ctx).await?, name),
        };
        check_repo_name(short_name)?;
        let path = format!("/api/v1/repos/{}/{}", segment(short(&owner)), segment(short_name));
        let body = match self.repos(ctx, &path).await {
            Err(e)
                if e.code == ErrorCode::NotFound && self.me(ctx).await.is_ok_and(|me| short(&me) == short(&owner)) =>
            {
                let me = self.me(ctx).await?;
                let out = cli(ctx)?.args(["repo", "info", short_name]).output().await?;
                let text = out.text();
                let field = |k: &str| text.lines().find_map(|l| l.trim().strip_prefix(k)).map(str::trim);
                return match (out.ok(), field("Public:")) {
                    (true, Some("false")) => Ok(private_repo(&me, short_name, field("Branch:"))),
                    _ => Err(e),
                };
            }
            other => other?,
        };
        Ok(info(if body["repo"].is_object() { &body["repo"] } else { &body }))
    }

    fn repo_name(&self, url: &RemoteUrl) -> String {
        url.as_str().to_owned()
    }

    async fn replication(&self, ctx: &Ctx, _url: &RemoteUrl, _announce: bool) -> Result<Replication> {
        let at = node(ctx);
        Ok(if on_this_computer(&at) {
            Replication::new(CopyState::LocalOnly, format!("the node {at} runs on this computer"))
        } else {
            Replication::new(
                CopyState::Sent,
                format!("{at} has the commits; nobody says whether other nodes do"),
            )
            .copies(1)
        })
    }

    async fn read_back(&self, ctx: &Ctx, _url: &RemoteUrl, _work: &Path) -> Result<ReadBack> {
        let at = node(ctx);
        Ok(if on_this_computer(&at) {
            ReadBack::Impossible(format!("the node {at} runs on this computer"))
        } else {
            ReadBack::Restore(vec![])
        })
    }

    async fn diagnose(&self, ctx: &Ctx, online: bool) -> Result<Vec<Step>> {
        let at = node(ctx);
        if !online {
            return Ok(vec![Step::ok("node", at)]);
        }
        let Ok(me) = self.me(ctx).await else {
            return Ok(vec![]);
        };
        let out = cli(ctx)?.args(["whoami", "--json"]).output().await?;
        if !out.ok() {
            return Ok(vec![Step::todo(
                "node",
                format!("{at} does not answer"),
                "check providers.twigpine.endpoint",
            )]);
        }
        Ok(vec![if tool_json(&D, &out)?["registered"] == true {
            Step::ok("node", format!("{me} is registered at {at}"))
        } else {
            Step::todo(
                "node",
                format!("the identity is not registered at {at}"),
                "run `gm auth login twigpine`",
            )
        }])
    }
}
