use crate::*;
use async_trait::async_trait;

pub struct Iris;

/// Exists only while gm creates a repository. It names an empty directory and no commit, because
/// the servers keep whatever they got, and a commit would show an author that nobody chose.
const MARK: &str = "refs/tags/gmulti-create";
/// What earlier versions of gm used.
const OLD_MARK: &str = "refs/heads/gmulti-create";

/// The end of an address whose content only the owner's key opens.
const PRIVATE: &str = "#private";

const HTREE: &str = "the official programs from https://github.com/mmalmi/hashtree/releases (both are in the archive), or cargo install hashtree-cli git-remote-htree";

static D: Descriptor = Descriptor {
    id: "iris",
    name: "Iris Git / Hashtree",
    kind: Kind::Decentralized,
    maturity: Maturity::Experimental,
    evidence: Evidence::ServiceRoundTrip,
    default_enabled: false,
    public_only: false,
    permanent: true,
    evicts: false,
    hosts: &[],
    schemes: &["htree"],
    homepage: "https://git.iris.to",
    tools: &[
        Tool::new("htree", HTREE).version(&["--version"], "0.5.0", "0.5.39"),
        // It has no option that prints its version.
        Tool::new("git-remote-htree", "installed together with htree").version(&[], "", "0.4.27"),
    ],
    token: None,
    limits: limits("depends on the Blossom servers that store the data"),
    features: |c| match c {
        Capability::AuthStatus
        | Capability::Identities
        | Capability::IdentityCreate
        | Capability::IdentityExport
        | Capability::IdentityImport => Feature::TOOL,
        Capability::RepoList
        | Capability::RepoInfo
        | Capability::Visibility
        | Capability::Clone
        | Capability::Fetch
        | Capability::Push
        | Capability::BranchCreate
        | Capability::Tags
        | Capability::Restore => Feature::SERVICE,
        // Nobody can take anything back from a permanent network, so this was not tried there.
        Capability::ForcePush | Capability::BranchDelete => Feature::TOOL,
        Capability::RepoCreate => Feature::SERVICE.note("publishes a repository without branches"),
        Capability::Login => Feature::impossible(
            "there is no session: a key is the account; use `gm account create iris` or `gm account import iris`",
        ),
        Capability::Logout => KEY_IS_ACCOUNT,
        Capability::PrivateRepos => Feature::TOOL.note(
            "an address that ends in #private: everybody can download the encrypted data, and only your key opens it",
        ),
        Capability::Lfs => NO_LFS,
    },
    notes: &[
        "Only `gm sync --verify` shows that the servers have the data, because the helper also keeps it on this computer.",
        "Identities are Nostr keys: the npub is public, the nsec is secret.",
        "Encrypted data of a #private repository stays on public servers. Whoever gets your key later can read all of it.",
        "The list shows the names of private repositories too, but the service does not say which ones are private.",
        "The creation of a repository waits about 30 seconds, while the helper looks for an existing one.",
    ],
};

fn keys_file() -> Result<PathBuf> {
    Ok(home()?.join(".hashtree").join("keys"))
}

/// Where a daemon of Hashtree on this computer would listen.
fn daemon() -> Result<String> {
    let config = std::fs::read_to_string(home()?.join(".hashtree").join("config.toml")).unwrap_or_default();
    Ok(config
        .lines()
        .find_map(|l| l.trim().strip_prefix("bind_address")?.trim_start().strip_prefix('='))
        .map(|v| v.trim().trim_matches('"').replace("0.0.0.0", "127.0.0.1"))
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "127.0.0.1:8080".into()))
}

#[async_trait]
impl Provider for Iris {
    fn descriptor(&self) -> &'static Descriptor {
        &D
    }

    async fn auth_status(&self, ctx: &Ctx) -> Result<AuthStatus> {
        Ok(key_status(&D, &self.identities(ctx).await?))
    }

    async fn identities(&self, ctx: &Ctx) -> Result<Vec<Identity>> {
        // Other commands of htree create a key when there is none.
        if !keys_file()?.exists() {
            return Ok(vec![]);
        }
        let cmd = tool_cmd(ctx, &D)?.args(["user", "list", "--json"]);
        let out = done(&D, "read the identities", cmd).await?;
        Ok(tool_json(&D, &out)?
            .as_array()
            .ok_or_else(|| unknown_format(&D))?
            .iter()
            .filter(|u| u["can_sign"] == true)
            .filter_map(|u| {
                Some(identity(
                    u["npub"].as_str()?,
                    u["alias"].as_str().map(Into::into),
                    u["default"] == true,
                ))
            })
            .collect())
    }

    fn account_help(&self) -> Option<&'static str> {
        Some(
            "run `gm account create iris`, or `gm account import iris --from <file with an nsec key> --name <short name>` for an existing one",
        )
    }

    async fn check_identity(&self, ctx: &Ctx, new: &NewIdentity, from: Option<&Path>) -> Result<()> {
        let Some(from) = from else {
            return refuse_second(&D, &self.identities(ctx).await?);
        };
        need_name(new)?;
        key_file(from, "a file with an nsec key", has_nsec)
    }

    async fn create_identity(&self, ctx: &Ctx, new: &NewIdentity) -> Result<LoginOutcome> {
        self.check_identity(ctx, new, None).await?;
        done(&D, "create the identity", tool_cmd(ctx, &D)?.arg("user")).await?;
        Ok(LoginOutcome::Done(self.auth_status(ctx).await?))
    }

    async fn import_identity(&self, ctx: &Ctx, from: &Path, new: &NewIdentity) -> Result<LoginOutcome> {
        self.check_identity(ctx, new, Some(from)).await?;
        let name = need_name(new)?;
        let before = self.identities(ctx).await?;
        let text = Secret::new(std::fs::read_to_string(from)?);
        // The file of the tool itself has "nsec name" lines.
        let key = text
            .expose()
            .split_whitespace()
            .find(|w| w.starts_with("nsec1"))
            .ok_or_else(|| {
                GmError::new(ErrorCode::Usage, "the file has no nsec key").target(from.display().to_string())
            })?;
        let cmd = tool_cmd(ctx, &D)?
            .args(["user", "add", "--stdin", name])
            .stdin(format!("{key}\n"));
        done(&D, "import the identity", cmd).await?;
        let after = self.identities(ctx).await?;
        let mut status = key_status(&D, &after);
        if let Some(i) = after.iter().find(|i| before.iter().all(|b| b.id != i.id))
            && !i.active
        {
            status.detail = Some(format!(
                "{} was added; `htree user {}` makes it the default",
                i.id, name
            ));
        }
        Ok(LoginOutcome::Done(status))
    }

    async fn export_identity(&self, _ctx: &Ctx, to: &Path, _phrase: Option<&Secret>) -> Result<()> {
        let keys = std::fs::read(keys_file()?)
            .map_err(|e| GmError::new(ErrorCode::AuthRequired, "no Hashtree key was found").cause(e))?;
        write_secret(to, &keys)
    }

    fn check_create(&self, r: &CreateRepo) -> Result<()> {
        check_repo_name(&r.name)?;
        is_private(&D, r).map(drop)
    }

    async fn replication(&self, _ctx: &Ctx, _url: &RemoteUrl, _announce: bool) -> Result<Replication> {
        Ok(Replication::new(
            CopyState::Unknown,
            "the helper of Hashtree reported success. It also keeps the data here, so only a read from outside shows what the servers have",
        ))
    }

    async fn read_back(&self, ctx: &Ctx, _url: &RemoteUrl, work: &Path) -> Result<ReadBack> {
        let at = daemon()?;
        let open = tokio::time::timeout(ctx.timeout(), tokio::net::TcpStream::connect(&at)).await;
        if matches!(open, Ok(Ok(_))) {
            return Ok(ReadBack::Impossible(format!(
                "a program on this computer answers at {at}, where Hashtree looks first; stop it for this check"
            )));
        }
        // Without its data the helper has to ask the servers.
        let empty = work.join("htree").to_string_lossy().into_owned();
        Ok(ReadBack::Restore(vec![("HTREE_DATA_DIR".into(), empty)]))
    }

    async fn create_repo(&self, ctx: &Ctx, r: &CreateRepo) -> Result<RepoInfo> {
        self.check_create(r)?;
        let (_, name) = check_repo_name(&r.name)?;
        let mark = if is_private(&D, r)? { PRIVATE } else { "" };
        let status = self.auth_status(ctx).await?;
        let me = status.account.ok_or_else(|| {
            GmError::new(ErrorCode::AuthRequired, "there is no Hashtree key").hint("run `gm account create iris`")
        })?;
        let address = format!("htree://{me}/{name}");
        let url = format!("{address}{mark}");
        let listed = self
            .list_repos(ctx, usize::MAX)
            .await?
            .iter()
            .any(|x| x.clone_url.as_deref() == Some(&address));
        // Git cannot read an address before something was published there. A tag that goes away
        // again leaves an empty repository.
        let (_work, git) = gm_core::git::Git::scratch(ctx).await?;
        let there = git.ls_remote(&url).await.ok();
        // An interrupted run leaves only its own mark, and this run finishes the work.
        let left = [MARK, OLD_MARK]
            .into_iter()
            .find(|m| there.as_ref().is_some_and(|r| r.len() == 1 && r.contains_key(*m)));
        if left.is_none() && (listed || there.is_some()) {
            return Err(GmError::new(ErrorCode::Rejected, "the repository already exists").target(url));
        }
        let tree = git.ok(["hash-object", "-t", "tree", "-w", "--stdin"]).await?;
        let specs = match left {
            Some(m) => vec![format!(":{m}")],
            None => vec![format!("{tree}:{MARK}"), format!(":{MARK}")],
        };
        for spec in specs {
            let out = git
                .push()
                .args(["--no-verify", "--", &url, &spec])
                .timeout(ctx.timeout().max(std::time::Duration::from_secs(120)))
                .output()
                .await?;
            if !out.ok() {
                return Err(gm_core::git::git_error("git push", &out.stderr).target(url));
            }
        }
        Ok(repo(&r.name, Some(url), r.visibility))
    }

    async fn list_repos(&self, ctx: &Ctx, limit: usize) -> Result<Vec<RepoInfo>> {
        list(ctx, None, limit).await
    }

    async fn repo_info(&self, ctx: &Ctx, name: &str) -> Result<RepoInfo> {
        // A complete address says how the helper reads and writes there. A name says nothing.
        let (name, visibility) = match name.strip_suffix(PRIVATE) {
            Some(n) => (n, Visibility::Private),
            None if name.starts_with("htree://") => (name, Visibility::Public),
            None => (name, Visibility::Unknown),
        };
        let name = name.trim_start_matches("htree://").trim_start_matches("self/");
        let (owner, short) = match name.split_once('/') {
            Some((o, n)) => (Some(o), n),
            None => (None, name),
        };
        check_repo_name(short)?;
        if owner.is_some_and(|o| !o.starts_with("npub1") || !o.bytes().all(|b| b.is_ascii_alphanumeric())) {
            return Err(GmError::new(ErrorCode::Usage, "use NAME or NPUB/NAME").target(name));
        }
        let mut info = list(ctx, owner, usize::MAX)
            .await?
            .into_iter()
            .find(|r| r.name.rsplit_once('/').is_some_and(|(_, n)| n == short))
            .ok_or_else(|| no_such_repo(&D, name))?;
        info.visibility = visibility;
        if visibility == Visibility::Private {
            info.clone_url = info.clone_url.map(|u| u + PRIVATE);
        }
        Ok(info)
    }

    /// The address decides how the helper encrypts, so nobody has to be asked.
    async fn visibility(&self, _ctx: &Ctx, url: &RemoteUrl) -> Result<Visibility> {
        Ok(if url.as_str().ends_with(PRIVATE) {
            Visibility::Private
        } else {
            Visibility::Public
        })
    }

    fn repo_name(&self, url: &RemoteUrl) -> String {
        url.as_str().to_owned()
    }
}

async fn list(ctx: &Ctx, owner: Option<&str>, limit: usize) -> Result<Vec<RepoInfo>> {
    // Looking at all relays takes about half a minute.
    let mut cmd = tool_cmd(ctx, &D)?
        .arg("repos")
        .timeout(ctx.timeout().max(std::time::Duration::from_secs(90)));
    if let Some(o) = owner {
        cmd = cmd.arg(o);
    }
    let out = done(&D, "list the repositories", cmd).await?;
    Ok(out
        .text()
        .lines()
        .filter_map(|l| l.trim().strip_prefix("htree://"))
        .take(limit)
        .map(|path| repo(path, Some(format!("htree://{path}")), Visibility::Unknown))
        .collect())
}
