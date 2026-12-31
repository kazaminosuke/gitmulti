use crate::*;
use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use k256::schnorr::{Signature, VerifyingKey, signature::hazmat::PrehashVerifier};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio_tungstenite::tungstenite::Message;

pub struct Nostr;

/// The relays that ngit itself uses when nothing is configured.
const RELAYS: &[&str] = &["wss://relay.ngit.dev", "wss://gitnostr.com"];
/// NIP-34: a repository announcement.
const ANNOUNCEMENT: u64 = 30617;

static D: Descriptor = Descriptor {
    id: "nostr",
    name: "ngit / Nostr / GRASP",
    kind: Kind::Decentralized,
    maturity: Maturity::Experimental,
    evidence: Evidence::ToolRun,
    default_enabled: false,
    public_only: true,
    hosts: &[],
    schemes: &["nostr", "grasp"],
    homepage: "https://ngit.dev",
    tools: &[
        Tool::new("ngit", "cargo install ngit, or https://ngit.dev/install").version(&["--version"], "3.0.0", "3.3.0"),
        Tool::new("git-remote-nostr", "installed together with ngit").version(&["--version"], "3.0.0", "3.3.0"),
    ],
    token: None,
    limits: limits("depends on the GRASP servers that store the repository"),
    features: |c| match c {
        Capability::AuthStatus
        | Capability::Identities
        | Capability::IdentityCreate
        | Capability::IdentityExport
        | Capability::IdentityImport
        | Capability::Logout => Feature::TOOL,
        Capability::Login => Feature::MOCK.note("starts `ngit account login -i`"),
        Capability::RepoList | Capability::RepoInfo => {
            Feature::SERVICE.note("asks the relays of ngit, or those in the Git setting nostr.relay-default-set")
        }
        Capability::Visibility => Feature::SERVICE,
        Capability::RepoCreate => Feature::MOCK.note("publishes events with `ngit init`"),
        Capability::Clone
        | Capability::Fetch
        | Capability::Push
        | Capability::ForcePush
        | Capability::BranchCreate
        | Capability::BranchDelete
        | Capability::Tags
        | Capability::Restore => Feature::MOCK,
        Capability::PrivateRepos => Feature::impossible(
            "relays and GRASP servers belong to strangers and events cannot be withdrawn, so gm treats all of them as public",
        ),
        Capability::Lfs => NO_LFS,
    },
    notes: &[
        "Events cannot be withdrawn: relays may keep and forward them.",
        "Your npub is public. The nsec is the identity itself; whoever has it is you, and nobody can reset it.",
        "gittr and other NIP-34 clients use the same repositories.",
    ],
};

fn hex_key(npub: &str) -> Result<String> {
    let bad = || GmError::new(ErrorCode::Usage, "not a Nostr public key (npub1...)").target(npub);
    let (hrp, bytes) = bech32::decode(npub).map_err(|_| bad())?;
    if hrp.as_str() != "npub" || bytes.len() != 32 {
        return Err(bad());
    }
    Ok(hex::encode(bytes))
}

/// The number of an event is the hash of its content, and the author signs that number.
fn genuine(e: &Value, author: &str) -> bool {
    let content = json!([0, e["pubkey"], e["created_at"], e["kind"], e["tags"], e["content"]]);
    let id = Sha256::digest(content.to_string());
    let check = || {
        let key = VerifyingKey::from_bytes(&hex::decode(author).ok()?).ok()?;
        let sig = Signature::try_from(hex::decode(e["sig"].as_str()?).ok()?.as_slice()).ok()?;
        key.verify_prehash(&id, &sig).ok()
    };
    e["pubkey"] == author && e["kind"] == ANNOUNCEMENT && e["id"] == hex::encode(id) && check().is_some()
}

/// Asks one relay for the announcements of `author`.
async fn ask(relay: &str, author: &str) -> std::result::Result<Vec<Value>, tokio_tungstenite::tungstenite::Error> {
    let (mut socket, _) = tokio_tungstenite::connect_async(relay).await?;
    let filter = json!(["REQ", "gm", { "kinds": [ANNOUNCEMENT], "authors": [author], "limit": 500 }]);
    socket.send(Message::text(filter.to_string())).await?;
    let mut events = vec![];
    // A relay that never ends must not fill the memory.
    while let Some(m) = socket.next().await {
        let Message::Text(text) = m? else { continue };
        let Ok(v) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        match v[0].as_str() {
            Some("EVENT") if v[1] == "gm" && genuine(&v[2], author) => events.push(v[2].clone()),
            Some("EOSE" | "CLOSED") => break,
            _ => {}
        }
        if events.len() >= 1000 {
            break;
        }
    }
    let _ = socket.close(None).await;
    Ok(events)
}

fn tag<'a>(e: &'a Value, name: &str) -> Option<&'a str> {
    e["tags"].as_array()?.iter().find(|t| t[0] == name)?[1].as_str()
}

/// The newest announcement of every repository of `npub`.
async fn announced(ctx: &Ctx, npub: &str) -> Result<Vec<(String, u64, RepoInfo)>> {
    let author = hex_key(npub)?;
    let own = gm_core::git::Git::new(ctx, std::env::temp_dir())?
        .config_get("nostr.relay-default-set")
        .await?
        .unwrap_or_default();
    let mut relays: Vec<String> = own
        .split([';', ',', ' '])
        .filter(|r| r.starts_with("wss://") || r.starts_with("ws://127.0.0.1:"))
        .map(Into::into)
        .collect();
    if relays.is_empty() {
        relays = RELAYS.iter().map(|r| (*r).to_owned()).collect();
    }
    let mut tasks = tokio::task::JoinSet::new();
    for relay in relays {
        let (author, wait) = (author.clone(), ctx.timeout());
        tasks.spawn(async move {
            let got = match tokio::time::timeout(wait, ask(&relay, &author)).await {
                Ok(Ok(e)) => Ok(e),
                Ok(Err(e)) => Err(e.to_string()),
                Err(_) => Err("no answer in time".into()),
            };
            (relay, got)
        });
    }
    let mut newest: std::collections::BTreeMap<String, (u64, RepoInfo)> = std::collections::BTreeMap::new();
    let (mut answered, mut problem) = (false, String::new());
    while let Some(r) = tasks.join_next().await {
        let (relay, got) = r.map_err(|e| GmError::new(ErrorCode::Internal, "a question stopped").cause(e))?;
        let events = match got {
            Ok(e) => e,
            Err(e) => {
                problem = format!("{relay}: {e}");
                continue;
            }
        };
        answered = true;
        for e in &events {
            let Some(id) = tag(e, "d").filter(|i| check_repo_name(i).is_ok()) else {
                continue;
            };
            let at = e["created_at"].as_u64().unwrap_or(0);
            if newest.get(id).is_some_and(|(t, _)| *t >= at) {
                continue;
            }
            // The relay in the address tells others where to look.
            let hint = relay
                .strip_prefix("wss://")
                .map(|h| h.trim_end_matches('/'))
                .filter(|h| !h.contains('/'))
                .map_or(String::new(), |h| format!("{h}/"));
            let mut info = repo(
                format!("{npub}/{id}"),
                Some(format!("nostr://{npub}/{hint}{id}")),
                Visibility::Public,
            );
            info.web_url = tag(e, "web").filter(|w| w.starts_with("https://")).map(Into::into);
            newest.insert(id.into(), (at, info));
        }
    }
    if !answered {
        return Err(GmError::new(ErrorCode::Network, "no Nostr relay answered")
            .cause(problem)
            .hint("choose other relays with `git config --global nostr.relay-default-set <wss://...>`"));
    }
    Ok(newest.into_iter().map(|(id, (at, i))| (id, at, i)).collect())
}

impl Nostr {
    async fn me(&self, ctx: &Ctx) -> Result<String> {
        self.identities(ctx)
            .await?
            .into_iter()
            .find(|i| i.active)
            .map(|i| i.id)
            .ok_or_else(|| {
                GmError::new(ErrorCode::AuthRequired, "ngit has no active account")
                    .hint("run `gm account create nostr` or `gm auth login nostr`")
            })
    }
}

#[async_trait]
impl Provider for Nostr {
    fn descriptor(&self) -> &'static Descriptor {
        &D
    }

    async fn auth_status(&self, ctx: &Ctx) -> Result<AuthStatus> {
        Ok(key_status(&D, &self.identities(ctx).await?))
    }

    async fn login(&self, ctx: &Ctx, token: Option<Secret>) -> Result<LoginOutcome> {
        refuse_token(&D, token.as_ref())?;
        Ok(LoginOutcome::RunInteractive(
            tool_cmd(ctx, &D)?.args(["account", "login", "-i"]),
        ))
    }

    async fn logout(&self, ctx: &Ctx) -> Result<String> {
        // The key itself stays, because it is the identity.
        let cmd = tool_cmd(ctx, &D)?.args(["account", "logout", "--keep-credentials", "--json"]);
        done(&D, "log out", cmd).await?;
        Ok("ngit no longer uses this account by itself. Its key is still stored.".into())
    }

    async fn identities(&self, ctx: &Ctx) -> Result<Vec<Identity>> {
        let cmd = tool_cmd(ctx, &D)?.args(["account", "whoami", "--json", "--offline"]);
        let out = cmd.output().await?;
        if !out.ok() {
            let e = tool_error(&D, "read the accounts", &out);
            return match e.code {
                ErrorCode::AuthRequired | ErrorCode::NotFound => Ok(vec![]),
                _ => Err(e),
            };
        }
        Ok(tool_json(&D, &out)?["accounts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| {
                Some(identity(
                    a["npub"].as_str()?,
                    a["name"].as_str().map(Into::into),
                    a["active"] == true,
                ))
            })
            .collect())
    }

    async fn create_identity(&self, ctx: &Ctx, new: &NewIdentity) -> Result<LoginOutcome> {
        // ngit keeps several accounts, but makes a new one active.
        refuse_second(&D, &self.identities(ctx).await?)?;
        let cmd = tool_cmd(ctx, &D)?.args(["account", "create", "--name", need_name(new)?]);
        let cmd = cmd.args(["--offline", "--secret-storage", "auto", "--json"]);
        done(&D, "create the account", cmd).await?;
        Ok(LoginOutcome::Done(self.auth_status(ctx).await?))
    }

    async fn import_identity(&self, ctx: &Ctx, from: &Path, _new: &NewIdentity) -> Result<LoginOutcome> {
        refuse_second(&D, &self.identities(ctx).await?)?;
        let cmd = tool_cmd(ctx, &D)?
            .args(["account", "login", "--offline", "--json", "--nsec-file"])
            .arg(from);
        done(&D, "import the account", cmd).await?;
        Ok(LoginOutcome::Done(self.auth_status(ctx).await?))
    }

    async fn export_identity(&self, ctx: &Ctx, to: &Path, _phrase: Option<&Secret>) -> Result<()> {
        let cmd = tool_cmd(ctx, &D)?.args(["account", "export-keys", "--secret"]);
        let out = done(&D, "export the account", cmd).await?;
        let text = Secret::new(out.text());
        let key = text
            .expose()
            .split(|c: char| !c.is_ascii_alphanumeric())
            .find(|w| w.starts_with("nsec1"))
            .ok_or_else(|| unknown_format(&D))?;
        write_secret(to, format!("{key}\n").as_bytes())
    }

    async fn create_repo(&self, ctx: &Ctx, r: &CreateRepo) -> Result<RepoInfo> {
        let (_, name) = check_repo_name(&r.name)?;
        need_public(&D, r)?;
        let mut cmd = tool_cmd(ctx, &D)?
            .args(["init", "--name", name, "--public", "--defaults", "--json"])
            .cwd(need_dir(&D, r)?);
        if let Some(text) = &r.description {
            cmd = cmd.args(["--description", text]);
        }
        let v = tool_json(&D, &done(&D, "create the repository", cmd).await?)?;
        let url = find_url(&v).ok_or_else(|| unknown_format(&D))?;
        Ok(repo(&r.name, Some(url), Visibility::Public))
    }

    async fn list_repos(&self, ctx: &Ctx, limit: usize) -> Result<Vec<RepoInfo>> {
        let all = announced(ctx, &self.me(ctx).await?).await?;
        Ok(all.into_iter().take(limit).map(|(_, _, i)| i).collect())
    }

    async fn repo_info(&self, ctx: &Ctx, name: &str) -> Result<RepoInfo> {
        // nostr://<npub>/<relay>/<name>, <npub>/<name> or <name>
        let path = name.split_once("://").map_or(name, |(_, p)| p);
        let parts: Vec<&str> = path.split('/').collect();
        let id = parts.last().copied().unwrap_or("");
        let npub = match parts.first() {
            Some(p) if parts.len() > 1 => (*p).to_owned(),
            _ => self.me(ctx).await?,
        };
        announced(ctx, &npub)
            .await?
            .into_iter()
            .find(|(i, _, _)| i == id)
            .map(|(_, _, i)| i)
            .ok_or_else(|| no_such_repo(&D, name))
    }

    async fn visibility(&self, _ctx: &Ctx, _url: &RemoteUrl) -> Result<Visibility> {
        Ok(Visibility::Public)
    }

    fn repo_name(&self, url: &RemoteUrl) -> String {
        url.as_str().to_owned()
    }
}

/// The address stands in different fields, depending on whether the repository is new.
fn find_url(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if s.starts_with("nostr://") => Some(s.clone()),
        Value::Array(a) => a.iter().find_map(find_url),
        Value::Object(o) => o.values().find_map(find_url),
        _ => None,
    }
}
