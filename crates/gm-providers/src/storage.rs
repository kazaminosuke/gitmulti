//! File storage through rclone.

use crate::rclone::{LoginState, Storage};
use crate::*;
use async_trait::async_trait;
use gm_core::bundle_remote::{MANIFEST, Remote, SCHEME};
use gm_core::sealed;
use std::collections::BTreeMap;

struct Bundles(&'static Descriptor);

pub fn all() -> Vec<Arc<dyn Provider>> {
    [&RCLONE, &FILEBASE]
        .into_iter()
        .map(|d| Arc::new(Bundles(d)) as Arc<dyn Provider>)
        .collect()
}

const TOOL: Tool = Tool::new("rclone", "pacman -S rclone, or https://rclone.org/downloads/")
    // `listremotes --json` exists since 1.68.
    .version(&["version"], "1.68.0", "1.76.1");

/// Both keep whole repositories as files, with the same code.
const fn feature(c: Capability) -> Feature {
    match c {
        Capability::IdentityCreate => Feature::MOCK.note(
            "starts `rclone config`. `gm storage add` and `gm storage encrypt` do the same step by step, and so does the window",
        ),
        Capability::Login => Feature::MOCK.note(
            "starts `rclone config`, or `rclone config reconnect` for the remote that `gm account use` chose. `gm storage connect` needs only a browser",
        ),
        Capability::Logout => Feature::MOCK.note(
            "`rclone config disconnect` for the remote that `gm account use` chose; only some services can do it, and the settings stay",
        ),
        Capability::Identities => Feature::TOOL.note("the configured rclone remotes"),
        Capability::IdentityExport => {
            Feature::TOOL.note("copies rclone.conf, without which nobody can read a crypt remote. With a passphrase the file is encrypted in the format of age")
        }
        Capability::IdentityImport => Feature::TOOL.note("adds the remotes that this computer does not have, and changes no other"),
        Capability::RepoList => Feature::TOOL.note("looks up to four directories deep"),
        Capability::PrivateRepos => Feature::TOOL.note("only a crypt remote counts as private"),
        _ => Feature::TOOL,
    }
}

pub(crate) static RCLONE: Descriptor = Descriptor {
    id: "rclone",
    name: "rclone storage (crypt)",
    kind: Kind::Storage,
    maturity: Maturity::Stable,
    evidence: Evidence::LocalRoundTrip,
    default_enabled: true,
    public_only: false,
    permanent: false,
    evicts: false,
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
        "Back up rclone.conf separately with `gm account export rclone --to <file> --confirm-secret-export --passphrase-stdin`: its passwords are the only way to read the data.",
        "Google Drive needs a client ID of your own, because rclone retires the one that all its users share. See https://rclone.org/drive/#making-your-own-client-id",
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
    evicts: false,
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
        "On hold until the way of the backups through rclone is decided; docs/BACKUP_COMPARISON.md compares the ways.",
        "Configure an rclone S3 remote for the service and a crypt remote on top of it, then use the crypt remote.",
        "Without crypt, content pinned to IPFS is public and cannot be withdrawn.",
        "Tested with rclone's S3 client against an S3 server on this computer, not with Filebase.",
    ],
};

pub(crate) fn rclone(ctx: &Ctx) -> Result<Cmd> {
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
        RemoteUrl::parse(&format!("{SCHEME}://{rest}"), &[])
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

    async fn export_identity(&self, ctx: &Ctx, to: &Path, phrase: Option<&Secret>) -> Result<()> {
        let conf = std::fs::read(config_file(ctx).await?)
            .map_err(|e| GmError::new(ErrorCode::NotFound, "rclone has no settings yet").cause(e))?;
        write_secret(to, &crate::rclone::export_bytes(conf, phrase)?)
    }

    async fn exported(&self, ctx: &Ctx) -> Result<()> {
        crate::rclone::note_export(ctx).await
    }

    fn account_help(&self) -> Option<&'static str> {
        Some(
            "run `gm storage add <name> <type>` for the storage, and then `gm storage encrypt <new name> --on <name>`. For settings from another computer: `gm account import rclone --from <file>`",
        )
    }

    async fn check_identity(&self, _ctx: &Ctx, _new: &NewIdentity, from: Option<&Path>) -> Result<()> {
        let Some(from) = from else { return Ok(()) };
        // An encrypted file has no readable sections, but says so in its first lines.
        key_file(from, "an rclone.conf", |c| {
            sealed::is_sealed(c) || c.contains(&b'[') || c.starts_with(b"# Encrypted rclone configuration")
        })
    }

    async fn import_identity(&self, ctx: &Ctx, from: &Path, new: &NewIdentity) -> Result<LoginOutcome> {
        self.check_identity(ctx, new, Some(from)).await?;
        let mut conf = std::fs::read(from)?;
        if sealed::is_sealed(&conf) {
            let phrase = new.passphrase.as_ref().ok_or_else(|| {
                GmError::new(ErrorCode::Usage, "a passphrase protects this file")
                    .hint("enter the passphrase of the export, or add --passphrase-stdin")
            })?;
            conf = sealed::open(&conf, phrase)?;
        }
        let to = config_file(ctx).await?;
        if to.exists() {
            let done = crate::rclone::merge(ctx, &conf).await?;
            let names = |l: &[String]| if l.is_empty() { "-".into() } else { l.join(", ") };
            let mut status = self.auth_status(ctx).await?;
            status.detail = Some(format!(
                "added: {}. Not changed, because the name exists already: {}",
                names(&done.added),
                names(&done.skipped)
            ));
            return Ok(LoginOutcome::Done(status));
        }
        if let Some(dir) = to.parent() {
            std::fs::create_dir_all(dir)?;
        }
        write_secret(&to, &conf)?;
        Ok(LoginOutcome::Done(self.auth_status(ctx).await?))
    }

    fn check_create(&self, r: &CreateRepo) -> Result<()> {
        self.address(&r.name).map(drop)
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
            .hint("create a crypt remote on top of this one with `gm storage encrypt`, and use that"));
        }
        if !remote.is_empty().await? {
            return Err(GmError::new(ErrorCode::Rejected, "this directory already has files").target(&r.name));
        }
        remote.make().await?;
        Ok(repo(&r.name, Some(url.as_str().into()), vis))
    }

    async fn list_repos(&self, ctx: &Ctx, limit: usize) -> Result<Vec<RepoInfo>> {
        let all = configured(ctx).await?;
        let mut found = BTreeMap::new();
        for (name, c) in &all {
            // Looking through every kind of storage could take hours.
            let wanted = match self.0.id {
                "filebase" => c.kind == "crypt" && on_s3(&all, name),
                _ => c.kind == "crypt",
            };
            if !wanted || found.len() >= limit {
                continue;
            }
            let cmd = rclone(ctx)?
                .args(["lsf", "-R", "--files-only", "--max-depth", "4", "--include", MANIFEST])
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
        if crypt.is_empty() {
            return Ok(vec![Step::todo(
                "crypt remote",
                "no encrypted remote is configured",
                "run `gm storage add <name> <type>` for the storage, then `gm storage encrypt <new name> --on <name>`",
            )]);
        }
        let mut steps = vec![Step::ok("crypt remote", crypt.join(", "))];
        if self.0.id == "filebase" {
            return Ok(steps);
        }
        let list = crate::rclone::storages(ctx).await?;
        let names =
            |f: fn(&Storage) -> bool| -> Vec<&str> { list.iter().filter(|s| f(s)).map(|s| s.name.as_str()).collect() };
        let unsaved = names(|s| s.keys_saved == Some(false));
        if !unsaved.is_empty() {
            steps.push(Step::note(
                "key copy",
                format!("nobody saved the keys of {} yet; without them the stored data is lost", unsaved.join(", ")),
                "run `gm account export rclone --to <file> --confirm-secret-export --passphrase-stdin`, and keep the file on another device",
            ));
        }
        for name in names(|s| s.login == LoginState::Missing) {
            steps.push(Step::todo(
                "storage login",
                format!("nobody is logged in to {name}"),
                format!("run `gm storage connect {name}`"),
            ));
        }
        let shared = names(|s| s.shared_client);
        if !shared.is_empty() {
            steps.push(Step::note(
                "client ID",
                format!(
                    "{} uses the client ID of rclone, which is being retired",
                    shared.join(", ")
                ),
                format!(
                    "make one of your own as {} describes, and add the storage with it",
                    crate::rclone::DRIVE_GUIDE
                ),
            ));
        }
        Ok(steps)
    }
}
