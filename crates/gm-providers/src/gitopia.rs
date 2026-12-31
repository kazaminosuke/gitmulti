use crate::*;
use async_trait::async_trait;
use serde_json::Value;

pub struct Gitopia;

const RPC: &str = "https://gitopia.declab.pro:26625";

static D: Descriptor = Descriptor {
    id: "gitopia",
    name: "Gitopia",
    kind: Kind::Decentralized,
    maturity: Maturity::Experimental,
    evidence: Evidence::LocalRoundTrip,
    default_enabled: false,
    public_only: true,
    permanent: true,
    hosts: &[],
    schemes: &["gitopia"],
    homepage: "https://gitopia.com",
    tools: &[
        Tool::new(
            "git-gitopia",
            "https://docs.gitopia.com/git-remote-gitopia (one of the programs of git-remote-gitopia)",
        ),
        Tool::new("git-remote-gitopia", "https://docs.gitopia.com/git-remote-gitopia"),
        Tool::new("git-credential-gitopia", "installed together with git-remote-gitopia"),
        Tool::new(
            "gitopiad",
            "https://github.com/gitopia/gitopia/releases (creates and lists repositories)",
        ),
    ],
    token: None,
    limits: limits("unknown; every push is a transaction that costs LORE"),
    features: |c| match c {
        Capability::AuthStatus
        | Capability::Identities
        | Capability::IdentityCreate
        | Capability::RepoList
        | Capability::RepoInfo
        | Capability::Visibility => Feature::TOOL,
        Capability::Login => Feature::TOOL.note("a transaction that gives your key a user name on the chain"),
        Capability::RepoCreate => Feature::TOOL.note("a transaction that costs LORE"),
        Capability::IdentityExport | Capability::IdentityImport => {
            Feature::TOOL.note("the file is encrypted; pass its passphrase with --passphrase-stdin")
        }
        Capability::Logout => KEY_IS_ACCOUNT,
        Capability::PrivateRepos => Feature::impossible("the data is stored on a public blockchain"),
        Capability::Lfs => Feature::MOCK.note("uses the server that the Git helper names"),
        _ => Feature::MOCK,
    },
    notes: &[
        "Every push is a blockchain transaction that costs LORE tokens.",
        "The Git helper signs with the key that `git config --global gitopia.key` names.",
        "The Git helper keeps the addresses of the servers it chose in your global Git settings (gitopia.*).",
    ],
};

async fn setting(ctx: &Ctx, key: &str) -> Result<Option<String>> {
    // The helper reads its key from the global file only.
    let out = gm_core::git::Git::new(ctx, std::env::temp_dir())?
        .output(["config", "--global", "--get", &format!("gitopia.{key}")])
        .await?;
    Ok(Some(out.text().trim().to_owned()).filter(|v| out.ok() && !v.is_empty()))
}

/// The key ring of the Git helper. `gitopiad` has another one.
async fn keys(ctx: &Ctx, what: &str, args: &[&str], input: &str) -> Result<String> {
    let backend = setting(ctx, "backend").await?.unwrap_or_else(|| "os".into());
    let out = program(ctx, &D, "git-gitopia")?
        .arg("keys")
        .args(args)
        .args(["--keyring-backend", &backend])
        .stdin(input)
        // Some answers, such as an exported key, stand in standard error.
        .join_stderr()
        .output()
        .await?;
    // It ends with 0 in any case and writes this word only after a success.
    let text = out.text();
    match text.trim_end().strip_suffix("Done") {
        Some(t) if out.ok() => Ok(t.into()),
        _ => Err(tool_error(&D, what, &out)),
    }
}

async fn rpc(ctx: &Ctx) -> Result<String> {
    let own = setting(ctx, "tmAddr").await?;
    Ok(ctx.endpoint(D.id, own.as_deref().unwrap_or(RPC)))
}

/// A question to the chain. The program needs a directory for its settings and creates it.
async fn query(ctx: &Ctx, args: &[&str]) -> Result<Value> {
    let work = gm_core::fsutil::WorkDir::new(&ctx.paths.cache)?;
    let cmd = program(ctx, &D, "gitopiad")?
        .arg("query")
        .args(args)
        .args(["--output", "json", "--node", &rpc(ctx).await?, "--home"])
        .arg(work.path());
    tool_json(&D, &done(&D, "ask the network", cmd).await?)
}

/// Sends a transaction and waits until the chain has executed it.
async fn transact(ctx: &Ctx, what: &str, key: &str, args: &[&str]) -> Result<()> {
    let phrase = gm_core::paths::random_hex(16)?;
    let work = gm_core::fsutil::WorkDir::new(&ctx.paths.cache)?;
    // `gitopiad` cannot see the key ring of the Git helper. The key moves in encrypted form, and
    // the copy disappears with the directory.
    let armor = keys(ctx, "use the key", &["export", key], &format!("{phrase}\n")).await?;
    let file = work.path().join("key");
    write_secret(&file, armor_of(&armor)?.as_bytes())?;
    let answers = format!("{phrase}\n").repeat(4);
    let with = |c: Cmd| {
        c.args(["--keyring-backend", "file", "--home"])
            .arg(work.path())
            .stdin(answers.clone())
    };
    let import = program(ctx, &D, "gitopiad")?.args(["keys", "import", "gm"]).arg(&file);
    done(&D, "use the key", with(import)).await?;

    let node = rpc(ctx).await?;
    let chain = setting(ctx, "chainId").await?.unwrap_or_else(|| "gitopia".into());
    let price = setting(ctx, "gasPrices").await?.unwrap_or_else(|| "0.001ulore".into());
    // What the user wrote stands behind `--`.
    let (command, values) = args.split_first().expect("a command");
    let mut tx = program(ctx, &D, "gitopiad")?
        .args(["tx", "gitopia", command])
        .args([
            "--from",
            "gm",
            "--yes",
            "--output",
            "json",
            "--node",
            &node,
            "--chain-id",
            &chain,
        ])
        .args(["--gas", "auto", "--gas-adjustment", "1.8", "--gas-prices", &price]);
    if let Some(granter) = setting(ctx, "feeGranter").await? {
        tx = tx.args(["--fee-granter", &granter]);
    }
    let tx = tx.args(["--keyring-backend", "file", "--home"]).arg(work.path());
    let sent = tool_json(
        &D,
        &done(&D, what, tx.arg("--").args(values).stdin(answers.clone())).await?,
    )?;
    let refused = |v: &Value| {
        GmError::new(ErrorCode::Rejected, format!("the chain refused to {what}"))
            .cause(v["raw_log"].as_str().unwrap_or("no reason"))
            .target(D.id)
    };
    if sent["code"].as_u64() != Some(0) {
        return Err(refused(&sent));
    }
    // This only means that a node took it. The result stands in a later block.
    let hash = sent["txhash"].as_str().ok_or_else(|| unknown_format(&D))?;
    for _ in 0..30 {
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        match query(ctx, &["tx", hash]).await {
            Ok(v) if v["code"].as_u64() == Some(0) => return Ok(()),
            Ok(v) => return Err(refused(&v)),
            Err(e) if e.code == ErrorCode::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Err(
        GmError::new(ErrorCode::Timeout, "the chain did not execute the transaction in time")
            .target(hash)
            .hint("look at `gm repo list --provider gitopia` before you try again"),
    )
}

fn armor_of(text: &str) -> Result<String> {
    text.find("-----BEGIN")
        .map(|at| text[at..].trim_end().to_owned() + "\n")
        .ok_or_else(|| unknown_format(&D))
}

fn need_phrase(p: Option<&Secret>) -> Result<String> {
    match p.map(|p| p.expose()) {
        Some(p) if p.len() >= 8 && !p.contains('\n') => Ok(format!("{p}\n")),
        _ => Err(GmError::new(
            ErrorCode::Usage,
            "Gitopia encrypts the file and needs a passphrase of at least 8 characters",
        )
        .hint("pass it with --passphrase-stdin")),
    }
}

fn info(v: &Value, owner: &str) -> Option<RepoInfo> {
    let name = v["name"].as_str()?;
    let mut r = repo(
        format!("{owner}/{name}"),
        Some(format!("gitopia://{owner}/{name}")),
        Visibility::Public,
    );
    r.default_branch = v["defaultBranch"].as_str().filter(|b| !b.is_empty()).map(Into::into);
    Some(r)
}

/// The repositories of one owner. The program can only list all of them.
async fn owned(ctx: &Ctx, owner: &str) -> Result<Vec<RepoInfo>> {
    let address = if owner.starts_with("gitopia1") {
        owner.to_owned()
    } else {
        let v = query(ctx, &["gitopia", "show-whois", owner]).await?;
        let found = v
            .as_object()
            .and_then(|o| o.values().find_map(|w| w["address"].as_str()));
        found.ok_or_else(|| no_such_repo(&D, owner))?.to_owned()
    };
    let mut out = vec![];
    let mut next: Option<String> = None;
    loop {
        let mut args = vec!["gitopia", "list-repository", "--limit", "1000"];
        if let Some(k) = &next {
            args.extend(["--page-key", k]);
        }
        let v = query(ctx, &args).await?;
        let some = v["Repository"].as_array().ok_or_else(|| unknown_format(&D))?;
        out.extend(
            some.iter()
                .filter(|r| r["owner"]["id"] == address)
                .filter_map(|r| info(r, owner)),
        );
        next = v["pagination"]["next_key"]
            .as_str()
            .filter(|k| !k.is_empty())
            .map(Into::into);
        if next.is_none() {
            return Ok(out);
        }
    }
}

impl Gitopia {
    /// Name and address of the key with which the helper signs.
    async fn me(&self, ctx: &Ctx) -> Result<(String, String)> {
        let ids = self.identities(ctx).await?;
        ids.iter()
            .find(|i| i.active)
            .and_then(|i| Some((i.label.clone()?, i.id.clone())))
            .ok_or_else(|| {
                let e = GmError::new(ErrorCode::AuthRequired, "no Gitopia key is selected");
                match ids.first().and_then(|i| i.label.as_ref()) {
                    Some(name) => e.hint(format!("run `git config --global gitopia.key {name}`")),
                    None => e.hint("run `gm account create gitopia --name <name>`"),
                }
            })
    }
}

#[async_trait]
impl Provider for Gitopia {
    fn descriptor(&self) -> &'static Descriptor {
        &D
    }

    async fn auth_status(&self, ctx: &Ctx) -> Result<AuthStatus> {
        let ids = self.identities(ctx).await?;
        let mut s = key_status(&D, &ids);
        if let (false, Some(name)) = (s.authenticated, ids.first().and_then(|i| i.label.as_ref())) {
            s.detail = Some(format!(
                "a key exists, but the Git helper needs `git config --global gitopia.key {name}`"
            ));
        }
        Ok(s)
    }

    async fn login(&self, ctx: &Ctx, token: Option<Secret>) -> Result<LoginOutcome> {
        refuse_token(&D, token.as_ref())?;
        let (key, address) = self.me(ctx).await?;
        let registered = match query(ctx, &["gitopia", "show-user", &address]).await {
            Ok(_) => true,
            Err(e) if e.code == ErrorCode::NotFound => false,
            Err(e) => return Err(e),
        };
        if !registered {
            let user = match ctx.account(D.id).as_str() {
                "default" => key.clone(),
                a => a.to_owned(),
            };
            transact(ctx, "register the user", &key, &["create-user", &user, &user, "", ""]).await?;
        }
        Ok(LoginOutcome::Done(AuthStatus {
            authenticated: true,
            account: Some(address),
            managed_by: "git-gitopia".into(),
            detail: Some("registered on the chain".into()),
        }))
    }

    async fn identities(&self, ctx: &Ctx) -> Result<Vec<Identity>> {
        let text = keys(ctx, "list its keys", &["list", "--output", "json"], "").await?;
        // An empty key ring has a sentence instead of an empty list.
        if text.contains("No records were found") {
            return Ok(vec![]);
        }
        let all: Value = serde_json::from_str(text.trim()).map_err(|_| unknown_format(&D))?;
        let active = setting(ctx, "key").await?;
        Ok(all
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|k| {
                let name = k["name"].as_str()?;
                Some(identity(
                    k["address"].as_str()?,
                    Some(name.into()),
                    active.as_deref() == Some(name),
                ))
            })
            .collect())
    }

    async fn create_identity(&self, ctx: &Ctx, new: &NewIdentity) -> Result<LoginOutcome> {
        gm_core::paths::validate_name("key", need_name(new)?)?;
        let ids = self.identities(ctx).await?;
        if ids.iter().any(|i| i.label.as_ref() == Some(&new.name)) {
            return Err(GmError::new(ErrorCode::Rejected, "a key with this name already exists").target(&new.name));
        }
        // Without the option it would print the words from which anyone can make the key.
        keys(
            ctx,
            "create the key",
            &["add", &new.name, "--no-backup", "--output", "json"],
            "",
        )
        .await?;
        Ok(LoginOutcome::Done(self.auth_status(ctx).await?))
    }

    async fn import_identity(&self, ctx: &Ctx, from: &Path, new: &NewIdentity) -> Result<LoginOutcome> {
        gm_core::paths::validate_name("key", need_name(new)?)?;
        let phrase = need_phrase(new.passphrase.as_ref())?;
        let ids = self.identities(ctx).await?;
        if ids.iter().any(|i| i.label.as_ref() == Some(&new.name)) {
            return Err(GmError::new(ErrorCode::Rejected, "a key with this name already exists").target(&new.name));
        }
        let from = std::fs::canonicalize(from)?;
        keys(
            ctx,
            "import the key",
            &["import", &new.name, &from.to_string_lossy()],
            &phrase,
        )
        .await?;
        Ok(LoginOutcome::Done(self.auth_status(ctx).await?))
    }

    async fn export_identity(&self, ctx: &Ctx, to: &Path, phrase: Option<&Secret>) -> Result<()> {
        let phrase = need_phrase(phrase)?;
        let (key, _) = self.me(ctx).await?;
        let armor = keys(ctx, "export the key", &["export", &key], &phrase).await?;
        write_secret(to, armor_of(&armor)?.as_bytes())
    }

    async fn create_repo(&self, ctx: &Ctx, r: &CreateRepo) -> Result<RepoInfo> {
        let (owner, name) = check_repo_name(&r.name)?;
        need_public(&D, r)?;
        let (key, address) = self.me(ctx).await?;
        let owner = owner.unwrap_or(&address);
        let text = r.description.as_deref().unwrap_or("");
        transact(
            ctx,
            "create the repository",
            &key,
            &["create-repository", name, owner, text],
        )
        .await?;
        self.repo_info(ctx, &format!("{owner}/{name}")).await
    }

    async fn list_repos(&self, ctx: &Ctx, limit: usize) -> Result<Vec<RepoInfo>> {
        let (_, address) = self.me(ctx).await?;
        let mut all = owned(ctx, &address).await?;
        all.truncate(limit);
        Ok(all)
    }

    async fn repo_info(&self, ctx: &Ctx, name: &str) -> Result<RepoInfo> {
        let (owner, short) = check_repo_name(name)?;
        let owner = match owner {
            Some(o) => o.to_owned(),
            None => self.me(ctx).await?.1,
        };
        let full = format!("{owner}/{short}");
        owned(ctx, &owner)
            .await?
            .into_iter()
            .find(|r| r.name == full)
            .ok_or_else(|| no_such_repo(&D, name))
    }

    async fn visibility(&self, _ctx: &Ctx, _url: &RemoteUrl) -> Result<Visibility> {
        Ok(Visibility::Public)
    }

    fn repo_name(&self, url: &RemoteUrl) -> String {
        url.as_str().trim_start_matches("gitopia://").to_owned()
    }

    async fn diagnose(&self, ctx: &Ctx, online: bool) -> Result<Vec<Step>> {
        let mut steps = vec![];
        if std::env::var_os("GITOPIA_WALLET").is_some() {
            steps.push(Step::ok("wallet", "the Git helper uses the file in GITOPIA_WALLET"));
        }
        if online {
            let at = rpc(ctx).await?;
            steps.push(
                match query(ctx, &["gitopia", "list-repository", "--limit", "1"]).await {
                    Ok(_) => Step::ok("network", at),
                    Err(e) => Step::todo(
                        "network",
                        format!("{at} does not answer: {e}"),
                        "set providers.gitopia.endpoint to a working RPC address of the chain",
                    ),
                },
            );
        }
        Ok(steps)
    }
}
