use crate::*;
use async_trait::async_trait;
use gm_core::ipfs::{self, INSTALL};

pub struct Ipfs;

static D: Descriptor = Descriptor {
    id: "ipfs",
    name: "IPFS repository (Git-IPFS-Remote-Bridge layout)",
    kind: Kind::Storage,
    maturity: Maturity::Experimental,
    evidence: Evidence::LocalRoundTrip,
    default_enabled: false,
    public_only: true,
    permanent: true,
    hosts: &[],
    schemes: &["ipfs"],
    homepage: "https://github.com/ElettraSciComp/Git-IPFS-Remote-Bridge",
    tools: &[Tool::new("ipfs", INSTALL).version(&["version"], "0.20.0", "0.43.2")],
    token: None,
    limits: limits("content disappears when nobody pins it"),
    features: |c| match c {
        Capability::Login => {
            Feature::impossible("there is no session: the key of a repository is its write permission")
        }
        Capability::Logout => KEY_IS_ACCOUNT,
        Capability::PrivateRepos => {
            Feature::impossible("everybody who has the address can read content on IPFS, and nobody can withdraw it")
        }
        Capability::BranchDelete | Capability::ForcePush => {
            Feature::TOOL.note("the name shows the new state, but nodes that have the old blocks can keep them")
        }
        _ => Feature::TOOL,
    },
    notes: &[
        "URL: ipfs://<IPNS key>. `gm repo create <name> --provider ipfs --public` makes a key and prints it.",
        "Needs only the `ipfs` program. gm writes the layout of Git-IPFS-Remote-Bridge itself, because the bridge keeps only the refs of its last push.",
        "Others can read the repository while `ipfs daemon` runs here or on a node that pins it. A name has to be republished regularly, which the daemon does.",
        "Whoever has the key can replace the repository: save it with `gm account export ipfs`.",
    ],
};

async fn chosen(ctx: &Ctx) -> Result<ipfs::Key> {
    let keys = ipfs::keys(ctx).await?;
    let name = ctx.account(D.id);
    match keys.iter().find(|k| k.name == name) {
        Some(k) => Ok(k.clone()),
        None if keys.len() == 1 => Ok(keys[0].clone()),
        None if keys.is_empty() => Err(GmError::new(ErrorCode::NotFound, "this node has no repository keys")
            .hint("run `gm repo create <name> --provider ipfs --public`")),
        None => Err(GmError::new(ErrorCode::Usage, "this node has several keys")
            .hint("choose one with `gm account use ipfs <name>`; `gm account list ipfs` shows them")),
    }
}

#[async_trait]
impl Provider for Ipfs {
    fn descriptor(&self) -> &'static Descriptor {
        &D
    }

    fn selects_accounts(&self) -> bool {
        true
    }

    async fn auth_status(&self, ctx: &Ctx) -> Result<AuthStatus> {
        let keys = ipfs::keys(ctx).await?;
        Ok(AuthStatus {
            // A node that answers can make a key for every repository.
            authenticated: true,
            account: None,
            managed_by: "ipfs".into(),
            detail: Some(format!("{} repository key(s)", keys.len())),
        })
    }

    async fn identities(&self, ctx: &Ctx) -> Result<Vec<Identity>> {
        let name = ctx.account(D.id);
        let keys = ipfs::keys(ctx).await?;
        let single = keys.len() == 1;
        Ok(keys
            .into_iter()
            .map(|k| {
                let active = single || k.name == name;
                identity(k.name, Some(k.id), active)
            })
            .collect())
    }

    async fn create_identity(&self, ctx: &Ctx, new: &NewIdentity) -> Result<LoginOutcome> {
        ipfs::create(ctx, need_name(new)?).await?;
        Ok(LoginOutcome::Done(self.auth_status(ctx).await?))
    }

    async fn import_identity(&self, ctx: &Ctx, from: &Path, new: &NewIdentity) -> Result<LoginOutcome> {
        ipfs::import_key(ctx, need_name(new)?, from).await?;
        Ok(LoginOutcome::Done(self.auth_status(ctx).await?))
    }

    async fn export_identity(&self, ctx: &Ctx, to: &Path, _phrase: Option<&Secret>) -> Result<()> {
        ipfs::export_key(ctx, &chosen(ctx).await?.name, to).await
    }

    async fn create_repo(&self, ctx: &Ctx, r: &CreateRepo) -> Result<RepoInfo> {
        let (_, name) = check_repo_name(&r.name)?;
        need_public(&D, r)?;
        let key = ipfs::create(ctx, name).await?;
        Ok(repo(name, Some(format!("ipfs://{}", key.id)), Visibility::Public))
    }

    async fn list_repos(&self, ctx: &Ctx, limit: usize) -> Result<Vec<RepoInfo>> {
        Ok(ipfs::keys(ctx)
            .await?
            .into_iter()
            .take(limit)
            .map(|k| repo(k.name, Some(format!("ipfs://{}", k.id)), Visibility::Public))
            .collect())
    }

    async fn repo_info(&self, ctx: &Ctx, name: &str) -> Result<RepoInfo> {
        let keys = ipfs::keys(ctx).await?;
        let url = match keys.iter().find(|k| k.name == name) {
            Some(k) => format!("ipfs://{}", k.id),
            None => name.to_owned(),
        };
        let url = RemoteUrl::parse(&url, &[])?;
        if url.scheme != ipfs::SCHEME {
            return Err(no_such_repo(&D, name));
        }
        let at = ipfs::Ipfs::new(ctx, &url)?;
        let cid = at.resolve().await?;
        let refs = at.refs(ctx, &cid).await?;
        let mut info = repo(name, Some(url.as_str().into()), Visibility::Public);
        info.default_branch =
            gm_core::stage::default_branch(&refs).map(|b| b.trim_start_matches("refs/heads/").to_owned());
        Ok(info)
    }

    async fn visibility(&self, _ctx: &Ctx, _url: &RemoteUrl) -> Result<Visibility> {
        Ok(Visibility::Public)
    }

    fn repo_name(&self, url: &RemoteUrl) -> String {
        url.as_str().to_owned()
    }

    async fn diagnose(&self, ctx: &Ctx, online: bool) -> Result<Vec<Step>> {
        if !online {
            return Ok(vec![]);
        }
        Ok(vec![match ipfs::peers(ctx).await? {
            Some(n) if n > 0 => Step::ok("daemon", format!("running with {n} peers")),
            Some(_) => Step::note("daemon", "running, but without peers", "check the network connection"),
            None => Step::note(
                "daemon",
                "not running, so repositories stay on this computer",
                "run `ipfs daemon`",
            ),
        }])
    }
}
