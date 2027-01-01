//! `gm auth`, `gm account` and `gm provider`.

use crate::App;
use crate::args::*;
use crate::commands::{selected, word};
use crate::output::{Reply, row, table};
use gm_core::accounts;
use gm_core::config::Visibility;
use gm_core::error::{ErrorCode, GmError, Result, err};
use gm_core::provider::{
    Capability, CreateRepo, Descriptor, Implementation, LoginOutcome, NewIdentity, Provider, StepStatus, Support,
    Verification, is_enabled,
};
use gm_core::remote_url::RemoteUrl;
use gm_core::retired::{self, RETIRED};
use gm_core::secretstore::Secret;
use gm_core::setup::{self, Setup};
use gm_core::verify::{self, Record, Verdict, VerifyRequest};
use serde_json::{Value, json};
use std::io::Read;

fn supports(d: &Descriptor, c: Capability) -> bool {
    !matches!(d.support(c), Support::No(_))
}

/// A secret is never an argument, because other programs can read those.
pub fn secret_from_stdin() -> Result<Secret> {
    let mut s = String::new();
    std::io::stdin().take(64 << 10).read_to_string(&mut s)?;
    let end = s.trim_end_matches(['\r', '\n']).len();
    s.truncate(end);
    Ok(Secret::new(s))
}

fn no_token(help: &str) -> GmError {
    GmError::new(ErrorCode::Usage, "no token was given").hint(format!(
        "pipe it in with --token-stdin; never pass a token as an argument. {help}"
    ))
}

/// An account and the permission to use the provider are two decisions.
fn still_off(app: &App, d: &Descriptor) -> Vec<String> {
    if is_enabled(&app.ctx, d) {
        return vec![];
    }
    vec![format!(
        "{} is still off, so nothing is sent there; `gm provider enable {}` allows it",
        d.name, d.id
    )]
}

/// Runs the official program if gm could not do the work itself.
async fn finish(app: &App, d: &Descriptor, what: &str, outcome: LoginOutcome) -> Result<Reply> {
    match outcome {
        LoginOutcome::Done(s) => {
            let mut text = format!("The {what} for {} succeeded", d.name);
            if let Some(a) = &s.account {
                text.push_str(&format!(": {a}"));
            }
            text.push('.');
            if let Some(more) = &s.detail {
                text.push_str(&format!("\n{more}"));
            }
            Ok(Reply::new(json!({ "provider": d.id, "status": s }), text))
        }
        LoginOutcome::RunInteractive(cmd) => {
            if !app.can_ask() {
                return Err(GmError::new(
                    ErrorCode::AuthRequired,
                    format!("the {what} for {} needs a person", d.name),
                )
                .target(d.id)
                .hint(format!("a person must run `{}` in a terminal", cmd.display())));
            }
            let code = cmd.interactive().await?;
            if code != 0 {
                return err(
                    ErrorCode::AuthFailed,
                    format!("the {what} for {} ended with code {code}", d.name),
                );
            }
            Ok(Reply::new(
                json!({ "provider": d.id }),
                format!("The official tool finished the {what} for {}.", d.name),
            ))
        }
    }
}

pub async fn auth(app: &App, c: AuthCommand) -> Result<Reply> {
    match c {
        AuthCommand::Status { provider } => auth_status(app, provider).await,
        AuthCommand::Login {
            provider,
            token_stdin,
            passphrase_stdin,
            account,
        } => {
            let p = app.registry.get(&provider)?;
            let d = p.descriptor();
            if passphrase_stdin && p.unlocks() {
                if app.global.dry_run {
                    return Ok(Reply::planned(format!("unlock the key of {}", d.name)));
                }
                let status = p.unlock(&app.ctx, &secret_from_stdin()?).await?;
                return finish(app, d, "unlocking of the key", LoginOutcome::Done(status)).await;
            }
            d.require(Capability::Login)?;
            if passphrase_stdin {
                return err(
                    ErrorCode::Usage,
                    format!("{} has no key that gm can unlock with a passphrase", d.name),
                );
            }
            let ctx = accounts::for_account(&app.ctx, d, account.as_deref());
            p.check_login(&ctx, token_stdin)?;
            if app.global.dry_run {
                if let Some(t) = d.token.filter(|_| !token_stdin && !app.can_ask()) {
                    return Err(no_token(t.help));
                }
                for t in d.tools {
                    gm_core::exec::require(t.name, t.install)?;
                }
                return Ok(Reply::planned(format!("log in to {}", d.name)));
            }
            let token = match d.token {
                _ if token_stdin => Some(secret_from_stdin()?),
                Some(t) if app.can_ask() => {
                    eprintln!("Create a token: {}", t.help);
                    Some(Secret::new(rpassword::prompt_password("Token (not shown): ")?))
                }
                Some(t) => return Err(no_token(t.help)),
                None => None,
            };
            let outcome = accounts::login(&app.ctx, p.as_ref(), account.as_deref(), token).await?;
            Ok(finish(app, d, "login", outcome).await?.warn(still_off(app, d)))
        }
        AuthCommand::Logout { provider } if let Some(r) = retired::by_id(&provider).filter(|r| r.had_token) => {
            let account = app.ctx.account(r.id);
            if app.global.dry_run {
                return Ok(Reply::planned(format!("remove gm's token for {} ({account})", r.name)));
            }
            let out = accounts::logout_retired(&app.ctx, r)?;
            Ok(Reply::new(
                json!({ "provider": r.id, "account": out.account, "removed": out.removed }),
                if out.removed {
                    format!("Removed gm's token for {}. Revoke it on the website too.", r.name)
                } else {
                    "gm had no token for this account.".into()
                },
            ))
        }
        AuthCommand::Logout { provider } => {
            let p = app.registry.get(&provider)?;
            let d = p.descriptor();
            d.require(Capability::Logout)?;
            let account = app.ctx.account(d.id);
            if app.global.dry_run {
                return Ok(Reply::planned(match d.token {
                    None => format!("log out of {}", d.name),
                    Some(_) => format!("remove gm's token for {} ({account})", d.name),
                }));
            }
            let out = accounts::logout(&app.ctx, p.as_ref()).await?;
            if let Some(text) = out.detail {
                return Ok(Reply::new(json!({ "provider": d.id, "removed": true }), text));
            }
            let mut reply = Reply::new(
                json!({ "provider": d.id, "account": out.account, "removed": out.removed }),
                if out.removed {
                    format!(
                        "Removed gm's token for {}. Revoke it on the website if it is no longer needed.",
                        d.name
                    )
                } else {
                    "gm had no token for this account.".into()
                },
            );
            if let Some(v) = out.still_in {
                reply.warnings.push(format!("{v} is still set in the environment"));
            }
            Ok(reply)
        }
    }
}

/// The named provider, on or off: whether an account works does not depend on that.
fn named(app: &App, id: Option<&str>) -> Result<Vec<std::sync::Arc<dyn Provider>>> {
    match id {
        Some(id) => Ok(vec![app.registry.get(id)?]),
        None => selected(app),
    }
}

async fn auth_status(app: &App, provider: Option<String>) -> Result<Reply> {
    let one = provider.is_some();
    let mut list = vec![];
    let mut rows = vec![row(["PROVIDER", "LOGGED IN", "ACCOUNT", "MANAGED BY", "DETAIL"])];
    let mut bad = false;
    for p in named(app, provider.as_deref())? {
        let d = p.descriptor();
        if !supports(d, Capability::AuthStatus) {
            if one {
                return Err(d.unsupported(Capability::AuthStatus));
            }
            continue;
        }
        match p.auth_status(&app.ctx).await {
            Ok(s) => {
                bad |= !s.authenticated;
                rows.push(row([
                    d.id,
                    if s.authenticated { "yes" } else { "no" },
                    s.account.as_deref().unwrap_or("-"),
                    &s.managed_by,
                    s.detail.as_deref().unwrap_or(""),
                ]));
                list.push(json!({ "provider": d.id, "status": s, "error": null }));
            }
            Err(e) if !one => {
                rows.push(row([d.id, "unknown", "-", "-", &e.message]));
                list.push(json!({ "provider": d.id, "status": null, "error": e }));
            }
            Err(e) => return Err(e),
        }
    }
    let mut reply = Reply::new(json!({ "providers": list }), table(&rows));
    if one && bad {
        let id = provider.unwrap_or_default();
        reply.error = Some(
            GmError::new(ErrorCode::AuthRequired, "not logged in")
                .hint(format!("`gm provider setup {id}` shows how to log in")),
        );
    }
    Ok(reply)
}

pub fn need_flag(given: bool, what: &str) -> Result<()> {
    if given {
        return Ok(());
    }
    Err(GmError::new(
        ErrorCode::ConfirmationRequired,
        format!("this writes {what} to a file in readable form"),
    )
    .hint("repeat with --confirm-secret-export, then move the file to offline or encrypted storage"))
}

pub async fn account(app: &App, c: AccountCommand) -> Result<Reply> {
    match c {
        AccountCommand::List { provider } => {
            let one = provider.is_some();
            let mut rows = vec![row(["PROVIDER", "ACTIVE", "ACCOUNT", "LABEL"])];
            let mut list = vec![];
            for p in named(app, provider.as_deref())? {
                let d = p.descriptor();
                if !supports(d, Capability::Identities) {
                    if one {
                        return Err(d.unsupported(Capability::Identities));
                    }
                    continue;
                }
                match p.identities(&app.ctx).await {
                    Ok(ids) => {
                        rows.extend(ids.iter().map(|i| {
                            row([
                                d.id,
                                if i.active { "*" } else { "" },
                                &i.id,
                                i.label.as_deref().unwrap_or(""),
                            ])
                        }));
                        list.push(json!({ "provider": d.id, "accounts": ids, "error": null }));
                    }
                    Err(e) if !one => list.push(json!({ "provider": d.id, "accounts": [], "error": e })),
                    Err(e) => return Err(e),
                }
            }
            Ok(Reply::new(json!({ "providers": list }), table(&rows)))
        }
        AccountCommand::Use { provider, account } => {
            let p = app.registry.get(&provider)?;
            let d = p.descriptor();
            accounts::choose(&app.ctx, p.as_ref(), &account, app.global.dry_run).await?;
            if app.global.dry_run {
                return Ok(Reply::planned(format!("use {account} for {}", d.name)));
            }
            Ok(Reply::new(
                json!({ "provider": d.id, "account": account }),
                format!("gm now uses {account} for {}.", d.name),
            ))
        }
        AccountCommand::Create {
            provider,
            name,
            email,
            passphrase_stdin,
        } => {
            let p = app.registry.get(&provider)?;
            let d = p.descriptor();
            d.require(Capability::IdentityCreate)?;
            let mut new = NewIdentity {
                name: name.unwrap_or_default(),
                email,
                passphrase: None,
            };
            if app.global.dry_run {
                p.check_identity(&app.ctx, &new, None).await?;
                return Ok(Reply::planned(format!("create an identity for {}", d.name)));
            }
            new.passphrase = passphrase_stdin.then(secret_from_stdin).transpose()?;
            let outcome = p.create_identity(&app.ctx, &new).await?;
            let mut reply = finish(app, d, "creation of the identity", outcome).await?;
            if supports(d, Capability::IdentityExport) {
                reply.warnings.push(format!(
                    "nobody can restore this identity for you; save it with `gm account export {} --to <file> --confirm-secret-export`",
                    d.id
                ));
            }
            Ok(reply.warn(still_off(app, d)))
        }
        AccountCommand::Import {
            provider,
            from,
            name,
            passphrase_stdin,
        } => {
            let p = app.registry.get(&provider)?;
            let d = p.descriptor();
            d.require(Capability::IdentityImport)?;
            let from = app.cwd.join(from);
            if !from.is_file() {
                return Err(GmError::new(ErrorCode::NotFound, "no such file").target(from.display().to_string()));
            }
            let mut new = NewIdentity {
                name: name.unwrap_or_default(),
                email: None,
                passphrase: None,
            };
            if app.global.dry_run {
                p.check_identity(&app.ctx, &new, Some(&from)).await?;
                return Ok(Reply::planned(format!("import an identity for {}", d.name)));
            }
            new.passphrase = passphrase_stdin.then(secret_from_stdin).transpose()?;
            let outcome = p.import_identity(&app.ctx, &from, &new).await?;
            Ok(finish(app, d, "import of the identity", outcome)
                .await?
                .warn(still_off(app, d)))
        }
        AccountCommand::Export {
            provider,
            to,
            confirm_secret_export,
            passphrase_stdin,
        } => {
            let p = app.registry.get(&provider)?;
            p.descriptor().require(Capability::IdentityExport)?;
            need_flag(confirm_secret_export, "a private identity key")?;
            let to = app.cwd.join(to);
            accounts::check_export(p.as_ref(), &to)?;
            if app.global.dry_run {
                return Ok(Reply::planned(format!("write the identity to {}", to.display())));
            }
            let phrase = passphrase_stdin.then(secret_from_stdin).transpose()?;
            let files = accounts::export(&app.ctx, p.as_ref(), &to, phrase.as_ref()).await?;
            Ok(Reply::new(
                json!({ "file": to, "files": files, "secret": true }),
                format!(
                    "Wrote the private identity to {}. Whoever has this file is you.",
                    files.join(" and ")
                ),
            ))
        }
    }
}

fn provider_json(app: &App, p: &dyn Provider) -> Value {
    let d = p.descriptor();
    let mut v = serde_json::to_value(d).unwrap_or(Value::Null);
    v["enabled"] = json!(is_enabled(&app.ctx, d));
    v["pacing"] = json!(p.pacing());
    v["capabilities"] = Capability::ALL
        .iter()
        .map(|c| {
            // `support` and `reason` are older than the other fields.
            let mut one = serde_json::to_value(d.support(*c)).unwrap_or(Value::Null);
            let f = d.feature(*c);
            one["implementation"] = json!(f.implementation);
            one["verification"] = json!(f.verification);
            one["note"] = json!(f.note);
            (c.as_str().to_owned(), one)
        })
        .collect::<serde_json::Map<_, _>>()
        .into();
    v["summary"] = summary(d);
    v["verified"] = json!(verify::record(&app.ctx, d.id));
    v["tools"] = d
        .tools
        .iter()
        .map(|t| {
            let mut one = json!(t);
            one["installed"] = json!(gm_core::exec::which(t.name).is_some());
            one
        })
        .collect();
    v
}

/// Counts of both classifications.
fn summary(d: &Descriptor) -> Value {
    let mut implementation = serde_json::Map::new();
    let mut verification = serde_json::Map::new();
    let add = |m: &mut serde_json::Map<String, Value>, k: String| {
        let n = m.get(&k).and_then(Value::as_u64).unwrap_or(0);
        m.insert(k, json!(n + 1));
    };
    for i in [
        Implementation::Implemented,
        Implementation::Partial,
        Implementation::Missing,
        Implementation::Unsupported,
    ] {
        implementation.insert(word(&i), json!(0));
    }
    for v in [
        Verification::Service,
        Verification::Tool,
        Verification::Mock,
        Verification::None,
    ] {
        verification.insert(word(&v), json!(0));
    }
    for c in Capability::ALL {
        let f = d.feature(*c);
        add(&mut implementation, word(&f.implementation));
        if f.implementation != Implementation::Unsupported {
            add(&mut verification, word(&f.verification));
        }
    }
    json!({ "implementation": implementation, "verification": verification })
}

fn list(app: &App) -> Reply {
    let mut rows = vec![row([
        "PROVIDER",
        "NAME",
        "ENABLED",
        "MATURITY",
        "PUBLIC ONLY",
        "FEATURES",
        "SERVICE/TOOL/MOCK",
    ])];
    let mut all = vec![];
    for p in &app.registry.0 {
        let d = p.descriptor();
        let yes = |b| if b { "yes" } else { "no" };
        let s = summary(d);
        let n = |path: &str| s.pointer(path).and_then(Value::as_u64).unwrap_or(0);
        rows.push(row([
            d.id,
            d.name,
            yes(is_enabled(&app.ctx, d)),
            &word(&d.maturity),
            yes(d.public_only),
            &format!(
                "{} of {}",
                n("/implementation/implemented"),
                Capability::ALL.len() as u64 - n("/implementation/unsupported")
            ),
            &format!(
                "{}/{}/{}",
                n("/verification/service"),
                n("/verification/tool"),
                n("/verification/mock")
            ),
        ]));
        all.push(provider_json(app, p.as_ref()));
    }
    let mut text = table(&rows);
    text.push_str(
        "\nFEATURES: what gm has, of what the service makes possible. \
         SERVICE/TOOL/MOCK: how many of them were checked with the real service, with the real programs on an \
         isolated computer, or against a substitute. `gm provider info <id>` shows each one.\n\nNot included:\n",
    );
    for n in gm_providers::NOT_INCLUDED {
        text.push_str(&format!("  {}: {}\n", n.name, n.reason));
    }
    text.push_str("\nNo longer supported:\n");
    for r in RETIRED {
        text.push_str(&format!("  {} ({}): {}\n", r.name, r.id, r.read_with));
    }
    Reply::new(
        json!({ "providers": all, "not_included": gm_providers::NOT_INCLUDED, "retired": RETIRED }),
        text,
    )
}

fn info(app: &App, p: &dyn Provider) -> Reply {
    let d = p.descriptor();
    let mut s = format!(
        "{} ({})\n{}\nenabled: {}, maturity: {}, written from: {}\nlimits: {}\n",
        d.name,
        d.id,
        d.homepage,
        is_enabled(&app.ctx, d),
        word(&d.maturity),
        word(&d.evidence),
        d.limits.note
    );
    if d.public_only {
        s.push_str("Everything sent here is public and may be permanent.\n");
    } else if d.permanent {
        s.push_str("Nobody can withdraw what was sent here.\n");
    }
    s.push_str(match p.pacing().after_push {
        true => "after a push: synchronised when it is enabled as a backup\n",
        false => "after a push: not synchronised; run `gm sync`\n",
    });
    let own = verify::record(&app.ctx, d.id);
    if let Some(r) = &own {
        s.push_str(&format!(
            "your own test on {}: {} passed, {} failed, {} skipped, with {}\n",
            r.finished_at,
            r.count(Verdict::Passed),
            r.count(Verdict::Failed),
            r.count(Verdict::Skipped),
            r.url
        ));
    }
    let mut rows = vec![row(["FEATURE", "IMPLEMENTATION", "CHECKED WITH", "YOUR TEST", "NOTE"])];
    rows.extend(Capability::ALL.iter().map(|c| {
        let f = d.feature(*c);
        let mine = match own.as_ref().and_then(|r| r.shows(*c)) {
            Some(true) => "passed",
            Some(false) => "failed",
            None => "-",
        };
        let checked = match f.implementation {
            Implementation::Unsupported => "-".into(),
            _ => word(&f.verification),
        };
        row([c.as_str(), &word(&f.implementation), &checked, mine, f.note])
    }));
    s.push_str(&table(&rows));
    for n in d.notes {
        s.push_str(&format!("- {n}\n"));
    }
    for t in d.tools {
        let state = if gm_core::exec::which(t.name).is_some() {
            "installed"
        } else {
            t.install
        };
        s.push_str(&format!("needs `{}`: {state}\n", t.name));
    }
    s.push_str(&format!("`gm provider setup {}` shows what is left to do.\n", d.id));
    Reply::new(provider_json(app, p), s)
}

fn setup_text(s: &Setup) -> String {
    let mut rows = vec![];
    for step in &s.steps {
        let state = match step.status {
            StepStatus::Ok => "ok",
            StepStatus::Note => "note",
            StepStatus::Todo => "TODO",
        };
        rows.push(row([state, &step.name, &step.detail]));
        rows.extend(step.fix.iter().map(|f| row(["", "", &format!("-> {f}")])));
    }
    let word = |b: Option<bool>| match b {
        Some(true) => "yes",
        Some(false) => "no",
        None => "unknown",
    };
    format!(
        "{}: {} (enabled: {}, installed: {}, logged in: {})\n{}",
        s.provider,
        if s.ready { "ready" } else { "not ready" },
        word(Some(s.enabled)),
        word(Some(s.installed)),
        word(s.authenticated),
        table(&rows)
    )
}

pub async fn provider(app: &App, c: ProviderCommand) -> Result<Reply> {
    match c {
        ProviderCommand::List => Ok(list(app)),
        ProviderCommand::Info { provider } => Ok(info(app, app.registry.get(&provider)?.as_ref())),
        ProviderCommand::Enable { provider } => switch(app, &provider, true),
        ProviderCommand::Disable { provider } => switch(app, &provider, false),
        ProviderCommand::Setup { provider, online } => {
            let mut all = vec![];
            for p in selected(app)?
                .into_iter()
                .filter(|_| provider.is_none())
                // A provider that is named may be off: this command says what is missing.
                .chain(provider.as_deref().map(|id| app.registry.get(id)).transpose()?)
            {
                all.push(setup::inspect(&app.ctx, p.as_ref(), online).await);
            }
            let text: Vec<String> = all.iter().map(setup_text).collect();
            Ok(Reply::new(
                json!({ "ready": all.iter().all(|s| s.ready), "setup": all }),
                text.join("\n"),
            ))
        }
        ProviderCommand::Verify {
            provider,
            repo,
            create,
            visibility,
            own_identity,
        } => run_verify(app, &provider, repo, create, visibility.get(), own_identity).await,
        ProviderCommand::Node {
            provider,
            action,
            passphrase_stdin,
        } => node(app, &provider, action, passphrase_stdin).await,
        ProviderCommand::Check { provider } => {
            let p = app.registry.get(&provider)?;
            let s = setup::inspect(&app.ctx, p.as_ref(), true).await;
            let lines: Vec<String> = s.steps.iter().map(|x| format!("{}: {}", x.name, x.detail)).collect();
            let mut reply = Reply::new(
                json!({ "provider": s.provider, "checks": lines, "setup": s }),
                setup_text(&s),
            );
            let mut left = s.steps.iter().filter(|x| x.status == StepStatus::Todo);
            // That it is off comes last: it must not hide a problem that remains afterwards.
            let first = left.clone().find(|x| x.name != "enabled").or_else(|| left.next());
            if let Some(step) = first {
                let code = if s.tools.iter().any(|t| t.name == step.name) {
                    ErrorCode::DependencyMissing
                } else if step.name == "connection" {
                    ErrorCode::Network
                } else if step.name == "account" {
                    ErrorCode::AuthRequired
                } else if step.name == "enabled" {
                    ErrorCode::ProviderDisabled
                } else {
                    ErrorCode::InvalidConfig
                };
                reply.error = Some(
                    GmError::new(code, format!("{}: {}", step.name, step.detail))
                        .target(s.provider)
                        .hint(step.fix.clone().unwrap_or_default()),
                );
            }
            Ok(reply)
        }
    }
}

async fn node(app: &App, id: &str, action: NodeAction, passphrase_stdin: bool) -> Result<Reply> {
    let p = app.registry.get(id)?;
    let d = p.descriptor();
    let now = p.node(&app.ctx).await?;
    let wanted = action == NodeAction::Start;
    let changes = action != NodeAction::Status && now.running != wanted;
    if changes && app.global.dry_run {
        let what = if wanted { "start" } else { "stop" };
        return Ok(Reply::planned(format!("{what} the node of {}", d.name)));
    }
    let state = match action {
        _ if !changes => now,
        NodeAction::Stop => p.stop_node(&app.ctx).await?,
        _ => {
            let phrase = if passphrase_stdin {
                Some(secret_from_stdin()?)
            } else if now.needs_passphrase && app.can_ask() {
                Some(Secret::new(rpassword::prompt_password(
                    "Passphrase of the key (not shown): ",
                )?))
            } else {
                None
            };
            p.start_node(&app.ctx, phrase.as_ref()).await?
        }
    };
    let text = if state.running {
        format!(
            "The node of {} runs{}, connected to {} other node(s).",
            d.name,
            state.id.as_ref().map(|i| format!(" as {i}")).unwrap_or_default(),
            state.connections
        )
    } else {
        format!(
            "The node of {} is stopped, so others cannot get your changes. `gm provider node {id} start` starts it.",
            d.name
        )
    };
    Ok(Reply::new(json!({ "provider": d.id, "node": state }), text))
}

async fn run_verify(
    app: &App,
    id: &str,
    url: Option<String>,
    create: Option<String>,
    visibility: Option<Visibility>,
    own_identity: bool,
) -> Result<Reply> {
    let ctx = &app.ctx;
    let p = app.registry.get(id)?;
    let d = p.descriptor();
    let url = url
        .map(|u| RemoteUrl::parse(&u, &ctx.config.security.allowed_schemes))
        .transpose()?;
    if let Some(u) = &url {
        let owner = app.registry.for_url(u)?;
        // Hosted IPFS storage has the same addresses as any other rclone remote.
        let same = owner.descriptor().id == d.id || (d.schemes.is_empty() && d.hosts.is_empty());
        if !same {
            return Err(GmError::new(
                ErrorCode::Usage,
                format!("this address belongs to the provider {}", owner.descriptor().id),
            )
            .target(u.display()));
        }
    }
    let default = if d.public_only {
        Visibility::Public
    } else {
        Visibility::Private
    };
    if app.global.dry_run {
        let place = url.as_ref().map(RemoteUrl::display).or(create).unwrap_or_default();
        return Ok(Reply::new(
            json!({ "dry_run": true, "provider": d.id, "repository": place, "steps": verify::STEPS }),
            format!("Would test {place} with these steps: {}", verify::STEPS.join(", ")),
        ));
    }
    let request = VerifyRequest {
        provider: p.clone(),
        create: create.map(|name| CreateRepo {
            name,
            visibility: visibility.unwrap_or(default),
            description: Some("Only for automatic tests; may be deleted".into()),
            repo_dir: None,
        }),
        url,
        visibility: visibility.unwrap_or(Visibility::Unknown),
        own_identity,
    };
    let record = verify::run(ctx, &app.registry, &request).await?;
    let failed: Vec<&str> = record
        .checks
        .iter()
        .filter(|c| c.result == Verdict::Failed)
        .map(|c| c.name.as_str())
        .collect();
    let error = (!failed.is_empty()).then(|| {
        GmError::new(ErrorCode::PartialFailure, format!("failed: {}", failed.join(", ")))
            .target(&record.url)
            .hint("`data.record.checks` has the reason of each failure")
    });
    let mut reply = Reply::new(json!({ "record": record }), record_text(&record));
    reply.error = error;
    Ok(reply)
}

fn record_text(r: &Record) -> String {
    let mut rows = vec![row(["STEP", "RESULT", "DETAIL"])];
    for c in &r.checks {
        let cause = c.error.as_ref().and_then(|e| e["cause"].as_str()).unwrap_or("");
        let detail = match cause.lines().next() {
            Some(l) => format!("{}: {l}", c.detail),
            None => c.detail.clone(),
        };
        rows.push(row([&c.name, &word(&c.result), &detail]));
    }
    format!(
        "{} with {}\n{} passed, {} failed, {} skipped\n{}",
        r.provider,
        r.url,
        r.count(Verdict::Passed),
        r.count(Verdict::Failed),
        r.count(Verdict::Skipped),
        table(&rows)
    )
}

fn switch(app: &App, id: &str, on: bool) -> Result<Reply> {
    let p = app.registry.get(id)?;
    let d = p.descriptor();
    if app.global.dry_run {
        return Ok(Reply::planned(format!(
            "{} {}",
            if on { "enable" } else { "disable" },
            d.name
        )));
    }
    let warnings = accounts::switch(&app.ctx, d, on)?;
    let mut reply = Reply::new(
        json!({ "provider": d.id, "enabled": on }),
        format!("{} is now {}.", d.name, if on { "enabled" } else { "disabled" }),
    );
    if on {
        reply.warnings = warnings;
        reply
            .warnings
            .push(format!("`gm provider setup {}` shows what else it needs", d.id));
    }
    Ok(reply)
}
