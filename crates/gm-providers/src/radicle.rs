use crate::*;
use async_trait::async_trait;

pub struct Radicle;

const PRIVATE: &str = "Radicle's developers advise against private repositories until a vulnerability in the network protocol is fixed; no fixed release exists yet";

static D: Descriptor = Descriptor {
    id: "radicle",
    name: "Radicle",
    kind: Kind::Decentralized,
    maturity: Maturity::Experimental,
    evidence: Evidence::LocalRoundTrip,
    default_enabled: false,
    public_only: false,
    permanent: false,
    hosts: &[],
    schemes: &["rad"],
    homepage: "https://radicle.dev",
    tools: &[
        Tool::new(
            "rad",
            "pacman -S radicle, or the official programs from https://radicle.dev/download",
        )
        .version(&["--version"], "1.1.0", "1.12.0"),
        Tool::new("git-remote-rad", "installed together with rad").version(&["--version"], "1.1.0", "1.12.0"),
    ],
    token: None,
    limits: limits("depends on the nodes that seed the repository"),
    features: |c| match c {
        Capability::AuthStatus
        | Capability::Identities
        | Capability::IdentityCreate
        | Capability::IdentityExport
        | Capability::IdentityImport
        | Capability::RepoCreate
        | Capability::RepoList
        | Capability::RepoInfo
        | Capability::Visibility
        | Capability::Push
        | Capability::ForcePush
        | Capability::BranchCreate
        | Capability::BranchDelete
        | Capability::Tags => Feature::TOOL,
        Capability::Clone | Capability::Fetch | Capability::Restore => {
            Feature::TOOL.note("a repository that is not on this computer yet needs a running node (`rad node start`)")
        }
        Capability::Login => {
            Feature::MOCK.note("starts `rad auth`, which unlocks the key or creates the first identity")
        }
        Capability::Logout => KEY_IS_ACCOUNT,
        Capability::PrivateRepos => Feature::impossible(PRIVATE),
        Capability::Lfs => NO_LFS,
    },
    notes: &[
        "Tested with rad 1.12.0 on local storage, without contacting other nodes.",
        "A push URL needs your node ID: rad://<repository>/<node>. `gm repo create` prints it.",
        "Private repositories are refused: an attacker can pose as an allowed node and fetch them. See https://radicle.dev/2026/09/23/disclosure-of-vulnerability-in-network-protocol",
        "Data reaches other computers only while a node runs and the repository is seeded.",
    ],
};

async fn home_dir(ctx: &Ctx) -> Result<PathBuf> {
    let out = done(&D, "find its directory", tool_cmd(ctx, &D)?.arg("path")).await?;
    Ok(PathBuf::from(out.text().trim()))
}

/// The repository ID in any form of the address. It is case-sensitive.
fn rid(name: &str) -> Result<String> {
    let id = name
        .trim_start_matches("rad:")
        .trim_start_matches('/')
        .split('/')
        .next()
        .unwrap_or("");
    if !id.starts_with('z') || !id.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(GmError::new(ErrorCode::Usage, "expected a Radicle repository ID (rad:z...)").target(name));
    }
    Ok(id.into())
}

async fn inspect(ctx: &Ctx, id: &str) -> Result<RepoInfo> {
    let full = format!("rad:{id}");
    let read = async |what: &str| -> Result<Output> {
        done(
            &D,
            "read the repository",
            tool_cmd(ctx, &D)?.args(["inspect", &full, what]),
        )
        .await
    };
    let mut info = repo(
        &full,
        Some(format!("rad://{id}")),
        match read("--visibility").await?.text().split_whitespace().next() {
            Some("public") => Visibility::Public,
            Some("private") => Visibility::Private,
            _ => Visibility::Unknown,
        },
    );
    // Other kinds of repositories have no project in their payload.
    if let Ok(payload) = read("--payload").await.and_then(|o| tool_json(&D, &o)) {
        info.default_branch = payload["xyz.radicle.project"]["defaultBranch"].as_str().map(Into::into);
    }
    Ok(info)
}

/// The tool keeps the public key next to the private one.
fn public_part(key: &Path) -> PathBuf {
    let mut name = key.as_os_str().to_owned();
    name.push(".pub");
    name.into()
}

#[async_trait]
impl Provider for Radicle {
    fn descriptor(&self) -> &'static Descriptor {
        &D
    }

    async fn auth_status(&self, ctx: &Ctx) -> Result<AuthStatus> {
        Ok(key_status(&D, &self.identities(ctx).await?))
    }

    async fn login(&self, ctx: &Ctx, token: Option<Secret>) -> Result<LoginOutcome> {
        refuse_token(&D, token.as_ref())?;
        Ok(LoginOutcome::RunInteractive(tool_cmd(ctx, &D)?.arg("auth")))
    }

    async fn identities(&self, ctx: &Ctx) -> Result<Vec<Identity>> {
        if !home_dir(ctx).await?.join("keys").join("radicle.pub").exists() {
            return Ok(vec![]);
        }
        let out = done(&D, "read the identity", tool_cmd(ctx, &D)?.args(["self", "--did"])).await?;
        Ok(vec![identity(out.text().trim(), None, true)])
    }

    fn account_help(&self) -> Option<&'static str> {
        Some(
            "run `gm account create radicle --name <public name>`, or for an existing key `gm account import radicle --from <key file> --name <public name>`. The file `<key file>.pub` must stand next to it",
        )
    }

    async fn check_identity(&self, ctx: &Ctx, new: &NewIdentity, from: Option<&Path>) -> Result<()> {
        refuse_second(&D, &self.identities(ctx).await?)?;
        if let Some(from) = from {
            key_file(from, "a private SSH key as Radicle keeps it", |c| {
                c.starts_with(b"-----BEGIN OPENSSH PRIVATE KEY-----")
            })?;
            key_file(&public_part(from), "the public part of an Ed25519 key", |c| {
                c.starts_with(b"ssh-ed25519 ")
            })?;
            // The name stands in the settings of the node, not in the key.
            if home_dir(ctx).await?.join("config.json").exists() {
                return Ok(());
            }
        }
        let name = need_name(new)?;
        // The rules of Radicle for an alias.
        if name.len() > 32 || name.contains(char::is_whitespace) {
            return Err(
                GmError::new(ErrorCode::Usage, "a Radicle name has at most 32 bytes and no spaces").target(name),
            );
        }
        Ok(())
    }

    async fn create_identity(&self, ctx: &Ctx, new: &NewIdentity) -> Result<LoginOutcome> {
        self.check_identity(ctx, new, None).await?;
        let phrase = new.passphrase.as_ref().map_or("", Secret::expose);
        let cmd = tool_cmd(ctx, &D)?
            .args(["auth", "--alias", need_name(new)?, "--stdin"])
            .stdin(format!("{phrase}\n"));
        done(&D, "create the identity", cmd).await?;
        Ok(LoginOutcome::Done(self.auth_status(ctx).await?))
    }

    async fn import_identity(&self, ctx: &Ctx, from: &Path, new: &NewIdentity) -> Result<LoginOutcome> {
        self.check_identity(ctx, new, Some(from)).await?;
        let (key, public) = (std::fs::read(from)?, std::fs::read(public_part(from))?);
        let home = home_dir(ctx).await?;
        let dir = home.join("keys");
        std::fs::create_dir_all(&dir)?;
        let files = [dir.join("radicle"), dir.join("radicle.pub")];
        write_secret(&files[0], &key)?;
        write_secret(&files[1], &public)?;
        let finish = async || -> Result<AuthStatus> {
            if !home.join("config.json").exists() {
                let cmd = tool_cmd(ctx, &D)?.args(["config", "init", "--alias", need_name(new)?]);
                done(&D, "write its settings", cmd).await?;
            }
            self.auth_status(ctx).await
        };
        match finish().await {
            Ok(s) => Ok(LoginOutcome::Done(s)),
            Err(e) => {
                // Both files are the ones from above.
                for f in files {
                    std::fs::remove_file(f)?;
                }
                Err(e)
            }
        }
    }

    async fn export_identity(&self, ctx: &Ctx, to: &Path, _phrase: Option<&Secret>) -> Result<()> {
        let dir = home_dir(ctx).await?.join("keys");
        let read = |f: &str| {
            std::fs::read(dir.join(f))
                .map_err(|e| GmError::new(ErrorCode::AuthRequired, "no Radicle identity was found").cause(e))
        };
        write_secret(to, &read("radicle")?)?;
        write_secret(&public_part(to), &read("radicle.pub")?)
    }

    fn check_create(&self, r: &CreateRepo) -> Result<()> {
        check_repo_name(&r.name)?;
        if r.visibility != Visibility::Public {
            return Err(GmError::new(
                ErrorCode::VisibilityPolicy,
                "gm does not create private Radicle repositories",
            )
            .cause(PRIVATE)
            .hint("pass --public if everything in the repository may be published permanently"));
        }
        need_dir(&D, r).map(drop)
    }

    async fn create_repo(&self, ctx: &Ctx, r: &CreateRepo) -> Result<RepoInfo> {
        self.check_create(r)?;
        let (_, name) = check_repo_name(&r.name)?;
        let dir = need_dir(&D, r)?;
        let git = gm_core::git::Git::new(ctx, &dir)?;
        let branch = git.ok(["symbolic-ref", "--short", "HEAD"]).await?;
        let description = r.description.as_deref().unwrap_or("");
        // `rad init` copies this branch into the storage from which other nodes read.
        let local = gm_core::git::Repo::discover(ctx, &dir).await?;
        gm_core::scan::before_publication(ctx, &local, &format!("refs/heads/{branch}")).await?;
        let cmd = tool_cmd(ctx, &D)?
            .args(["init", "--name", name, "--description", description])
            .args(["--default-branch", &branch, "--public", "--no-confirm", "--no-seed"])
            .cwd(&dir);
        done(&D, "create the repository", cmd).await?;
        let mut info = repo(&r.name, git.config_get("remote.rad.pushurl").await?, r.visibility);
        info.default_branch = Some(branch);
        Ok(info)
    }

    async fn list_repos(&self, ctx: &Ctx, limit: usize) -> Result<Vec<RepoInfo>> {
        // Each repository is a directory with its ID as the name.
        let dir = match std::fs::read_dir(home_dir(ctx).await?.join("storage")) {
            Ok(d) => d,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
            Err(e) => return Err(e.into()),
        };
        let mut ids: Vec<String> = dir
            .filter_map(|e| rid(&e.ok()?.file_name().to_string_lossy()).ok())
            .collect();
        ids.sort();
        let mut out = vec![];
        for id in ids.iter().take(limit) {
            out.push(inspect(ctx, id).await?);
        }
        Ok(out)
    }

    async fn repo_info(&self, ctx: &Ctx, name: &str) -> Result<RepoInfo> {
        inspect(ctx, &rid(name)?).await
    }

    fn repo_name(&self, url: &RemoteUrl) -> String {
        url.as_str().to_owned()
    }

    /// The Git helper reads only the local storage. `rad` fills it from the network.
    async fn before_read(&self, ctx: &Ctx, url: &RemoteUrl) -> Result<()> {
        let id = rid(url.as_str())?;
        if home_dir(ctx).await?.join("storage").join(&id).exists() {
            return Ok(());
        }
        let full = format!("rad:{id}");
        let seed = tool_cmd(ctx, &D)?.args(["seed", &full, "--no-fetch"]);
        done(&D, "follow the repository", seed).await?;
        let sync = tool_cmd(ctx, &D)?.args(["sync", "--fetch", &full]);
        done(&D, "get the repository from the network", sync).await?;
        Ok(())
    }

    async fn diagnose(&self, ctx: &Ctx, _online: bool) -> Result<Vec<Step>> {
        let out = tool(ctx, &D, &["node", "status"]).await?;
        Ok(vec![if out.ok() && !out.text().contains("stopped") {
            Step::ok("node", "running")
        } else {
            Step::note(
                "node",
                "stopped, so changes stay on this computer",
                "run `rad node start`",
            )
        }])
    }
}
