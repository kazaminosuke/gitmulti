//! File storage through rclone.

use crate::*;
use async_trait::async_trait;
use gm_core::bundle_remote::{MANIFEST, Remote, SCHEME};
use gm_core::stage::ARCHIVE_SCHEME;
use std::collections::BTreeMap;

struct Bundles(&'static Descriptor);

pub fn all() -> Vec<Arc<dyn Provider>> {
    [&RCLONE, &RCLONE_GIT, &FILEBASE]
        .into_iter()
        .map(|d| Arc::new(Bundles(d)) as Arc<dyn Provider>)
        .collect()
}

const TOOL: Tool = Tool::new("rclone", "pacman -S rclone, or https://rclone.org/downloads/")
    // `listremotes --json` exists since 1.68.
    .version(&["version"], "1.68.0", "1.76.1");

/// All three keep whole repositories as files, with the same code.
const fn feature(c: Capability) -> Feature {
    match c {
        Capability::IdentityCreate => {
            Feature::MOCK.note("starts `rclone config`, where you create the storage and a crypt remote on top of it")
        }
        Capability::Login => Feature::MOCK.note(
            "starts `rclone config`, or `rclone config reconnect` for the remote that `gm account use` chose",
        ),
        Capability::Logout => Feature::MOCK.note(
            "`rclone config disconnect` for the remote that `gm account use` chose; only some services can do it, and the settings stay",
        ),
        Capability::Identities => Feature::TOOL.note("the configured rclone remotes"),
        Capability::IdentityExport => {
            Feature::TOOL.note("copies rclone.conf, without which nobody can read a crypt remote")
        }
        Capability::IdentityImport => Feature::TOOL.note("only when this computer has no rclone.conf yet"),
        Capability::RepoList => Feature::TOOL.note("looks up to four directories deep"),
        Capability::PrivateRepos => Feature::TOOL.note("only a crypt remote counts as private"),
        _ => Feature::TOOL,
    }
}

static RCLONE: Descriptor = Descriptor {
    id: "rclone",
    name: "rclone storage (crypt)",
    kind: Kind::Storage,
    maturity: Maturity::Stable,
    evidence: Evidence::LocalRoundTrip,
    default_enabled: true,
    public_only: false,
    permanent: false,
    hosts: &[],
    schemes: &[SCHEME],
    homepage: "https://rclone.org/crypt/",
    tools: &[TOOL],
    token: None,
    limits: limits("depends on the storage behind the rclone remote"),
    features: |c| match c {
        Capability::BranchDelete => Feature::TOOL.note("older bundles keep the branch until they are replaced"),
        _ => feature(c),
    },
    notes: &[
        "Tested with a crypt remote on a local directory.",
        "URL: rclone-bundle://<rclone remote>/<path>. Only remotes of type crypt count as private.",
        "Back up rclone.conf separately with `gm account export rclone`: its passwords are the only way to read the data.",
    ],
};

static RCLONE_GIT: Descriptor = Descriptor {
    id: "rclone-git",
    name: "git-remote-rclone format",
    kind: Kind::Storage,
    maturity: Maturity::Experimental,
    evidence: Evidence::LocalRoundTrip,
    default_enabled: false,
    public_only: false,
    permanent: false,
    hosts: &[],
    schemes: &[ARCHIVE_SCHEME],
    homepage: "https://github.com/redstreet/git-remote-rclone",
    tools: &[TOOL],
    token: None,
    limits: limits("depends on the storage behind the rclone remote; each push uploads the whole repository again"),
    features: |c| {
        match c {
        Capability::Lfs => Feature::TOOL.note(
            "in a directory of their own, which git-remote-rclone deletes when it pushes; gm uploads them again when it notices",
        ),
        Capability::Tags => Feature::TOOL.note("git-remote-rclone itself fails to clone a repository with annotated tags, also one that it wrote; gm reads both"),
        _ => feature(c),
    }
    },
    notes: &[
        "URL: rclone://<rclone remote>/<path>. gm reads and writes the files itself, so git-remote-rclone is not needed, but it can read them.",
        "Prefer the `rclone` provider: this format keeps only the newest state and has no protection against two computers that upload at the same time.",
    ],
};

static FILEBASE: Descriptor = Descriptor {
    id: "filebase",
    name: "Filebase and other hosted IPFS storage",
    kind: Kind::Storage,
    maturity: Maturity::Experimental,
    evidence: Evidence::DocsOnly,
    default_enabled: false,
    public_only: false,
    permanent: false,
    hosts: &[],
    // Chosen by name when a target is added, because the URL looks like any rclone remote.
    schemes: &[],
    homepage: "https://filebase.com",
    tools: &[TOOL],
    token: None,
    limits: limits("the plan's storage limit applies; check it on the website"),
    features: |c| match c {
        Capability::BranchDelete => Feature::TOOL.note("older bundles keep the branch until they are replaced"),
        Capability::RepoList => Feature::TOOL.note("looks into crypt remotes on top of S3 storage"),
        Capability::Login => Feature::MOCK.note("starts `rclone config`, where you enter the S3 keys"),
        Capability::Logout => Feature::impossible(
            "S3 keys are settings that rclone sends with every request, not a session that could end; withdraw them on the website of the service",
        ),
        _ => feature(c),
    },
    notes: &[
        "Configure an rclone S3 remote for the service and a crypt remote on top of it, then use the crypt remote.",
        "Without crypt, content pinned to IPFS is public and cannot be withdrawn.",
        "Tested with rclone's S3 client against an S3 server on this computer, not with Filebase.",
    ],
};

fn rclone(ctx: &Ctx) -> Result<Cmd> {
    Ok(program(ctx, &RCLONE, "rclone")?.env("RCLONE_ASK_PASSWORD", "false"))
}

struct Configured {
    kind: String,
    /// The remote below, for types that only wrap another one.
    base: Option<String>,
}

/// The settings hold passwords. Only two harmless fields leave this function.
async fn configured(ctx: &Ctx) -> Result<BTreeMap<String, Configured>> {
    let out = done(&RCLONE, "read its settings", rclone(ctx)?.args(["config", "dump"])).await?;
    let all = tool_json(&RCLONE, &out)?;
    Ok(all
        .as_object()
        .ok_or_else(|| unknown_format(&RCLONE))?
        .iter()
        .map(|(name, v)| {
            let base = v["remote"]
                .as_str()
                .and_then(|r| r.split_once(':'))
                .map(|(n, _)| n.to_owned());
            let kind = v["type"].as_str().unwrap_or("").to_owned();
            (name.clone(), Configured { kind, base })
        })
        .collect())
}

fn on_s3(all: &BTreeMap<String, Configured>, name: &str) -> bool {
    let mut at = Some(name.to_owned());
    // A loop in the settings must not become one here.
    for _ in 0..8 {
        let Some(c) = at.and_then(|n| all.get(&n)) else {
            return false;
        };
        if c.kind == "s3" {
            return true;
        }
        at = c.base.clone();
    }
    false
}

async fn config_file(ctx: &Ctx) -> Result<PathBuf> {
    let out = done(&RCLONE, "find its settings", rclone(ctx)?.args(["config", "file"])).await?;
    out.text()
        .lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| unknown_format(&RCLONE))
}

/// The remote that holds the login. Others, such as crypt, only stand on top of it.
fn with_login(all: &BTreeMap<String, Configured>, name: &str) -> Result<String> {
    let mut at = name.trim_end_matches(':').to_owned();
    for _ in 0..8 {
        let c = all.get(&at).ok_or_else(|| {
            GmError::new(ErrorCode::NotFound, "rclone has no remote with this name")
                .target(&at)
                .hint("`gm account list rclone` shows the names")
        })?;
        match &c.base {
            Some(b) if all.contains_key(b) => at.clone_from(b),
            _ => break,
        }
    }
    Ok(at)
}

impl Bundles {
    /// The remote that the user chose with `gm account use` or `--account`.
    fn chosen<'a>(&self, ctx: &'a Ctx) -> Option<&'a str> {
        ctx.config.providers.get(self.0.id)?.account.as_deref()
    }

    fn scheme(&self) -> &'static str {
        if self.0.id == "rclone-git" {
            ARCHIVE_SCHEME
        } else {
            SCHEME
        }
    }

    /// Accepts `remote/path`, `remote:path` and the complete address.
    fn address(&self, name: &str) -> Result<RemoteUrl> {
        let rest = name.split_once("://").map_or(name, |(_, r)| r);
        let rest = match rest.split_once(':') {
            Some((remote, path)) => format!("{remote}/{}", path.trim_start_matches('/')),
            None => rest.to_owned(),
        };
        if !rest.contains('/') {
            return Err(GmError::new(ErrorCode::Usage, "use <rclone remote>/<path>").target(name));
        }
        RemoteUrl::parse(&format!("{}://{rest}", self.scheme()), &[])
    }

    fn vis(&self, kind: &str) -> Visibility {
        // Encryption is what makes the copy private, wherever it is stored.
        match kind {
            "crypt" => Visibility::Private,
            _ if self.0.id == "filebase" => Visibility::Public,
            _ => Visibility::Unknown,
        }
    }
}

#[async_trait]
impl Provider for Bundles {
    fn descriptor(&self) -> &'static Descriptor {
        self.0
    }

    fn selects_accounts(&self) -> bool {
        self.0.id != "filebase"
    }

    async fn auth_status(&self, ctx: &Ctx) -> Result<AuthStatus> {
        let n = configured(ctx).await?.len();
        Ok(AuthStatus {
            authenticated: n > 0,
            account: None,
            managed_by: "rclone".into(),
            detail: Some(format!("{n} configured remote(s)")),
        })
    }

    async fn login(&self, ctx: &Ctx, token: Option<Secret>) -> Result<LoginOutcome> {
        refuse_token(self.0, token.as_ref())?;
        let cmd = rclone(ctx)?.arg("config");
        Ok(LoginOutcome::RunInteractive(match self.chosen(ctx) {
            Some(name) if self.0.id != "filebase" => {
                let at = with_login(&configured(ctx).await?, name)?;
                cmd.arg("reconnect").arg(format!("{at}:"))
            }
            _ => cmd,
        }))
    }

    async fn logout(&self, ctx: &Ctx) -> Result<String> {
        let name = self.chosen(ctx).ok_or_else(|| {
            GmError::new(ErrorCode::Usage, "rclone can hold many logins; choose one first").hint(format!(
                "run `gm account use {0} <remote>`; `gm account list {0}` shows the names",
                self.0.id
            ))
        })?;
        let at = with_login(&configured(ctx).await?, name)?;
        let cmd = rclone(ctx)?.args(["config", "disconnect"]).arg(format!("{at}:"));
        let out = cmd.output().await?;
        if out.stderr.contains("doesn't support Disconnect") {
            return Err(GmError::new(
                ErrorCode::Unsupported,
                "rclone cannot end the login of this kind of storage",
            )
            .target(at)
            .hint("withdraw the access of rclone on the website of the service"));
        }
        if !out.ok() {
            return Err(tool_error(self.0, "end the login", &out).target(at));
        }
        Ok(format!(
            "rclone ended the login of {at}. Its settings and the passwords of crypt remotes are still there; `gm auth login {}` connects it again.",
            self.0.id
        ))
    }

    async fn create_identity(&self, ctx: &Ctx, _new: &NewIdentity) -> Result<LoginOutcome> {
        Ok(LoginOutcome::RunInteractive(rclone(ctx)?.arg("config")))
    }

    async fn identities(&self, ctx: &Ctx) -> Result<Vec<Identity>> {
        Ok(configured(ctx)
            .await?
            .into_iter()
            .map(|(name, c)| {
                let active = self.chosen(ctx) == Some(name.as_str());
                identity(name, Some(c.kind), active)
            })
            .collect())
    }

    async fn export_identity(&self, ctx: &Ctx, to: &Path, _phrase: Option<&Secret>) -> Result<()> {
        let conf = std::fs::read(config_file(ctx).await?)
            .map_err(|e| GmError::new(ErrorCode::NotFound, "rclone has no settings yet").cause(e))?;
        write_secret(to, &conf)
    }

    async fn import_identity(&self, ctx: &Ctx, from: &Path, _new: &NewIdentity) -> Result<LoginOutcome> {
        let to = config_file(ctx).await?;
        if to.exists() {
            return Err(
                GmError::new(ErrorCode::Rejected, "this computer already has rclone settings")
                    .target(to.display().to_string())
                    .hint("they were not changed; copy the missing sections by hand"),
            );
        }
        let conf = std::fs::read(from)?;
        // An encrypted file has no readable sections, but says so in its first lines.
        if !conf.contains(&b'[') && !conf.starts_with(b"# Encrypted rclone configuration") {
            return Err(GmError::new(ErrorCode::Usage, "this is not an rclone.conf").target(from.display().to_string()));
        }
        if let Some(dir) = to.parent() {
            std::fs::create_dir_all(dir)?;
        }
        write_secret(&to, &conf)?;
        Ok(LoginOutcome::Done(self.auth_status(ctx).await?))
    }

    async fn create_repo(&self, ctx: &Ctx, r: &CreateRepo) -> Result<RepoInfo> {
        let url = self.address(&r.name)?;
        let remote = Remote::new(ctx, &url)?;
        let vis = self.vis(&remote.kind().await?);
        if r.visibility == Visibility::Private && vis != Visibility::Private {
            return Err(GmError::new(
                ErrorCode::VisibilityPolicy,
                "only a crypt remote keeps the data private",
            )
            .target(&r.name)
            .hint("create a crypt remote on top of this one with `rclone config`, and use that"));
        }
        if !remote.is_empty().await? {
            return Err(GmError::new(ErrorCode::Rejected, "this directory already has files").target(&r.name));
        }
        remote.make().await?;
        Ok(repo(&r.name, Some(url.as_str().into()), vis))
    }

    async fn list_repos(&self, ctx: &Ctx, limit: usize) -> Result<Vec<RepoInfo>> {
        let all = configured(ctx).await?;
        let archive = self.scheme() == ARCHIVE_SCHEME;
        let pattern = if archive { "repo-*.tar.gz" } else { MANIFEST };
        let mut found = BTreeMap::new();
        for (name, c) in &all {
            // Looking through every kind of storage could take hours.
            let wanted = match self.0.id {
                "filebase" => c.kind == "crypt" && on_s3(&all, name),
                "rclone" => c.kind == "crypt",
                _ => true,
            };
            if !wanted || found.len() >= limit {
                continue;
            }
            let cmd = rclone(ctx)?
                .args(["lsf", "-R", "--files-only", "--max-depth", "4", "--include", pattern])
                .arg(format!("{name}:"));
            let out = done(self.0, "look for repositories", cmd).await?.text();
            for dir in out.lines().filter_map(|l| l.rsplit_once('/')).map(|(d, _)| d) {
                found.insert((name.clone(), dir.to_owned()), self.vis(&c.kind));
            }
        }
        found
            .into_iter()
            .take(limit)
            .map(|((name, dir), vis)| {
                let short = format!("{name}/{dir}");
                Ok(repo(&short, Some(self.address(&short)?.as_str().into()), vis))
            })
            .collect()
    }

    async fn repo_info(&self, ctx: &Ctx, name: &str) -> Result<RepoInfo> {
        let url = self.address(name)?;
        let remote = Remote::new(ctx, &url)?;
        let vis = self.vis(&remote.kind().await?);
        let git = gm_core::git::Git::new(ctx, std::env::temp_dir())?;
        let refs = gm_core::stage::refs(ctx, &git, &url).await?;
        if refs.is_empty() {
            return Err(no_such_repo(self.0, name));
        }
        let mut info = repo(name, Some(url.as_str().into()), vis);
        info.default_branch =
            gm_core::stage::default_branch(&refs).map(|b| b.trim_start_matches("refs/heads/").to_owned());
        info.size_bytes = Some(remote.size().await?);
        Ok(info)
    }

    async fn visibility(&self, ctx: &Ctx, url: &RemoteUrl) -> Result<Visibility> {
        Ok(self.vis(&Remote::new(ctx, url)?.kind().await?))
    }

    fn repo_name(&self, url: &RemoteUrl) -> String {
        url.as_str().to_owned()
    }

    async fn diagnose(&self, ctx: &Ctx, _online: bool) -> Result<Vec<Step>> {
        let all = configured(ctx).await?;
        let crypt: Vec<&str> = all
            .iter()
            .filter(|(n, c)| c.kind == "crypt" && (self.0.id != "filebase" || on_s3(&all, n)))
            .map(|(n, _)| n.as_str())
            .collect();
        Ok(vec![if crypt.is_empty() {
            Step::todo(
                "crypt remote",
                "no encrypted remote is configured",
                "run `rclone config`: create the storage, then a remote of type crypt on top of it",
            )
        } else {
            Step::ok("crypt remote", crypt.join(", "))
        }])
    }
}
