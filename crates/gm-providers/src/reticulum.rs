use crate::*;
use async_trait::async_trait;

pub struct Reticulum;

static D: Descriptor = Descriptor {
    id: "reticulum",
    name: "Reticulum Git",
    kind: Kind::Decentralized,
    maturity: Maturity::Experimental,
    evidence: Evidence::LocalRoundTrip,
    default_enabled: false,
    public_only: false,
    permanent: false,
    hosts: &[],
    schemes: &["rns"],
    homepage: "https://reticulum.network",
    tools: &[
        Tool::new("rngit", "pipx install rns").version(&["--version"], "1.6.0", "1.6.2"),
        Tool::new("git-remote-rns", "installed together with rngit").version(&[], "", "1.6.2"),
    ],
    token: None,
    limits: limits("depends on the node; radio links can be very slow"),
    features: |c| match c {
        Capability::AuthStatus
        | Capability::Identities
        | Capability::IdentityCreate
        | Capability::IdentityExport
        | Capability::IdentityImport
        | Capability::RepoCreate
        | Capability::RepoInfo
        | Capability::Clone
        | Capability::Fetch
        | Capability::Push
        | Capability::ForcePush
        | Capability::BranchCreate
        | Capability::BranchDelete
        | Capability::Tags
        | Capability::Restore => Feature::TOOL,
        Capability::PrivateRepos => Feature::TOOL.note("the operator of the node decides who may read"),
        Capability::Visibility => Feature::TOOL
            .note("the node does not say who may read, so gm reports `unknown`; declare it with --visibility"),
        Capability::Login => {
            Feature::impossible("there is no session: a key is the account; use `gm account create reticulum`")
        }
        Capability::Logout => KEY_IS_ACCOUNT,
        Capability::RepoList => Feature::impossible(
            "the protocol of rngit 1.6.2 has no request that lists repositories; the operator sees them in the node's directory",
        ),
        Capability::Lfs => NO_LFS,
    },
    notes: &[
        "URL: rns://<node>/<group>/<name>.",
        "Needs a node that stays online, so it is not a backup by itself.",
    ],
};

/// The key with which the Git helper signs its requests.
fn key_file() -> Result<PathBuf> {
    let dir = match std::env::var_os("RNGIT_CONFIG").filter(|v| !v.is_empty()) {
        Some(d) => PathBuf::from(d),
        None => home()?.join(".rngit"),
    };
    Ok(dir.join("client_identity"))
}

#[async_trait]
impl Provider for Reticulum {
    fn descriptor(&self) -> &'static Descriptor {
        &D
    }

    async fn auth_status(&self, ctx: &Ctx) -> Result<AuthStatus> {
        Ok(key_status(&D, &self.identities(ctx).await?))
    }

    async fn identities(&self, ctx: &Ctx) -> Result<Vec<Identity>> {
        // The question itself would create a key.
        if !key_file()?.exists() {
            return Ok(vec![]);
        }
        let cmd = tool_cmd(ctx, &D)?.arg("--print-identity");
        let out = done(&D, "read the identity", cmd).await?.text();
        // The last word that looks like a hash, with or without brackets.
        let id = out
            .split(|c: char| !c.is_ascii_hexdigit())
            .rfind(|w| w.len() == 32)
            .ok_or_else(|| unknown_format(&D))?;
        Ok(vec![identity(id, None, true)])
    }

    async fn create_identity(&self, ctx: &Ctx, _new: &NewIdentity) -> Result<LoginOutcome> {
        refuse_second(&D, &self.identities(ctx).await?)?;
        let cmd = tool_cmd(ctx, &D)?.arg("--print-identity");
        done(&D, "create the identity", cmd).await?;
        Ok(LoginOutcome::Done(self.auth_status(ctx).await?))
    }

    async fn import_identity(&self, ctx: &Ctx, from: &Path, _new: &NewIdentity) -> Result<LoginOutcome> {
        refuse_second(&D, &self.identities(ctx).await?)?;
        let key = std::fs::read(from)?;
        if key.len() != 64 {
            return Err(
                GmError::new(ErrorCode::Usage, "this is not a Reticulum identity of 64 bytes")
                    .target(from.display().to_string()),
            );
        }
        let to = key_file()?;
        if let Some(dir) = to.parent() {
            std::fs::create_dir_all(dir)?;
        }
        write_secret(&to, &key)?;
        Ok(LoginOutcome::Done(self.auth_status(ctx).await?))
    }

    async fn export_identity(&self, _ctx: &Ctx, to: &Path, _phrase: Option<&Secret>) -> Result<()> {
        let key = std::fs::read(key_file()?)
            .map_err(|e| GmError::new(ErrorCode::AuthRequired, "no Reticulum identity was found").cause(e))?;
        write_secret(to, &key)
    }

    async fn create_repo(&self, ctx: &Ctx, r: &CreateRepo) -> Result<RepoInfo> {
        let path = r.name.trim_start_matches("rns://");
        check_repo_name(path)?;
        if path.split('/').count() != 3 {
            return Err(GmError::new(ErrorCode::Usage, "use NODE/GROUP/NAME").target(&r.name));
        }
        let url = format!("rns://{path}");
        done(&D, "create the repository", tool_cmd(ctx, &D)?.args(["create", &url])).await?;
        Ok(repo(&r.name, Some(url), Visibility::Unknown))
    }

    async fn repo_info(&self, ctx: &Ctx, name: &str) -> Result<RepoInfo> {
        let path = name.trim_start_matches("rns://");
        check_repo_name(path)?;
        git_info(ctx, &D, &RemoteUrl::parse(&format!("rns://{path}"), &[])?).await
    }

    async fn visibility(&self, _ctx: &Ctx, _url: &RemoteUrl) -> Result<Visibility> {
        Ok(Visibility::Unknown)
    }

    fn repo_name(&self, url: &RemoteUrl) -> String {
        url.as_str().to_owned()
    }
}
