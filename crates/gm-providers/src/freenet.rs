use crate::*;
use async_trait::async_trait;

pub struct Freenet;

static D: Descriptor = Descriptor {
    id: "freenet",
    name: "Freenet Git",
    kind: Kind::Decentralized,
    maturity: Maturity::Experimental,
    evidence: Evidence::ServiceRoundTrip,
    default_enabled: false,
    public_only: true,
    permanent: true,
    evicts: true,
    hosts: &[],
    schemes: &["freenet"],
    homepage: "https://freenet.org",
    tools: &[
        Tool::new(
            "freenet-git",
            "cargo install freenet-git (its releases have no finished programs)",
        )
        .version(&["--version"], "0.1.20", "0.1.28"),
        Tool::new("git-remote-freenet", "installed together with freenet-git").version(&[], "", "0.1.28"),
        Tool::new("freenet", "the official program from https://freenet.org/quickstart").version(
            &["--version"],
            "1.0.0",
            "1.0.2",
        ),
    ],
    token: None,
    limits: limits("nodes drop data that nobody requests, so a repository can disappear"),
    features: |c| match c {
        Capability::AuthStatus
        | Capability::Identities
        | Capability::IdentityCreate
        | Capability::IdentityExport
        | Capability::IdentityImport => Feature::TOOL,
        Capability::RepoCreate
        | Capability::RepoList
        | Capability::RepoInfo
        | Capability::Visibility
        | Capability::Clone
        | Capability::Fetch
        | Capability::Push
        | Capability::BranchCreate
        | Capability::Tags
        | Capability::Restore => Feature::SERVICE,
        // Nobody can take anything back from a permanent network, so this was not tried there.
        Capability::ForcePush => Feature::TOOL,
        Capability::BranchDelete => Feature::impossible(
            "git-remote-freenet 0.1.28 refuses to delete a ref, because the contract that holds the refs has no such operation",
        ),
        Capability::Login => Feature::impossible(
            "there is no session: a key is the account; use `gm account create freenet` or `gm account import freenet`",
        ),
        Capability::Logout => KEY_IS_ACCOUNT,
        Capability::PrivateRepos => PUBLIC_ONLY,
        Capability::Lfs => NO_LFS,
    },
    notes: &[
        "Needs a local Freenet node.",
        "Nobody can tell whether other nodes have the data: the local node answers for the network.",
        "Not a safe only backup: unused data is evicted from the network. A restore that works today says nothing about later; `freenet-git rescue` offers the data again from a computer that has it.",
        "The Git helper reads the passphrase of the key from FREENET_GIT_PASSPHRASE.",
    ],
};

/// `whoami` prints the name, the public identifier, the encryption and then the repositories.
async fn whoami(ctx: &Ctx) -> Result<Option<String>> {
    let out = tool(ctx, &D, &["whoami"]).await?;
    if out.ok() {
        return Ok(Some(out.text()));
    }
    let e = tool_error(&D, "read the identity", &out);
    match e.code {
        ErrorCode::AuthRequired | ErrorCode::NotFound => Ok(None),
        _ => Err(e),
    }
}

/// The passphrase opens the old file and protects the new one. Without it the tool would ask on
/// the terminal.
fn with_phrase(cmd: Cmd, phrase: Option<&Secret>) -> Cmd {
    match phrase {
        Some(p) => cmd.env("FREENET_GIT_PASSPHRASE", p.expose()),
        None if std::env::var_os("FREENET_GIT_PASSPHRASE").is_some() => cmd,
        None => cmd.arg("--no-passphrase"),
    }
}

#[async_trait]
impl Provider for Freenet {
    fn descriptor(&self) -> &'static Descriptor {
        &D
    }

    async fn auth_status(&self, ctx: &Ctx) -> Result<AuthStatus> {
        Ok(key_status(&D, &self.identities(ctx).await?))
    }

    async fn identities(&self, ctx: &Ctx) -> Result<Vec<Identity>> {
        let Some(text) = whoami(ctx).await? else {
            return Ok(vec![]);
        };
        let id = text
            .split_whitespace()
            .find(|w| w.starts_with("freenet:id:"))
            .ok_or_else(|| unknown_format(&D))?;
        let label = text.lines().next().map(|l| l.trim().to_owned());
        Ok(vec![identity(id, label, true)])
    }

    fn account_help(&self) -> Option<&'static str> {
        Some(
            "run `gm account create freenet --name <public name> --email <public address>`, or `gm account import freenet --from <file>` for an existing one. Everyone can read the name and the email address, and nobody can withdraw them",
        )
    }

    async fn check_identity(&self, ctx: &Ctx, new: &NewIdentity, from: Option<&Path>) -> Result<()> {
        refuse_second(&D, &self.identities(ctx).await?)?;
        if let Some(from) = from {
            return key_file(from, "an identity of freenet-git", |c| c.starts_with(b"freegit"));
        }
        need_name(new)?;
        let email = new.email.as_deref().unwrap_or("");
        let good = email.contains('@') && !email.starts_with('-') && !email.contains(char::is_control);
        if !good {
            return Err(GmError::new(
                ErrorCode::Usage,
                "Freenet writes a name and an email address into the identity",
            )
            .hint("pass --name and --email. Everyone can read both, and nobody can withdraw them, so use an address that may be public"));
        }
        Ok(())
    }

    async fn create_identity(&self, ctx: &Ctx, new: &NewIdentity) -> Result<LoginOutcome> {
        self.check_identity(ctx, new, None).await?;
        let email = new.email.as_deref().unwrap_or_default();
        let cmd = tool_cmd(ctx, &D)?.args(["init-identity", "--name", need_name(new)?, "--email", email]);
        done(&D, "create the identity", with_phrase(cmd, new.passphrase.as_ref())).await?;
        Ok(LoginOutcome::Done(self.auth_status(ctx).await?))
    }

    async fn import_identity(&self, ctx: &Ctx, from: &Path, new: &NewIdentity) -> Result<LoginOutcome> {
        self.check_identity(ctx, new, Some(from)).await?;
        let cmd = tool_cmd(ctx, &D)?.arg("import-identity");
        let cmd = with_phrase(cmd, new.passphrase.as_ref()).arg("--").arg(from);
        done(&D, "import the identity", cmd).await?;
        Ok(LoginOutcome::Done(self.auth_status(ctx).await?))
    }

    async fn export_identity(&self, ctx: &Ctx, to: &Path, phrase: Option<&Secret>) -> Result<()> {
        let cmd = tool_cmd(ctx, &D)?.arg("export-identity");
        let cmd = with_phrase(cmd, phrase).arg("--").arg(to);
        done(&D, "export the identity", cmd).await?;
        Ok(())
    }

    fn check_create(&self, r: &CreateRepo) -> Result<()> {
        check_repo_name(&r.name)?;
        need_public(&D, r)
    }

    async fn create_repo(&self, ctx: &Ctx, r: &CreateRepo) -> Result<RepoInfo> {
        self.check_create(r)?;
        let (_, name) = check_repo_name(&r.name)?;
        let branch = match &r.repo_dir {
            Some(dir) => gm_core::git::Git::new(ctx, dir)?
                .output(["symbolic-ref", "--quiet", "--short", "HEAD"])
                .await?
                .text(),
            None => String::new(),
        };
        let branch = match branch.trim() {
            "" => "main",
            b => b,
        };
        let cmd = tool_cmd(ctx, &D)?
            .args(["create", "--name", name, "--default-branch"])
            .arg(format!("refs/heads/{branch}"))
            .args(["--description", r.description.as_deref().unwrap_or("")]);
        let out = done(&D, "create the repository", cmd).await?.text();
        let url = out
            .split_whitespace()
            .find(|w| w.starts_with("freenet::"))
            .ok_or_else(|| unknown_format(&D))?;
        let mut info = repo(&r.name, Some(url.into()), Visibility::Public);
        info.default_branch = Some(branch.into());
        Ok(info)
    }

    async fn list_repos(&self, ctx: &Ctx, limit: usize) -> Result<Vec<RepoInfo>> {
        let text = whoami(ctx).await?.unwrap_or_default();
        Ok(text
            .lines()
            .filter_map(|l| l.trim().strip_prefix("freenet:"))
            .filter(|l| !l.starts_with("id:") && l.contains('/'))
            .take(limit)
            .map(|path| {
                let path = path.split_whitespace().next().unwrap_or(path);
                repo(path, Some(format!("freenet::{path}")), Visibility::Public)
            })
            .collect())
    }

    async fn repo_info(&self, ctx: &Ctx, name: &str) -> Result<RepoInfo> {
        let path = name.trim_start_matches("freenet:").trim_start_matches(':');
        let url = if path.contains('/') {
            format!("freenet::{path}")
        } else {
            self.list_repos(ctx, usize::MAX)
                .await?
                .into_iter()
                .find(|r| r.name.rsplit('/').next() == Some(path))
                .and_then(|r| r.clone_url)
                .ok_or_else(|| no_such_repo(&D, name))?
        };
        git_info(ctx, &D, &RemoteUrl::parse(&url, &[])?).await
    }

    fn repo_name(&self, url: &RemoteUrl) -> String {
        url.as_str().to_owned()
    }

    async fn replication(&self, _ctx: &Ctx, _url: &RemoteUrl, _announce: bool) -> Result<Replication> {
        Ok(Replication::new(
            CopyState::Unknown,
            "the node on this computer accepted the data. Freenet does not say which other nodes keep it, or for how long",
        ))
    }

    async fn read_back(&self, _ctx: &Ctx, _url: &RemoteUrl, _work: &Path) -> Result<ReadBack> {
        Ok(ReadBack::Impossible(
            "the node on this computer answers, and a second node could get the data from it through the network. Only a restore while this node is stopped, for example on another computer, shows that others have a copy"
                .into(),
        ))
    }

    async fn diagnose(&self, ctx: &Ctx, online: bool) -> Result<Vec<Step>> {
        if !online {
            return Ok(vec![]);
        }
        // The port on which every node talks to local programs.
        let address = std::net::SocketAddr::from(([127, 0, 0, 1], 7509));
        let open = tokio::time::timeout(ctx.timeout(), tokio::net::TcpStream::connect(address)).await;
        Ok(vec![if matches!(open, Ok(Ok(_))) {
            Step::ok("node", "a local node answers")
        } else {
            Step::todo(
                "node",
                "no local Freenet node answers on port 7509",
                "run `freenet network`",
            )
        }])
    }
}
