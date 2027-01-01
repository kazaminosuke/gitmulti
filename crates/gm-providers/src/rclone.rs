//! Storage that rclone knows: list it, add it, log in, encrypt it and save its keys.
//!
//! rclone does all of this itself. gm only asks it through its own interface for programs, over a
//! socket in a private directory, so that no password is ever an argument. rclone opens the browser
//! for a login and keeps the result in its own settings. Until a new storage is complete it exists
//! only in temporary settings, so a login that somebody gives up leaves nothing behind.

use crate::storage::{RCLONE, rclone};
use crate::*;
use gm_core::fsutil::{WorkDir, read_json, write_json};
use gm_core::{http, sealed};
use serde_json::{Map, Value, json};
use sha2::Digest;
use std::collections::BTreeMap;
use std::time::Duration;

/// How to get a client ID of one's own. rclone names this page too.
pub const DRIVE_GUIDE: &str = "https://rclone.org/drive/#making-your-own-client-id";
pub const DRIVE_CONSOLE: &str = "https://console.developers.google.com/";
pub const TIERS: &str = "https://rclone.org/tiers/";

/// One question of a storage type.
#[derive(Debug, Clone, Serialize)]
pub struct Field {
    pub name: String,
    /// What rclone says about it, in English.
    pub help: String,
    pub required: bool,
    /// Must not be an argument or be shown.
    pub secret: bool,
    pub advanced: bool,
    pub default: String,
    pub choices: Vec<Choice>,
    /// The values of the field `provider` for which rclone wants it, such as `AWS,Ceph` or `!AWS`.
    pub only_for: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Choice {
    pub value: String,
    pub help: String,
}

impl Field {
    /// Whether the field belongs to the chosen service of a storage type with many, such as S3.
    pub fn applies(&self, service: &str) -> bool {
        match self.only_for.as_deref() {
            None | Some("") => true,
            Some(list) => match list.strip_prefix('!') {
                Some(not) => !not.split(',').any(|s| s == service),
                None => list.split(',').any(|s| s == service),
            },
        }
    }
}

/// A storage type.
#[derive(Debug, Clone, Serialize)]
pub struct StorageKind {
    pub name: String,
    pub description: String,
    /// From 1, the best, to 5. Older versions of rclone do not say it.
    pub tier: Option<u8>,
    /// A person logs in with a browser.
    pub browser_login: bool,
    /// It only changes another storage, such as crypt.
    pub wraps: bool,
    pub fields: Vec<Field>,
}

fn parse_kind(p: &Value) -> Option<StorageKind> {
    let text = |v: &Value| v.as_str().unwrap_or("").to_owned();
    if p["Hide"] == true {
        return None;
    }
    let options = p["Options"].as_array()?;
    let has = |n: &str| options.iter().any(|o| o["Name"] == n);
    let fields = options
        .iter()
        // rclone fills these itself.
        .filter(|o| o["Hide"].as_u64().unwrap_or(0) == 0)
        .filter(|o| o["Name"] != "token")
        .map(|o| {
            let name = text(&o["Name"]);
            let secret = o["IsPassword"] == true || o["Sensitive"] == true && is_secret_name(&name);
            Field {
                help: text(&o["Help"]).trim().to_owned(),
                required: o["Required"] == true,
                secret,
                advanced: o["Advanced"] == true,
                default: text(&o["DefaultStr"]),
                choices: choices(o),
                only_for: o["Provider"].as_str().map(Into::into),
                name,
            }
        })
        .collect();
    Some(StorageKind {
        name: text(&p["Name"]),
        description: text(&p["Description"]),
        tier: p["Overview"]["Tier"]
            .as_str()
            .and_then(|t| t.strip_prefix("Tier "))
            .and_then(|t| t.parse().ok()),
        browser_login: has("token") && has("auth_url"),
        wraps: p["Overview"]["Virtual"] == true || has("upstreams"),
        fields,
    })
}

fn choices(option: &Value) -> Vec<Choice> {
    let text = |v: &Value| v.as_str().unwrap_or("").to_owned();
    option["Examples"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|e| Choice {
            value: text(&e["Value"]),
            help: text(&e["Help"]),
        })
        .collect()
}

/// rclone also marks names and hosts, which are private but open no door.
fn is_secret_name(name: &str) -> bool {
    [
        "pass",
        "secret",
        "key",
        "token",
        "2fa",
        "credential",
        "grant",
        "sas",
        "connection",
        "cookie",
        "otp",
    ]
    .iter()
    .any(|w| name.contains(w))
}

/// Every storage type of the installed rclone, by name.
pub async fn kinds(ctx: &Ctx) -> Result<Vec<StorageKind>> {
    let out = done(
        &RCLONE,
        "list its storage types",
        rclone(ctx)?.args(["config", "providers"]),
    )
    .await?;
    let all = tool_json(&RCLONE, &out)?;
    let mut kinds: Vec<_> = all
        .as_array()
        .ok_or_else(|| unknown_format(&RCLONE))?
        .iter()
        .filter_map(parse_kind)
        .collect();
    kinds.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(kinds)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LoginState {
    /// The storage has no login of its own, or its passwords are settings.
    NotNeeded,
    Missing,
    Present,
}

/// A configured remote, without anything secret.
#[derive(Debug, Clone, Serialize)]
pub struct Storage {
    pub name: String,
    pub kind: String,
    pub tier: Option<u8>,
    /// A remote of type crypt: what is stored through it can be read only with its keys.
    pub encrypted: bool,
    /// The remote below and the directory there.
    pub on: Option<(String, String)>,
    pub login: LoginState,
    /// Google Drive without a client ID of one's own, which Google's limits will stop.
    pub shared_client: bool,
    /// Whether a copy of the present keys was exported. `None`: it has no keys.
    pub keys_saved: Option<bool>,
}

async fn dump(ctx: &Ctx, config: Option<&Path>) -> Result<Map<String, Value>> {
    let mut cmd = rclone(ctx)?.args(["config", "dump"]);
    if let Some(c) = config {
        cmd = cmd.arg("--config").arg(c);
    }
    let out = cmd.output().await?;
    if !out.ok() {
        return Err(explain("read its settings", out.stderr));
    }
    match tool_json(&RCLONE, &out)? {
        Value::Object(all) => Ok(all),
        _ => Err(unknown_format(&RCLONE)),
    }
}

/// The remote and the directory of `name:directory`, if `name` is configured. Anything else may
/// hold a password.
fn below(all: &Map<String, Value>, v: &Value) -> Option<(String, String)> {
    let (name, path) = v["remote"].as_str()?.split_once(':')?;
    all.contains_key(name).then(|| (name.to_owned(), path.to_owned()))
}

fn has_text(v: &Value) -> bool {
    v.as_str().is_some_and(|s| !s.is_empty())
}

fn describe(all: &Map<String, Value>, kinds: &[StorageKind], exported: &[String]) -> Vec<Storage> {
    all.iter()
        .map(|(name, v)| {
            let kind = v["type"].as_str().unwrap_or("").to_owned();
            let known = kinds.iter().find(|k| k.name == kind);
            let other_login = ["service_account_file", "service_account_credentials", "env_auth"]
                .iter()
                .any(|f| has_text(&v[*f]) && v[*f] != "false");
            let by_browser = known.is_some_and(|k| k.browser_login) && !other_login;
            Storage {
                tier: known.and_then(|k| k.tier),
                encrypted: kind == "crypt",
                on: below(all, v),
                login: match by_browser {
                    false => LoginState::NotNeeded,
                    true if has_text(&v["token"]) => LoginState::Present,
                    true => LoginState::Missing,
                },
                shared_client: kind == "drive" && by_browser && !has_text(&v["client_id"]),
                keys_saved: (kind == "crypt").then(|| exported.contains(&fingerprint(name, v))),
                name: name.clone(),
                kind,
            }
        })
        .collect()
}

/// Every configured remote, by name.
pub async fn storages(ctx: &Ctx) -> Result<Vec<Storage>> {
    let all = dump(ctx, None).await?;
    if all.is_empty() {
        return Ok(vec![]);
    }
    Ok(describe(&all, &kinds(ctx).await?, &exported(ctx)))
}

/// Stands for the keys of a crypt remote. rclone stores them with a random start, so the value says
/// nothing about them.
fn fingerprint(name: &str, v: &Value) -> String {
    let mut lines: Vec<String> = v
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, v)| format!("\n{k}={}", v.as_str().unwrap_or_default()))
        .collect();
    lines.sort();
    let mut h = sha2::Sha256::new();
    h.update(name);
    for l in &lines {
        h.update(l);
    }
    hex::encode(h.finalize())
}

fn export_record(ctx: &Ctx) -> PathBuf {
    ctx.paths.state.join("rclone-exports.json")
}

fn exported(ctx: &Ctx) -> Vec<String> {
    read_json(&export_record(ctx)).ok().flatten().unwrap_or_default()
}

/// Remembers that a person has a copy of the present keys.
pub(crate) async fn note_export(ctx: &Ctx) -> Result<()> {
    let all = dump(ctx, None).await?;
    let keys: Vec<String> = all
        .iter()
        .filter(|(_, v)| v["type"] == "crypt")
        .map(|(n, v)| fingerprint(n, v))
        .collect();
    write_json(&export_record(ctx), &keys)
}

/// Turns a message of rclone into a cause that a person can do something about.
fn explain(what: &str, message: String) -> GmError {
    let s = message.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| s.contains(w));
    let (code, hint) = if has(&[
        "unable to decrypt configuration",
        "password not set",
        "config is encrypted",
        "configuration password",
        "invalid_password",
    ]) {
        (
            ErrorCode::AuthRequired,
            "a password of its own protects rclone.conf; set RCLONE_PASSWORD_COMMAND or RCLONE_CONFIG_PASS for gm, as https://rclone.org/docs/#configuration-encryption describes",
        )
    } else if has(&["address already in use"]) {
        (
            ErrorCode::Locked,
            "another login of rclone waits for the browser; finish or close it, then try again",
        )
    } else if has(&[
        "deleted_client",
        "disabled_client",
        "unauthorized_client",
        "invalid_client",
    ]) {
        (
            ErrorCode::AuthFailed,
            "the service refused the client ID; check it, or make one of your own as https://rclone.org/drive/#making-your-own-client-id describes",
        )
    } else if has(&[
        "empty token found",
        "invalid_grant",
        "token expired",
        "couldn't fetch token",
        "maybe token expired",
    ]) {
        (
            ErrorCode::AuthRequired,
            "the login has ended or was withdrawn; log in again with `gm storage connect <name>`",
        )
    } else if has(&["cancelled", "access_denied"]) {
        (ErrorCode::Cancelled, "the login was not finished; nothing was saved")
    } else if http::out_of_reach(&message) || has(&["no such host", "dial tcp", "timeout"]) {
        (ErrorCode::Network, http::OUT_OF_REACH)
    } else if has(&["quota", "insufficient storage", "storagequotaexceeded"]) {
        (
            ErrorCode::LimitExceeded,
            "the storage is full, or its plan allows no more",
        )
    } else if has(&[
        "unauthorized",
        "401",
        "403",
        "accessdenied",
        "permission denied",
        "unable to authenticate",
        "signaturedoesnotmatch",
        "invalidaccesskeyid",
    ]) {
        (
            ErrorCode::AuthFailed,
            "the storage refused the login; check the user name, the password or the keys",
        )
    } else {
        (
            ErrorCode::ExternalToolFailed,
            "the message of rclone says what is wrong; `rclone config` can also change every setting",
        )
    };
    GmError::new(code, format!("rclone could not {what}"))
        .cause(message)
        .hint(hint)
}

/// `rclone rcd`, which ends together with this value.
struct Daemon {
    socket: PathBuf,
    child: tokio::process::Child,
    work: WorkDir,
}

impl Daemon {
    /// `own`: with empty settings of its own instead of those of the user.
    async fn start(ctx: &Ctx, own: bool) -> Result<Self> {
        // In memory, if the system offers that.
        let base = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .map_or_else(|| ctx.paths.cache.clone(), |p| p.join("gmulti"));
        let work = WorkDir::new(&base)?;
        let socket = work.path().join("rc");
        let log = work.path().join("log");
        let mut cmd = rclone(ctx)?
            .arg("rcd")
            .arg("--rc-addr")
            .arg(format!("unix://{}", socket.display()))
            .arg("--rc-no-auth");
        if own {
            cmd = cmd.arg("--config").arg(work.path().join("rclone.conf"));
        }
        let child = cmd
            .command()
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::fs::File::create(&log)?)
            .spawn()?;
        let mut d = Self { socket, child, work };
        for _ in 0..200 {
            if d.socket.exists() && d.call("rc/noop", json!({})).await.is_ok() {
                return Ok(d);
            }
            if d.child.try_wait()?.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let said = std::fs::read_to_string(d.work.path().join("log")).unwrap_or_default();
        Err(explain("start its interface for programs", said))
    }

    async fn call(&self, path: &str, body: Value) -> Result<Value> {
        // A person may need a while for a login.
        let limit = Duration::from_secs(900);
        let (status, answer) = http::ask_program(&self.socket, path, &body, limit).await?;
        if status == 200 {
            return Ok(answer);
        }
        // The answer also repeats the request with its passwords. Only the message goes on.
        let said = answer["error"].as_str().unwrap_or("unknown error").to_owned();
        Err(explain("do this", said))
    }

    /// Like `call`, and tells the address of a login as soon as rclone waits for the browser.
    async fn call_with_login(&self, path: &str, body: Value, tell: &Tell) -> Result<Value> {
        let mut answer = std::pin::pin!(self.call(path, body));
        let mut told = false;
        loop {
            tokio::select! {
                done = &mut answer => return done,
                () = tokio::time::sleep(Duration::from_millis(300)), if !told => {
                    if let Ok(s) = self.call("config/oauthstatus", json!({})).await
                        && let Some(url) = s["authUrl"].as_str().filter(|u| !u.is_empty())
                    {
                        tell(url);
                        told = true;
                    }
                }
            }
        }
    }

    async fn write(&self, name: &str, v: &Value) -> Result<()> {
        let kind = v["type"].as_str().unwrap_or("").to_owned();
        let mut parameters = v.as_object().cloned().unwrap_or_default();
        parameters.remove("type");
        // What it would ask now has been answered before, and the settings are written already.
        let request = json!({ "name": name, "type": kind, "parameters": parameters,
            "opt": { "nonInteractive": true, "noObscure": true } });
        self.call("config/create", request).await.map(drop)
    }
}

/// Gets the address that a person has to open when rclone could not open the browser.
pub type Tell = dyn Fn(&str) + Send + Sync;

#[derive(Debug, Clone, Default)]
pub struct NewStorage {
    pub name: String,
    pub kind: String,
    pub fields: BTreeMap<String, Secret>,
    /// Use the client ID that all users of rclone share, although it is being retired.
    pub shared_client: bool,
}

/// What rclone wants to know before it can go on.
#[derive(Debug, Clone, Serialize)]
pub struct Question {
    pub name: String,
    pub help: String,
    pub secret: bool,
    pub default: String,
    pub choices: Vec<Choice>,
    /// Why the last answer was not accepted.
    pub error: Option<String>,
    #[serde(skip)]
    state: String,
}

pub enum Progress {
    /// The storage is in the settings of rclone.
    Done,
    Ask(Box<Question>),
}

/// A storage that is being added, or a login that is being renewed.
pub struct Setup {
    ctx: Ctx,
    daemon: Daemon,
    name: String,
    kind: String,
    shared_client: bool,
    /// The name may exist already.
    renews: bool,
}

/// The names that an address of a backup can hold. rclone itself allows more.
fn check_name(name: &str) -> Result<()> {
    let ok = name.bytes().next().is_some_and(|b| b.is_ascii_alphanumeric())
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'+'));
    if ok {
        return Ok(());
    }
    Err(GmError::new(ErrorCode::Usage, "invalid name for a storage")
        .target(name)
        .hint("use letters, digits, '-', '_', '.' and '+', starting with a letter or digit"))
}

fn check_free(all: &Map<String, Value>, name: &str) -> Result<()> {
    check_name(name)?;
    // rclone would replace it without a word.
    if all.contains_key(name) {
        return Err(
            GmError::new(ErrorCode::Rejected, "rclone already has a remote with this name")
                .target(name)
                .hint("it was not changed; choose another name"),
        );
    }
    Ok(())
}

fn no_remote(name: &str) -> GmError {
    GmError::new(ErrorCode::NotFound, "rclone has no remote with this name")
        .target(name)
        .hint("`gm storage list` shows the names")
}

impl Setup {
    /// Adds a storage. Nothing is written to the user's settings before rclone has every answer.
    pub async fn add(ctx: &Ctx, new: &NewStorage, tell: &Tell) -> Result<(Self, Progress)> {
        check_free(&dump(ctx, None).await?, &new.name)?;
        let kinds = kinds(ctx).await?;
        let kind = kinds.iter().find(|k| k.name == new.kind).ok_or_else(|| {
            GmError::new(ErrorCode::NotFound, "rclone has no such storage type")
                .target(&new.kind)
                .hint("`gm storage kinds` lists them")
        })?;
        let service = new.fields.get("provider").map_or("", Secret::expose);
        for f in &kind.fields {
            let given = new.fields.get(&f.name).is_some_and(|v| !v.is_empty());
            if f.required && !f.advanced && f.applies(service) && f.default.is_empty() && !given {
                return Err(GmError::new(ErrorCode::Usage, "a field is missing").target(&f.name));
            }
        }
        if let Some(wrong) = new.fields.keys().find(|k| !kind.fields.iter().any(|f| f.name == **k)) {
            return Err(GmError::new(ErrorCode::Usage, "this storage type has no such field").target(wrong));
        }
        let own_login = ["client_id", "service_account_file", "env_auth"].iter().any(|f| {
            new.fields
                .get(*f)
                .is_some_and(|v| !v.is_empty() && v.expose() != "false")
        });
        if kind.name == "drive" && !own_login && !new.shared_client {
            return Err(shared_client_error());
        }
        let setup = Self {
            ctx: ctx.clone(),
            daemon: Daemon::start(ctx, true).await?,
            name: new.name.clone(),
            kind: new.kind.clone(),
            shared_client: new.shared_client,
            renews: false,
        };
        let parameters: Map<String, Value> = new
            .fields
            .iter()
            .filter(|(_, v)| !v.is_empty())
            .map(|(k, v)| (k.clone(), json!(v.expose())))
            .collect();
        let request = json!({ "name": new.name, "type": new.kind, "parameters": parameters,
            "opt": { "nonInteractive": true, "obscure": true } });
        let answer = setup.daemon.call_with_login("config/create", request, tell).await?;
        let progress = setup.go_on(answer, tell).await?;
        Ok((setup, progress))
    }

    /// Logs in again with the settings that exist.
    pub async fn connect(ctx: &Ctx, name: &str, tell: &Tell) -> Result<(Self, Progress)> {
        let all = dump(ctx, None).await?;
        // A crypt remote only stands on top of the one that has the login.
        let mut at = name.to_owned();
        for _ in 0..8 {
            match all.get(&at).and_then(|v| below(&all, v)) {
                Some((next, _)) => at = next,
                None => break,
            }
        }
        let old = all.get(&at).ok_or_else(|| no_remote(name))?;
        let kind = old["type"].as_str().unwrap_or("").to_owned();
        if !kinds(ctx).await?.iter().any(|k| k.name == kind && k.browser_login) {
            return Err(GmError::new(
                ErrorCode::Unsupported,
                "this kind of storage has no login with a browser",
            )
            .target(at)
            .hint("its password or keys are settings; add the storage again under another name if they changed"));
        }
        let setup = Self {
            ctx: ctx.clone(),
            daemon: Daemon::start(ctx, true).await?,
            name: at,
            kind,
            shared_client: !has_text(&old["client_id"]),
            renews: true,
        };
        setup.daemon.write(&setup.name, old).await?;
        let request = json!({ "name": setup.name, "parameters": {},
            "opt": { "nonInteractive": true, "noObscure": true } });
        let answer = setup.daemon.call_with_login("config/update", request, tell).await?;
        let progress = setup.go_on(answer, tell).await?;
        Ok((setup, progress))
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub async fn answer(&self, q: &Question, answer: &Secret, tell: &Tell) -> Result<Progress> {
        let next = self.reply(&q.state, answer.expose(), tell).await?;
        self.go_on(next, tell).await
    }

    async fn reply(&self, state: &str, result: &str, tell: &Tell) -> Result<Value> {
        let request = json!({ "name": self.name, "parameters": {},
            "opt": { "nonInteractive": true, "continue": true, "state": state, "result": result } });
        self.daemon.call_with_login("config/update", request, tell).await
    }

    /// Answers what has only one sensible answer, and hands the rest to a person.
    async fn go_on(&self, mut answer: Value, tell: &Tell) -> Result<Progress> {
        for _ in 0..50 {
            let state = answer["State"].as_str().unwrap_or("").to_owned();
            let o = &answer["Option"];
            if state.is_empty() {
                self.save().await?;
                return Ok(Progress::Done);
            }
            let text = |v: &Value| v.as_str().unwrap_or("").to_owned();
            let q = Question {
                name: text(&o["Name"]),
                help: text(&o["Help"]).trim().to_owned(),
                secret: o["IsPassword"] == true || o["Sensitive"] == true,
                default: text(&o["DefaultStr"]),
                choices: choices(o),
                error: Some(text(&answer["Error"])).filter(|e| !e.is_empty()),
                state,
            };
            let Some(known) = self.obvious(&q, o["Type"] == "bool")? else {
                return Ok(Progress::Ask(Box::new(q)));
            };
            if let Some(e) = q.error {
                return Err(explain("finish the login", e));
            }
            answer = self.reply(&q.state, &known, tell).await?;
        }
        Err(unknown_format(&RCLONE))
    }

    fn obvious(&self, q: &Question, yes_or_no: bool) -> Result<Option<String>> {
        Ok(match q.name.as_str() {
            // rclone opens the browser of this computer.
            "config_is_local" | "config_refresh_token" => Some("true".into()),
            "config_shared_client_id" if self.shared_client => Some("true".into()),
            "config_shared_client_id" => return Err(shared_client_error()),
            _ if yes_or_no => Some(q.default.clone()),
            _ if q.choices.len() == 1 => Some(q.choices[0].value.clone()),
            _ if q.choices.is_empty() && !q.default.is_empty() && !q.secret => Some(q.default.clone()),
            _ => None,
        })
    }

    /// Copies the finished settings to those of the user.
    async fn save(&self) -> Result<()> {
        let new = self.daemon.call("config/get", json!({ "name": self.name })).await?;
        if new["type"] != self.kind.as_str() {
            return Err(unknown_format(&RCLONE));
        }
        if !self.renews {
            check_free(&dump(&self.ctx, None).await?, &self.name)?;
        }
        Daemon::start(&self.ctx, false).await?.write(&self.name, &new).await
    }
}

fn shared_client_error() -> GmError {
    GmError::new(
        ErrorCode::Usage,
        "Google Drive needs a client ID of your own: rclone is retiring the one that all its users shared",
    )
    .target("client_id")
    .hint(format!(
        "make one as {DRIVE_GUIDE} describes, and enter its ID and secret. gm creates nothing at Google for you"
    ))
}

/// A remote of type crypt on top of another one.
#[derive(Debug, Clone, Default)]
pub struct NewCrypt {
    pub name: String,
    pub on: String,
    /// The directory of the encrypted files. For a remote of type local a complete path.
    pub path: String,
    /// `None`: a random one, which nobody has to remember as long as the settings are saved.
    pub password: Option<Secret>,
}

fn random_password() -> Result<Secret> {
    use base64::Engine as _;
    let raw = hex::decode(gm_core::paths::random_hex(32)?).expect("hex from above");
    Ok(Secret::new(
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw),
    ))
}

pub async fn encrypt(ctx: &Ctx, new: &NewCrypt) -> Result<()> {
    let all = dump(ctx, None).await?;
    check_free(&all, &new.name)?;
    let base = all.get(&new.on).ok_or_else(|| no_remote(&new.on))?;
    if base["type"] == "crypt" {
        return Err(GmError::new(ErrorCode::Usage, "this remote is encrypted already")
            .target(&new.on)
            .hint("use it as it is, or choose the storage below it"));
    }
    let path = new.path.trim_end_matches('/');
    let inner = path.strip_prefix('/').unwrap_or(path);
    let good = !inner.is_empty()
        && !inner.contains(char::is_control)
        && inner.split('/').all(|p| !p.is_empty() && p != "." && p != "..");
    if !good || (base["type"] == "local" && !path.starts_with('/')) {
        return Err(
            GmError::new(ErrorCode::Usage, "invalid directory for the encrypted files")
                .target(&new.path)
                .hint("name a directory of its own, such as gitmulti; for a storage of type local a complete path"),
        );
    }
    if new
        .password
        .as_ref()
        .is_some_and(|p| p.expose().chars().count() < sealed::SHORTEST)
    {
        return Err(
            GmError::new(ErrorCode::Usage, "the password is too short").hint(format!(
                "use at least {} characters, or let gm make one",
                sealed::SHORTEST
            )),
        );
    }
    let password = match &new.password {
        Some(p) => p.clone(),
        None => random_password()?,
    };
    // A password that a person typed gets no second one, which they would have to write down too.
    let salt = match &new.password {
        Some(_) => None,
        None => Some(random_password()?),
    };
    let mut parameters = json!({ "remote": format!("{}:{path}", new.on), "password": password.expose(),
        "filename_encryption": "standard", "directory_name_encryption": "true" });
    if let Some(s) = &salt {
        parameters["password2"] = json!(s.expose());
    }
    let request = json!({ "name": new.name, "type": "crypt", "parameters": parameters,
        "opt": { "nonInteractive": true, "obscure": true } });
    Daemon::start(ctx, false).await?.call("config/create", request).await?;
    Ok(())
}

/// Whether the storage can be read with its present settings.
pub async fn check(ctx: &Ctx, name: &str) -> Result<()> {
    if !dump(ctx, None).await?.contains_key(name) {
        return Err(no_remote(name));
    }
    let cmd = rclone(ctx)?
        .args(["lsf", "--max-depth", "1", "--contimeout", "15s"])
        .args(["--timeout", "30s", "--retries", "1", "--low-level-retries", "2"])
        .arg(format!("{name}:"))
        .stdout_to_null()
        .timeout(Duration::from_secs(90));
    let out = cmd.output().await?;
    // 3: the directory of a new crypt remote does not exist until something is stored.
    if out.ok() || out.code == Some(3) {
        return Ok(());
    }
    Err(explain("read the storage", out.stderr).target(name))
}

/// What is lost together with the settings of a remote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Removal {
    pub name: String,
    /// The only keys to what was stored through it.
    pub loses_keys: bool,
    pub keys_saved: bool,
}

/// Looks at what a removal would do. Fails when another remote needs this one.
pub async fn plan_removal(ctx: &Ctx, name: &str) -> Result<Removal> {
    let all = storages(ctx).await?;
    let s = all.iter().find(|s| s.name == name).ok_or_else(|| no_remote(name))?;
    if let Some(above) = all
        .iter()
        .find(|o| o.on.as_ref().is_some_and(|(below, _)| below == name))
    {
        return Err(GmError::new(
            ErrorCode::Rejected,
            format!("the remote {} stands on top of this one", above.name),
        )
        .target(name)
        .hint("remove that one first"));
    }
    Ok(Removal {
        name: name.into(),
        loses_keys: s.encrypted,
        keys_saved: s.keys_saved == Some(true),
    })
}

/// Removes the settings of a remote. The stored files stay where they are. The caller must have an
/// explicit confirmation of the user.
pub async fn remove(ctx: &Ctx, name: &str) -> Result<()> {
    plan_removal(ctx, name).await?;
    Daemon::start(ctx, false)
        .await?
        .call("config/delete", json!({ "name": name }))
        .await
        .map(drop)
}

/// The settings for another computer, in a file that a passphrase protects if there is one.
pub(crate) fn export_bytes(conf: Vec<u8>, phrase: Option<&Secret>) -> Result<Vec<u8>> {
    match phrase {
        Some(p) => sealed::seal(&conf, p),
        None => Ok(conf),
    }
}

/// What an import of settings did.
#[derive(Debug, Default, Serialize)]
pub struct Merged {
    pub added: Vec<String>,
    /// Another remote has the name, and was not changed.
    pub skipped: Vec<String>,
}

/// Adds the remotes of a file to the settings. Never changes one that exists.
pub(crate) async fn merge(ctx: &Ctx, conf: &[u8]) -> Result<Merged> {
    let work = WorkDir::new(&ctx.paths.cache)?;
    let file = work.path().join("rclone.conf");
    write_secret(&file, conf)?;
    let new = dump(ctx, Some(&file)).await?;
    let old = dump(ctx, None).await?;
    let mut done = Merged::default();
    let mut daemon = None;
    for (name, v) in &new {
        match old.get(name) {
            Some(same) if same == v => {}
            Some(_) => done.skipped.push(name.clone()),
            None => {
                if daemon.is_none() {
                    daemon = Some(Daemon::start(ctx, false).await?);
                }
                daemon.as_ref().expect("started above").write(name, v).await?;
                done.added.push(name.clone());
            }
        }
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(name: &str, tier: &str, options: Value) -> Value {
        json!({ "Name": name, "Description": name, "Hide": false, "Options": options, "Overview": { "Tier": tier } })
    }

    #[test]
    fn a_storage_type_says_its_tier_and_its_fields() {
        let k = parse_kind(&kind(
            "s3",
            "Tier 1",
            json!([
                { "Name": "provider", "Help": "x", "Hide": 0, "Examples": [{ "Value": "AWS", "Help": "Amazon" }] },
                { "Name": "region", "Hide": 0, "Provider": "AWS,Ceph" },
                { "Name": "acl", "Hide": 0, "Provider": "!Cloudflare" },
                { "Name": "secret_access_key", "Hide": 0, "Sensitive": true },
                { "Name": "user", "Hide": 0, "Sensitive": true },
                { "Name": "session", "Hide": 3 },
                { "Name": "token", "Hide": 0 },
            ]),
        ))
        .unwrap();
        assert_eq!((k.tier, k.browser_login), (Some(1), false));
        let names: Vec<_> = k.fields.iter().map(|f| (f.name.as_str(), f.secret)).collect();
        assert_eq!(
            names,
            [
                ("provider", false),
                ("region", false),
                ("acl", false),
                ("secret_access_key", true),
                ("user", false)
            ]
        );
        assert!(k.fields[1].applies("Ceph") && !k.fields[1].applies("Cloudflare"));
        assert!(k.fields[2].applies("AWS") && !k.fields[2].applies("Cloudflare"));
        // An older rclone does not say the tier.
        let old = parse_kind(&json!({ "Name": "x", "Options": [] })).unwrap();
        assert_eq!(old.tier, None);
    }

    #[test]
    fn nothing_secret_leaves_the_settings() {
        let all = json!({
            "drive": { "type": "drive", "token": "{\"access_token\":\"top-secret\"}", "client_secret": "top-secret" },
            "new": { "type": "drive", "client_id": "me", "token": "" },
            "enc": { "type": "crypt", "remote": "drive:gitmulti", "password": "top-secret" },
            "odd": { "type": "crypt", "remote": ":s3,secret_access_key=top-secret:bucket", "password": "top-secret" },
        });
        let all = all.as_object().unwrap();
        let drive = parse_kind(&kind(
            "drive",
            "Tier 1",
            json!([{ "Name": "token", "Hide": 0 }, { "Name": "auth_url", "Hide": 0 }]),
        ));
        let saved = [fingerprint("enc", &all["enc"])];
        let list = describe(all, &[drive.unwrap()], &saved);
        let text = serde_json::to_string(&list).unwrap();
        assert!(!text.contains("top-secret"), "{text}");
        let of = |n: &str| list.iter().find(|s| s.name == n).unwrap();
        assert_eq!(
            (of("drive").login, of("drive").shared_client),
            (LoginState::Present, true)
        );
        assert_eq!((of("new").login, of("new").shared_client), (LoginState::Missing, false));
        assert_eq!(of("enc").on, Some(("drive".into(), "gitmulti".into())));
        assert_eq!((of("enc").keys_saved, of("odd").keys_saved), (Some(true), Some(false)));
        assert_eq!((&of("odd").on, of("drive").keys_saved), (&None, None));
    }

    #[test]
    fn messages_of_rclone_get_a_cause() {
        for (message, code) in [
            (
                "failed to start auth webserver: listen tcp 127.0.0.1:53682: bind: address already in use",
                ErrorCode::Locked,
            ),
            (
                "couldn't fetch token: invalid_grant: maybe token expired?",
                ErrorCode::AuthRequired,
            ),
            (
                "oauth2: \"invalid_client\" \"The OAuth client was not found.\"",
                ErrorCode::AuthFailed,
            ),
            ("oauth authentication was cancelled", ErrorCode::Cancelled),
            ("dial tcp: lookup x.invalid: no such host", ErrorCode::Network),
            ("googleapi: Error 403: storageQuotaExceeded", ErrorCode::LimitExceeded),
            ("something else", ErrorCode::ExternalToolFailed),
        ] {
            assert_eq!(explain("do this", message.into()).code, code, "{message}");
        }
    }

    #[test]
    fn a_name_cannot_be_an_option_or_an_address() {
        for bad in ["", "-x", "a b", "a:b", "a,b", "é"] {
            assert!(check_name(bad).is_err(), "{bad:?}");
        }
        check_name("my-drive_2.x+y").unwrap();
    }
}
