use crate::*;
use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use gm_core::http::{Api, Auth};
use k256::schnorr::{
    Signature, SigningKey, VerifyingKey,
    signature::hazmat::{PrehashSigner, PrehashVerifier},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio_tungstenite::tungstenite::Message;

pub struct Nostr;

/// The relays that ngit itself uses when nothing is configured.
const RELAYS: &[&str] = &["wss://relay.ngit.dev", "wss://gitnostr.com"];
/// NIP-34: a repository announcement.
const ANNOUNCEMENT: u64 = 30617;
/// NIP-42: the answer to a relay that asks who is there.
const WHO: u64 = 22242;
/// The part of GRASP that describes servers for private repositories.
const PRIVATE_SERVER: &str = "GRASP-08";
const MAX_SERVERS: usize = 10;
/// How `ngit init` ends in a repository without the branches that it pushes.
const NOTHING_TO_PUSH: &str = "tried to push main or master branch but they dont exist yet";
/// Git and environment settings of ngit.
const RELAY_SET: (&str, &str) = ("nostr.relay-default-set", "NGIT_RELAY_DEFAULT_SET");
const SERVER_SET: (&str, &str) = ("nostr.grasp-default-set", "NGIT_GRASP_DEFAULT_SET");

static D: Descriptor = Descriptor {
    id: "nostr",
    name: "ngit / Nostr / GRASP",
    kind: Kind::Decentralized,
    maturity: Maturity::Experimental,
    evidence: Evidence::ServiceRoundTrip,
    default_enabled: false,
    public_only: false,
    permanent: true,
    evicts: false,
    hosts: &[],
    schemes: &["nostr", "grasp"],
    homepage: "https://ngit.dev",
    tools: &[
        Tool::new(
            "ngit",
            "the official programs from https://ngit.dev/install, or cargo install ngit",
        )
        .version(&["--version"], "3.0.0", "3.3.0"),
        Tool::new("git-remote-nostr", "installed together with ngit").version(&["--version"], "3.0.0", "3.3.0"),
    ],
    token: None,
    limits: limits("depends on the GRASP servers that store the repository"),
    features: |c| {
        match c {
        Capability::AuthStatus
        | Capability::Identities
        | Capability::IdentityCreate
        | Capability::IdentityExport
        | Capability::IdentityImport
        | Capability::Logout => Feature::TOOL,
        Capability::Login => Feature::MOCK.note("starts `ngit account login -i`"),
        Capability::RepoList | Capability::RepoInfo => {
            Feature::SERVICE.note("asks the relays of ngit, or those in the Git settings nostr.relay-default-set and nostr.grasp-default-set")
        }
        Capability::Visibility => {
            Feature::SERVICE.note("a repository is private when its announcement says so and its servers refuse strangers")
        }
        Capability::RepoCreate => Feature::SERVICE.note("publishes the announcement with `ngit init`, but no commits"),
        Capability::Clone
        | Capability::Fetch
        | Capability::Push
        | Capability::BranchCreate
        | Capability::Tags
        | Capability::Restore => Feature::SERVICE,
        // Nobody can take anything back from a permanent network, so this was not tried there.
        Capability::ForcePush | Capability::BranchDelete => Feature::TOOL,
        Capability::PrivateRepos => Feature::TOOL.note(
            "needs a server with GRASP-08 in the Git setting nostr.grasp-default-set; whoever runs it can read everything",
        ),
        Capability::Lfs => NO_LFS,
    }
    },
    notes: &[
        "Tested with ngit 3.3.0 and an ngit-grasp server on this computer, with and without GRASP-08.",
        "After a push gm asks the Git servers of a public repository which of them have the commits.",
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

/// The number of an event is the hash of its content.
fn event_id(author: &str, at: &Value, kind: &Value, tags: &Value, content: &Value) -> [u8; 32] {
    Sha256::digest(json!([0, author, at, kind, tags, content]).to_string()).into()
}

/// The author signs the number of an event.
fn genuine(e: &Value, author: &str) -> bool {
    let id = event_id(author, &e["created_at"], &e["kind"], &e["tags"], &e["content"]);
    let check = || {
        let key = VerifyingKey::from_bytes(hex::decode(author).ok()?.as_slice().try_into().ok()?).ok()?;
        let sig = Signature::try_from(hex::decode(e["sig"].as_str()?).ok()?.as_slice()).ok()?;
        key.verify_prehash(&id, &sig).ok()
    };
    e["pubkey"] == author && e["kind"] == ANNOUNCEMENT && e["id"] == hex::encode(id) && check().is_some()
}

/// Proves to one relay who asks. The proof names the relay and its question, so nobody can use
/// it anywhere else.
fn proof(key: &SigningKey, relay: &str, challenge: &str) -> Option<Value> {
    let author = hex::encode(key.verifying_key().to_bytes());
    let at = json!(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_secs()
    );
    let tags = json!([["relay", relay], ["challenge", challenge]]);
    let id = event_id(&author, &at, &json!(WHO), &tags, &json!(""));
    let sig: Signature = key.sign_prehash(&id).ok()?;
    Some(
        json!({ "id": hex::encode(id), "pubkey": author, "created_at": at, "kind": WHO,
        "tags": tags, "content": "", "sig": hex::encode(sig.to_bytes()) }),
    )
}

enum Heard {
    Events(Vec<Value>),
    /// The relay answers only to members.
    Closed(String),
}

/// Asks one relay for the announcements of `author`.
async fn ask(
    relay: &str,
    author: &str,
    key: Option<&SigningKey>,
) -> std::result::Result<Heard, tokio_tungstenite::tungstenite::Error> {
    let (mut socket, _) = tokio_tungstenite::connect_async(relay).await?;
    let filter = json!(["REQ", "gm", { "kinds": [ANNOUNCEMENT], "authors": [author], "limit": 500 }]);
    socket.send(Message::text(filter.to_string())).await?;
    let (mut events, mut challenge, mut proved) = (vec![], None, false);
    // A relay that never ends must not fill the memory.
    while let Some(m) = socket.next().await {
        let Message::Text(text) = m? else { continue };
        let Ok(v) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        match v[0].as_str() {
            Some("AUTH") => challenge = v[1].as_str().map(str::to_owned),
            Some("EVENT") if v[1] == "gm" && genuine(&v[2], author) => events.push(v[2].clone()),
            Some("EOSE") => break,
            Some("CLOSED") => {
                let why = v[2].as_str().unwrap_or("").to_owned();
                let answer = match (key, &challenge) {
                    (Some(k), Some(c)) if !proved && why.starts_with("auth-required") => proof(k, relay, c),
                    _ => None,
                };
                let Some(answer) = answer else {
                    let _ = socket.close(None).await;
                    return Ok(Heard::Closed(why));
                };
                proved = true;
                socket.send(Message::text(json!(["AUTH", answer]).to_string())).await?;
                socket.send(Message::text(filter.to_string())).await?;
            }
            _ => {}
        }
        if events.len() >= 1000 {
            break;
        }
    }
    let _ = socket.close(None).await;
    Ok(Heard::Events(events))
}

fn tags<'a>(e: &'a Value, name: &'a str) -> impl Iterator<Item = &'a str> {
    let all = e["tags"].as_array().into_iter().flatten();
    all.filter(move |t| t[0] == name)
        .flat_map(|t| t.as_array().into_iter().flatten().skip(1))
        .filter_map(Value::as_str)
}

/// Only encrypted connections, except to this computer.
fn relay_url(s: &str) -> Option<String> {
    let url = match s.split_once("://") {
        None => format!("wss://{s}"),
        Some(("https", rest)) => format!("wss://{rest}"),
        Some(("http", rest)) => format!("ws://{rest}"),
        Some(_) => s.to_owned(),
    };
    let same = url.replacen("ws", "http", 1);
    gm_core::http::validate_endpoint(&same).ok()?;
    Some(url.trim_end_matches('/').to_owned())
}

/// A list in the settings of ngit, which reads the environment first.
async fn setting(git: &gm_core::git::Git, (key, variable): (&str, &str)) -> Result<Vec<String>> {
    let text = match std::env::var(variable).ok().filter(|v| !v.trim().is_empty()) {
        Some(v) => v,
        None => git.config_get(key).await?.unwrap_or_default(),
    };
    Ok(text
        .split([';', ',', ' '])
        .filter(|s| !s.is_empty())
        .map(Into::into)
        .collect())
}

/// Where a repository is announced: `nostr://<npub>/<relay>/<name>` or `nostr://naddr1...`.
struct Address {
    npub: String,
    id: String,
    relays: Vec<String>,
}

fn decode_percent(s: &str) -> Option<String> {
    let (mut out, mut bytes) = (vec![], s.bytes());
    while let Some(b) = bytes.next() {
        out.push(match b {
            b'%' => {
                let two = [bytes.next()?, bytes.next()?];
                u8::from_str_radix(std::str::from_utf8(&two).ok()?, 16).ok()?
            }
            b => b,
        });
    }
    String::from_utf8(out).ok()
}

impl Address {
    fn parse(name: &str) -> Option<Self> {
        let path = name.split_once("://").map_or(name, |(_, p)| p);
        // `user@` chooses an SSH key.
        let path = path.split_once('@').map_or(path, |(_, p)| p);
        if path.starts_with("naddr1") {
            return Self::from_naddr(path.split(['/', '?']).next()?);
        }
        let parts: Vec<String> = path.split('/').map(decode_percent).collect::<Option<_>>()?;
        let (npub, rest) = parts.split_first()?;
        let (id, relays) = rest.split_last()?;
        hex_key(npub).ok()?;
        Some(Self {
            npub: npub.clone(),
            id: id.clone(),
            // A protocol such as `ssh` may stand between them.
            relays: relays.iter().filter(|r| r.contains(['.', ':'])).cloned().collect(),
        })
    }

    /// NIP-19: fields with a type, a length and a value.
    fn from_naddr(text: &str) -> Option<Self> {
        let (hrp, bytes) = bech32::decode(text).ok()?;
        let (mut id, mut author, mut relays) = (None, None, vec![]);
        let mut rest = bytes.as_slice();
        while let [kind, len, tail @ ..] = rest {
            let value = tail.get(..usize::from(*len))?;
            rest = &tail[usize::from(*len)..];
            match kind {
                0 => id = String::from_utf8(value.to_vec()).ok(),
                1 => relays.extend(String::from_utf8(value.to_vec())),
                2 if value.len() == 32 => author = Some(value.to_vec()),
                _ => {}
            }
        }
        let npub = bech32::encode::<bech32::Bech32>(bech32::Hrp::parse("npub").ok()?, &author?).ok()?;
        (hrp.as_str() == "naddr").then_some(Self { npub, id: id?, relays })
    }
}

/// The newest announcement of one repository.
struct Announced {
    id: String,
    at: u64,
    private: bool,
    servers: Vec<String>,
    info: RepoInfo,
}

impl Announced {
    fn read(npub: &str, relay: &str, e: &Value) -> Option<Self> {
        let id = tags(e, "d").next().filter(|i| check_repo_name(i).is_ok())?;
        // The relay in the address tells others where to look.
        let hint = match relay.strip_prefix("wss://") {
            Some(h) if !h.contains('/') => h.to_owned(),
            _ => gm_core::http::segment(relay),
        };
        let private = tags(e, "private").next() == Some("true");
        let mut info = repo(
            format!("{npub}/{id}"),
            Some(format!("nostr://{npub}/{hint}/{id}")),
            if private {
                Visibility::Unknown
            } else {
                Visibility::Public
            },
        );
        info.web_url = tags(e, "web")
            .next()
            .filter(|w| w.starts_with("https://"))
            .map(Into::into);
        Some(Self {
            id: id.into(),
            at: e["created_at"].as_u64().unwrap_or(0),
            private,
            servers: tags(e, "clone").map(Into::into).collect(),
            info,
        })
    }

    /// The announcement only asks for privacy. What the servers answer to a stranger decides.
    async fn check(mut self) -> Self {
        if self.private {
            self.info.visibility = seen_by_strangers(&self.servers).await;
        }
        self
    }
}

async fn seen_by_strangers(servers: &[String]) -> Visibility {
    // The list comes from whoever wrote the announcement, so it cannot make gm ask any number.
    let mut all_refused = (1..=MAX_SERVERS).contains(&servers.len());
    for s in servers.iter().take(MAX_SERVERS) {
        let answer = match Api::new(s, Auth::None) {
            Ok(a) => a.ask("/info/refs?service=git-upload-pack", "*/*").await.ok(),
            Err(_) => None,
        };
        match answer {
            Some((200, _)) => return Visibility::Public,
            Some((401 | 403 | 404, _)) => {}
            _ => all_refused = false,
        }
    }
    if all_refused {
        Visibility::Private
    } else {
        Visibility::Unknown
    }
}

/// ngit creates "private" repositories on any server, also where everybody can read them.
async fn need_private_servers(servers: &[String]) -> Result<()> {
    let how = "set servers that support GRASP-08 with `git config --global nostr.grasp-default-set <https://...>`, or use --public";
    if servers.is_empty() {
        return Err(GmError::new(
            ErrorCode::InvalidConfig,
            "no server for private Nostr repositories is configured; the usual ones are public",
        )
        .hint(how));
    }
    for s in servers {
        let base = relay_url(s)
            .ok_or_else(|| GmError::new(ErrorCode::InvalidConfig, "not an address of a GRASP server").target(s))?
            .replacen("ws", "http", 1);
        let (_, body) = Api::new(&base, Auth::None)?.ask("/", "application/nostr+json").await?;
        let about: Value = serde_json::from_slice(&body).unwrap_or_default();
        let list = about["supported_grasps"].as_array();
        if !list.is_some_and(|l| l.iter().any(|g| g == PRIVATE_SERVER)) {
            return Err(GmError::new(
                ErrorCode::VisibilityPolicy,
                "this server does not say that it keeps repositories private (GRASP-08)",
            )
            .target(s)
            .hint(how));
        }
    }
    Ok(())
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
                    .hint("run `gm account create nostr --name <public name>` or `gm auth login nostr`")
            })
    }

    async fn nsec(&self, ctx: &Ctx) -> Result<Secret> {
        let cmd = tool_cmd(ctx, &D)?.args(["account", "export-keys", "--secret"]);
        let out = done(&D, "export the account", cmd).await?;
        let text = Secret::new(out.text());
        text.expose()
            .split(|c: char| !c.is_ascii_alphanumeric())
            .find(|w| w.starts_with("nsec1"))
            .map(Secret::new)
            .ok_or_else(|| unknown_format(&D))
    }

    /// The newest announcement of every repository of `npub`.
    async fn announced(&self, ctx: &Ctx, npub: &str, more: &[String]) -> Result<Vec<Announced>> {
        let author = hex_key(npub)?;
        let git = gm_core::git::Git::new(ctx, std::env::current_dir()?)?;
        let mut names = setting(&git, RELAY_SET).await?;
        if names.is_empty() {
            names = RELAYS.iter().map(|r| (*r).to_owned()).collect();
        }
        // Private repositories are announced only by the servers that hold them.
        names.extend(setting(&git, SERVER_SET).await?);
        // An address comes from somebody else, so it cannot make gm ask any number of servers.
        names.extend(more.iter().take(5).cloned());
        let relays: std::collections::BTreeSet<String> = names.iter().filter_map(|r| relay_url(r)).collect();

        let (mut newest, mut closed) = (std::collections::BTreeMap::new(), vec![]);
        let (mut answered, mut problem) = (false, String::new());
        let mut key = None;
        let mut todo: Vec<String> = relays.into_iter().collect();
        // A second round for relays that want to know who asks. The key is not touched before.
        for round in 0..2 {
            let mut tasks = tokio::task::JoinSet::new();
            for relay in std::mem::take(&mut todo) {
                let (author, key, wait) = (author.clone(), key.clone(), ctx.timeout());
                tasks.spawn(async move {
                    let got = match tokio::time::timeout(wait, ask(&relay, &author, key.as_ref())).await {
                        Ok(Ok(e)) => Ok(e),
                        Ok(Err(e)) => Err(e.to_string()),
                        Err(_) => Err("no answer in time".into()),
                    };
                    (relay, got)
                });
            }
            while let Some(r) = tasks.join_next().await {
                let (relay, got) = r.map_err(|e| GmError::new(ErrorCode::Internal, "a question stopped").cause(e))?;
                let events = match got {
                    Ok(Heard::Events(e)) => e,
                    Ok(Heard::Closed(why)) => {
                        problem = format!("{relay}: {why}");
                        if why.starts_with("auth-required") {
                            closed.push(relay);
                        }
                        continue;
                    }
                    Err(e) => {
                        problem = format!("{relay}: {e}");
                        continue;
                    }
                };
                answered = true;
                for a in events.iter().filter_map(|e| Announced::read(npub, &relay, e)) {
                    if newest.get(&a.id).is_none_or(|b: &Announced| b.at < a.at) {
                        newest.insert(a.id.clone(), a);
                    }
                }
            }
            if round > 0 || closed.is_empty() {
                break;
            }
            // Without a key here, such as with a remote signer, these relays stay closed.
            let Ok(secret) = self.nsec(ctx).await else { break };
            key = bech32::decode(secret.expose())
                .ok()
                .and_then(|(_, b)| SigningKey::from_bytes(b.as_slice().try_into().ok()?).ok());
            todo = std::mem::take(&mut closed);
        }
        if !answered {
            return Err(GmError::new(ErrorCode::Network, "no Nostr relay answered")
                .cause(problem)
                .hint("choose other relays with `git config --global nostr.relay-default-set <wss://...>`"));
        }
        Ok(newest.into_values().collect())
    }

    async fn find(&self, ctx: &Ctx, name: &str) -> Result<Option<Announced>> {
        let at = match Address::parse(name) {
            Some(a) => a,
            None if name.contains("://") => {
                return Err(GmError::new(
                    ErrorCode::InvalidUrl,
                    "gm cannot read the owner and the name of the repository from this address",
                )
                .target(name)
                .hint("use nostr://<npub>/<relay>/<name>, as `gm repo info` prints it"));
            }
            None => {
                check_repo_name(name)?;
                Address {
                    npub: self.me(ctx).await?,
                    id: name.into(),
                    relays: vec![],
                }
            }
        };
        let all = self.announced(ctx, &at.npub, &at.relays).await?;
        Ok(match all.into_iter().find(|a| a.id == at.id) {
            Some(a) => Some(a.check().await),
            None => None,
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

    fn account_help(&self) -> Option<&'static str> {
        Some(
            "run `gm account create nostr --name <public name>`, or `gm account import nostr --from <file with an nsec key>` for an existing one. `gm auth login nostr` starts the login of ngit, which can also use a remote signer",
        )
    }

    async fn check_identity(&self, ctx: &Ctx, new: &NewIdentity, from: Option<&Path>) -> Result<()> {
        // ngit keeps several accounts, but makes a new one active.
        refuse_second(&D, &self.identities(ctx).await?)?;
        match from {
            Some(from) => key_file(from, "a file with an nsec key", has_nsec),
            None => need_name(new).map(drop),
        }
    }

    async fn create_identity(&self, ctx: &Ctx, new: &NewIdentity) -> Result<LoginOutcome> {
        self.check_identity(ctx, new, None).await?;
        let cmd = tool_cmd(ctx, &D)?.args(["account", "create", "--name", need_name(new)?]);
        let cmd = cmd.args(["--offline", "--secret-storage", "auto", "--json"]);
        done(&D, "create the account", cmd).await?;
        Ok(LoginOutcome::Done(self.auth_status(ctx).await?))
    }

    async fn import_identity(&self, ctx: &Ctx, from: &Path, new: &NewIdentity) -> Result<LoginOutcome> {
        self.check_identity(ctx, new, Some(from)).await?;
        let cmd = tool_cmd(ctx, &D)?
            .args(["account", "login", "--offline", "--json", "--nsec-file"])
            .arg(from);
        done(&D, "import the account", cmd).await?;
        Ok(LoginOutcome::Done(self.auth_status(ctx).await?))
    }

    async fn export_identity(&self, ctx: &Ctx, to: &Path, _phrase: Option<&Secret>) -> Result<()> {
        let key = self.nsec(ctx).await?;
        write_secret(to, format!("{}\n", key.expose()).as_bytes())
    }

    fn check_create(&self, r: &CreateRepo) -> Result<()> {
        check_repo_name(&r.name)?;
        is_private(&D, r)?;
        need_dir(&D, r).map(drop)
    }

    async fn create_repo(&self, ctx: &Ctx, r: &CreateRepo) -> Result<RepoInfo> {
        self.check_create(r)?;
        let (_, name) = check_repo_name(&r.name)?;
        let private = is_private(&D, r)?;
        let own = gm_core::git::Repo::discover(ctx, need_dir(&D, r)?).await?;
        let root = own
            .git
            .ok(["rev-parse", "--verify", "HEAD^{commit}"])
            .await
            .map_err(|e| {
                GmError::new(ErrorCode::NotARepository, "the repository has no commit yet")
                    .cause(e)
                    .hint("Nostr recognises a repository by its first commit; make one and try again")
            })?;
        let servers = setting(&own.git, SERVER_SET).await?;
        if private {
            need_private_servers(&servers).await?;
        }
        // `ngit init` would write a new announcement over the one that exists.
        let me = self.me(ctx).await?;
        if self.announced(ctx, &me, &[]).await?.iter().any(|a| a.id == name) {
            return Err(GmError::new(ErrorCode::Rejected, "the repository already exists").target(name));
        }

        // `ngit init` also pushes the branch `main` or `master`, and nobody would have scanned it.
        // So it runs in a repository that has neither and only borrows the commits.
        let work = gm_core::fsutil::WorkDir::new(&ctx.paths.cache)?;
        let dir = work.path().join("repo");
        let git = gm_core::git::Git::new(ctx, work.path())?;
        let branch = "--initial-branch=gmulti-create";
        git.ok(["init", "--quiet", "--template=", branch, "repo"]).await?;
        let objects = own
            .git
            .ok(["rev-parse", "--path-format=absolute", "--git-path", "objects"])
            .await?;
        std::fs::write(dir.join(".git/objects/info/alternates"), format!("{objects}\n"))?;
        let git = gm_core::git::Git::new(ctx, &dir)?;
        git.ok(["update-ref", "refs/heads/gmulti-create", &root]).await?;
        let mut cmd = tool_cmd(ctx, &D)?
            .args(["--signer", &me, "init", "--name", name, "--identifier", name])
            .arg(if private { "--private" } else { "--public" })
            .args(["--defaults", "--json"])
            .cwd(&dir);
        // Settings of the user's repository do not reach the other one.
        for (set, list) in [
            (SERVER_SET, &servers),
            (RELAY_SET, &setting(&own.git, RELAY_SET).await?),
        ] {
            if !list.is_empty() {
                cmd = cmd.env(set.1, list.join(";"));
            }
        }
        if let Some(text) = &r.description {
            cmd = cmd.args(["--description", text]);
        }
        let out = cmd.output().await?;
        let url = git.config_get("remote.origin.url").await?;
        // Its last step is the push, which has nothing to do here.
        let finished = out.ok() || out.text().contains(NOTHING_TO_PUSH) || out.stderr.contains(NOTHING_TO_PUSH);
        let Some(url) = url.filter(|u| finished && u.starts_with("nostr://")) else {
            return Err(if out.ok() {
                unknown_format(&D)
            } else {
                tool_error(&D, "create the repository", &out)
            });
        };
        let mut made = repo(&r.name, Some(url.clone()), Visibility::Public);
        if private {
            // The servers show the announcement only after the first push, so gm asks for the
            // repository itself.
            let there: Vec<String> = servers
                .iter()
                .filter_map(|s| Some(format!("{}/{me}/{name}.git", relay_url(s)?.replacen("ws", "http", 1))))
                .collect();
            made.visibility = seen_by_strangers(&there).await;
            if made.visibility == Visibility::Public {
                return Err(GmError::new(
                    ErrorCode::VisibilityPolicy,
                    "the repository was created, but its server shows it to everybody; nothing was sent there",
                )
                .target(url)
                .hint(
                    "use another server; the empty repository stays there, because nobody can withdraw an announcement",
                ));
            }
        }
        Ok(made)
    }

    async fn list_repos(&self, ctx: &Ctx, limit: usize) -> Result<Vec<RepoInfo>> {
        let all = self.announced(ctx, &self.me(ctx).await?, &[]).await?;
        let mut out = vec![];
        for a in all.into_iter().take(limit) {
            out.push(a.check().await.info);
        }
        Ok(out)
    }

    async fn repo_info(&self, ctx: &Ctx, name: &str) -> Result<RepoInfo> {
        let found = self.find(ctx, name).await?;
        found.map(|a| a.info).ok_or_else(|| no_such_repo(&D, name))
    }

    async fn visibility(&self, ctx: &Ctx, url: &RemoteUrl) -> Result<Visibility> {
        let found = self.find(ctx, url.as_str()).await?;
        Ok(found.map_or(Visibility::Unknown, |a| a.info.visibility))
    }

    /// The state on the relays says what the repository should be. Whether a server has the commits
    /// only the server itself can tell.
    async fn replication(&self, ctx: &Ctx, url: &RemoteUrl, _announce: bool) -> Result<Replication> {
        let Some(found) = self.find(ctx, url.as_str()).await? else {
            return Ok(Replication::new(
                CopyState::Waiting,
                "the relays do not show the repository yet",
            ));
        };
        if found.private {
            return Ok(Replication::new(
                CopyState::Unknown,
                "the helper reported success; the servers of a private repository do not answer strangers",
            ));
        }
        let (_work, git) = gm_core::git::Git::scratch(ctx).await?;
        let expected = git.ls_remote(url.as_str()).await?;
        let servers: Vec<&String> = found.servers.iter().take(MAX_SERVERS).collect();
        let (mut asked, mut have) = (0, 0);
        for s in &servers {
            let Ok(at) = RemoteUrl::parse(s, &[]) else { continue };
            // The addresses come from the network. They get no credential.
            if at.scheme != "https" {
                continue;
            }
            asked += 1;
            let there = anonymous_refs(ctx, &at).await?.unwrap_or_default();
            have += usize::from(!expected.is_empty() && expected.iter().all(|(n, o)| there.get(n) == Some(o)));
        }
        if asked == 0 {
            return Ok(Replication::new(
                CopyState::Unknown,
                "the relays show the repository, but none of its Git servers can be asked over HTTPS",
            ));
        }
        let detail = format!("{have} of {} Git server(s) show all branches and tags", servers.len());
        let state = if have > 0 { CopyState::Sent } else { CopyState::Waiting };
        Ok(Replication::new(state, detail).copies(have))
    }

    /// Older logins of ngit left the private key in the settings of Git. Only names are read.
    async fn diagnose(&self, ctx: &Ctx, _online: bool) -> Result<Vec<Step>> {
        let git = gm_core::git::Git::new(ctx, std::env::current_dir()?)?;
        let out = git
            .output([
                "config",
                "--show-scope",
                "--name-only",
                "--get-regexp",
                r"^nostr\..*(nsec|nbunksec)$",
            ])
            .await?;
        Ok(match out.text().lines().next() {
            Some(found) => vec![Step::note(
                "key",
                format!(
                    "the Git settings hold a private key in plain text ({})",
                    found.replace('\t', ": ")
                ),
                "docs/AUTH.md explains how to move it into the credential store without showing it",
            )],
            None => vec![],
        })
    }

    async fn read_back(&self, _ctx: &Ctx, _url: &RemoteUrl, work: &Path) -> Result<ReadBack> {
        // ngit remembers what relays said.
        let empty = work.join("ngit").to_string_lossy().into_owned();
        Ok(ReadBack::Restore(vec![("XDG_CACHE_HOME".into(), empty)]))
    }

    fn repo_name(&self, url: &RemoteUrl) -> String {
        url.as_str().to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NPUB: &str = "npub10elfcs4fr0l0r8af98jlmgdh9c8tcxjvz9qkw038js35mp4dma8qzvjptg";

    #[test]
    fn addresses_have_an_owner_a_name_and_relays() {
        let read = |s: &str| Address::parse(s).map(|a| (a.npub == NPUB, a.id, a.relays));
        let one = |r: &[&str]| Some((true, "demo".to_owned(), r.iter().map(|r| (*r).to_owned()).collect()));
        assert_eq!(read(&format!("nostr://{NPUB}/demo")), one(&[]));
        assert_eq!(read(&format!("{NPUB}/demo")), one(&[]));
        assert_eq!(
            read(&format!("nostr://{NPUB}/relay.example/demo")),
            one(&["relay.example"])
        );
        let long = format!("nostr://key@{NPUB}/ssh/ws%3A%2F%2F127.0.0.1%3A1/demo");
        assert_eq!(read(&long), one(&["ws://127.0.0.1:1"]));
        let bad = [
            format!("nostr://{NPUB}"),
            "nostr://npub1x/demo".into(),
            format!("nostr://{NPUB}/%zz"),
        ];
        for b in bad {
            assert_eq!(read(&b), None, "{b}");
        }

        let mut fields = b"\x00\x04demo\x01\x0dwss://a.invalid\x02\x20".to_vec();
        fields[7] = 15;
        fields.extend(bech32::decode(NPUB).unwrap().1);
        fields.extend([3, 4, 0, 0, 0x77, 0x99]);
        let naddr = |b: &[u8]| {
            let hrp = bech32::Hrp::parse("naddr").unwrap();
            format!("nostr://{}", bech32::encode::<bech32::Bech32>(hrp, b).unwrap())
        };
        assert_eq!(read(&naddr(&fields)), one(&["wss://a.invalid"]));
        // The last field says that it is longer than the rest.
        assert_eq!(read(&naddr(&fields[..fields.len() - 1])), None);
    }

    #[test]
    fn only_relays_with_encryption_are_asked() {
        assert_eq!(relay_url("a.invalid/").as_deref(), Some("wss://a.invalid"));
        assert_eq!(relay_url("https://a.invalid").as_deref(), Some("wss://a.invalid"));
        assert_eq!(relay_url("ws://127.0.0.1:1").as_deref(), Some("ws://127.0.0.1:1"));
        for bad in [
            "ws://a.invalid",
            "http://a.invalid",
            "file:///etc",
            "wss://u:p@a.invalid",
        ] {
            assert_eq!(relay_url(bad), None, "{bad}");
        }
    }
}
