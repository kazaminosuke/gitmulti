use crate::*;
use async_trait::async_trait;

pub struct Keybase;

static D: Descriptor = Descriptor {
    id: "keybase",
    name: "Keybase Git",
    kind: Kind::Hosted,
    maturity: Maturity::Experimental,
    evidence: Evidence::ServiceRoundTrip,
    default_enabled: false,
    public_only: false,
    permanent: false,
    evicts: false,
    hosts: &[],
    schemes: &["keybase"],
    homepage: "https://keybase.io",
    tools: &[
        // This form only prints the number. Others ask the Keybase service.
        Tool::new("keybase", "the official packages from https://keybase.io/download").version(
            &["version", "-S"],
            "6.0.0",
            "",
        ),
        Tool::new("git-remote-keybase", "installed together with keybase"),
    ],
    token: None,
    limits: limits("the announcement from 2017 names 100 GB in total; the current value was not confirmed"),
    features: |c| match c {
        Capability::IdentityCreate => Feature::MOCK.note("starts `keybase signup`, which asks its own questions"),
        Capability::Login => Feature::MOCK.note(
            "starts `keybase login`; there you can also use a paper key to recover the account on a new computer",
        ),
        Capability::IdentityExport | Capability::IdentityImport => Feature::impossible(
            "a device key never leaves its device; make a recovery key with `keybase paperkey` and enter it during `gm auth login keybase`",
        ),
        Capability::PrivateRepos => Feature::SERVICE.note("every repository is end-to-end encrypted"),
        Capability::Logout | Capability::Lfs => Feature::MOCK,
        _ => Feature::SERVICE,
    },
    notes: &[
        "`git-remote-keybase` ends a push only after the servers took everything, and keeps no copy. `gm sync --verify` also switches off the cache of the local Keybase program and reads everything from the servers.",
        "Losing every device and paper key makes the repositories unreadable.",
        "Keybase has only private and team repositories; its tools cannot create public ones.",
    ],
};

/// `git list` prints "  <name>  <url>" lines under two headings.
fn listed(text: &str) -> impl Iterator<Item = RepoInfo> + '_ {
    text.lines().filter_map(|l| {
        let url = l.split_whitespace().last().filter(|w| w.starts_with("keybase://"))?;
        let name = url.trim_start_matches("keybase://");
        Some(repo(name, Some(url.into()), of(name)))
    })
}

fn of(path: &str) -> Visibility {
    match path.split('/').next() {
        Some("private" | "team") => Visibility::Private,
        Some("public") => Visibility::Public,
        _ => Visibility::Unknown,
    }
}

fn make_executable(_file: &Path) -> Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(_file, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(cfg!(unix))
}

#[async_trait]
impl Provider for Keybase {
    fn descriptor(&self) -> &'static Descriptor {
        &D
    }

    async fn auth_status(&self, ctx: &Ctx) -> Result<AuthStatus> {
        let mut s = key_status(&D, &self.identities(ctx).await?);
        if !s.authenticated {
            s.detail = Some("not logged in; `gm auth login keybase`".into());
        }
        Ok(s)
    }

    async fn login(&self, ctx: &Ctx, token: Option<Secret>) -> Result<LoginOutcome> {
        refuse_token(&D, token.as_ref())?;
        Ok(LoginOutcome::RunInteractive(tool_cmd(ctx, &D)?.arg("login")))
    }

    async fn logout(&self, ctx: &Ctx) -> Result<String> {
        // Without --force Keybase refuses when nobody could log in again.
        done(&D, "log out", tool_cmd(ctx, &D)?.arg("logout")).await?;
        Ok("Keybase ended the session on this computer.".into())
    }

    async fn identities(&self, ctx: &Ctx) -> Result<Vec<Identity>> {
        let cmd = tool_cmd(ctx, &D)?.args(["status", "--json"]);
        let status = tool_json(&D, &done(&D, "read the login state", cmd).await?)?;
        Ok(status["Username"]
            .as_str()
            .filter(|u| !u.is_empty())
            .map(|u| {
                identity(
                    u,
                    status["Device"]["name"].as_str().map(Into::into),
                    status["LoggedIn"] == true,
                )
            })
            .into_iter()
            .collect())
    }

    fn account_help(&self) -> Option<&'static str> {
        Some("run `gm auth login keybase` for an existing account, or `gm account create keybase` for a new one")
    }

    async fn check_identity(&self, ctx: &Ctx, _new: &NewIdentity, _from: Option<&Path>) -> Result<()> {
        refuse_second(&D, &self.identities(ctx).await?)
    }

    async fn create_identity(&self, ctx: &Ctx, new: &NewIdentity) -> Result<LoginOutcome> {
        self.check_identity(ctx, new, None).await?;
        Ok(LoginOutcome::RunInteractive(tool_cmd(ctx, &D)?.arg("signup")))
    }

    fn check_create(&self, r: &CreateRepo) -> Result<()> {
        check_repo_name(&r.name)?;
        if r.visibility != Visibility::Private {
            return Err(GmError::new(
                ErrorCode::Unsupported,
                "Keybase creates only private and team repositories",
            )
            .hint("pass --private"));
        }
        Ok(())
    }

    async fn replication(&self, _ctx: &Ctx, _url: &RemoteUrl, _announce: bool) -> Result<Replication> {
        Ok(Replication::new(
            CopyState::Sent,
            "the official helper ends a push only after the servers of Keybase took everything, and it keeps no copy here",
        ))
    }

    /// The helper starts with an empty directory each time (`libgit.Params` in the source of
    /// Keybase). Only the cache of the local program could answer in place of the servers.
    async fn read_back(&self, _ctx: &Ctx, _url: &RemoteUrl, work: &Path) -> Result<ReadBack> {
        const HELPER: &str = "git-remote-keybase";
        let real = require(HELPER, D.tools[1].install)?;
        let dir = work.join("bin");
        std::fs::create_dir(&dir)?;
        // Git gives the helper no options of its own.
        let real = real.to_string_lossy().replace('\'', r"'\''");
        let script = format!("#!/bin/sh\nexec '{real}' -disk-cache-mode=off \"$@\"\n");
        let file = dir.join(HELPER);
        std::fs::write(&file, script)?;
        if !make_executable(&file)? {
            return Ok(ReadBack::Impossible(
                "gm cannot switch off the cache of Keybase on this system".into(),
            ));
        }
        let old = std::env::var_os("PATH").unwrap_or_default();
        let path = std::env::join_paths(std::iter::once(dir).chain(std::env::split_paths(&old)))
            .map_err(|e| GmError::new(ErrorCode::Internal, "cannot extend PATH").cause(e))?;
        Ok(ReadBack::Restore(vec![(
            "PATH".into(),
            path.to_string_lossy().into_owned(),
        )]))
    }

    async fn create_repo(&self, ctx: &Ctx, r: &CreateRepo) -> Result<RepoInfo> {
        self.check_create(r)?;
        let (team, name) = check_repo_name(&r.name)?;
        let mut cmd = tool_cmd(ctx, &D)?.args(["git", "create"]);
        if let Some(t) = team {
            cmd = cmd.args(["--team", t]);
        }
        let out = done(&D, "create the repository", cmd.arg(name)).await?.text();
        let url = out
            .split_whitespace()
            .find(|w| w.starts_with("keybase://"))
            .map(|w| w.trim_matches(['`', '\'', '"', '.']).to_owned())
            .ok_or_else(|| unknown_format(&D))?;
        Ok(repo(&r.name, Some(url), Visibility::Private))
    }

    async fn list_repos(&self, ctx: &Ctx, limit: usize) -> Result<Vec<RepoInfo>> {
        let cmd = tool_cmd(ctx, &D)?.args(["git", "list"]);
        let out = done(&D, "list the repositories", cmd).await?.text();
        Ok(listed(&out).take(limit).collect())
    }

    async fn repo_info(&self, ctx: &Ctx, name: &str) -> Result<RepoInfo> {
        let path = name.trim_start_matches("keybase://").trim_end_matches('/');
        self.list_repos(ctx, usize::MAX)
            .await?
            .into_iter()
            .find(|r| r.name == path || (!path.contains('/') && r.name.rsplit('/').next() == Some(path)))
            .ok_or_else(|| no_such_repo(&D, name))
    }

    async fn visibility(&self, _ctx: &Ctx, url: &RemoteUrl) -> Result<Visibility> {
        Ok(of(url.as_str().trim_start_matches("keybase://")))
    }

    fn repo_name(&self, url: &RemoteUrl) -> String {
        // The first part stands where a host name usually is.
        url.as_str().to_owned()
    }
}
