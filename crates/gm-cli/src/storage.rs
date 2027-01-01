//! `gm storage`: the storage behind the backups of rclone.

use crate::App;
use crate::args::StorageCommand;
use crate::commands::ask;
use crate::output::{Reply, row, table};
use crate::providers::secret_from_stdin;
use gm_core::secretstore::Secret;
use gm_core::{ErrorCode, GmError, Result};
use gm_providers::rclone::{self, LoginState, NewCrypt, NewStorage, Progress, Question, Setup, StorageKind};
use serde_json::json;
use std::io::Read;

fn tier(t: Option<u8>) -> String {
    t.map_or("-".into(), |t| t.to_string())
}

const SAVE_KEYS: &str = "nobody can restore the keys of an encrypted storage for you; save them with `gm account export rclone --to <file> --confirm-secret-export --passphrase-stdin`, and keep the file on another device";

pub async fn run(app: &App, c: StorageCommand) -> Result<Reply> {
    let ctx = &app.ctx;
    match c {
        StorageCommand::List => {
            let all = rclone::storages(ctx).await?;
            let mut rows = vec![row([
                "NAME",
                "TYPE",
                "TIER",
                "ENCRYPTED",
                "STANDS ON",
                "LOGIN",
                "KEYS SAVED",
            ])];
            rows.extend(all.iter().map(|s| {
                row([
                    &s.name,
                    &s.kind,
                    &tier(s.tier),
                    if s.encrypted { "yes" } else { "no" },
                    &s.on.as_ref().map_or("-".into(), |(n, p)| format!("{n}:{p}")),
                    match s.login {
                        LoginState::NotNeeded => "-",
                        LoginState::Missing => "MISSING",
                        LoginState::Present => "yes",
                    },
                    match s.keys_saved {
                        None => "-",
                        Some(true) => "yes",
                        Some(false) => "NO",
                    },
                ])
            }));
            let warnings = all
                .iter()
                .any(|s| s.keys_saved == Some(false))
                .then(|| SAVE_KEYS.into());
            Ok(Reply::new(json!({ "storage": all }), table(&rows)).warn(warnings))
        }
        StorageCommand::Kinds { name } => {
            let mut all = rclone::kinds(ctx).await?;
            let Some(name) = name else {
                let mut rows = vec![row(["TYPE", "TIER", "LOGIN", "DESCRIPTION"])];
                rows.extend(all.iter().map(|k| {
                    let login = if k.browser_login { "browser" } else { "-" };
                    row([&k.name, &tier(k.tier), login, &k.description])
                }));
                let text = format!(
                    "{}\nTIER: how well rclone supports it, from 1 (best) to 5 (no longer maintained); see {}\n",
                    table(&rows),
                    rclone::TIERS
                );
                let short: Vec<_> = all
                    .iter()
                    .map(|k| {
                        json!({ "name": k.name, "description": k.description, "tier": k.tier,
                            "browser_login": k.browser_login, "wraps": k.wraps })
                    })
                    .collect();
                return Ok(Reply::new(json!({ "kinds": short, "tiers": rclone::TIERS }), text));
            };
            all.retain(|k| k.name == name);
            let k = all.pop().ok_or_else(|| no_kind(&name))?;
            let mut rows = vec![row(["FIELD", "REQUIRED", "SECRET", "DESCRIPTION"])];
            rows.extend(k.fields.iter().filter(|f| !f.advanced).map(|f| {
                let yes = |b| if b { "yes" } else { "" };
                row([
                    &f.name,
                    yes(f.required),
                    yes(f.secret),
                    f.help.lines().next().unwrap_or(""),
                ])
            }));
            let text = format!(
                "{} ({}), tier {}\n{}",
                k.description,
                k.name,
                tier(k.tier),
                table(&rows)
            );
            Ok(Reply::new(json!({ "kind": k }), text))
        }
        StorageCommand::Add {
            name,
            kind,
            set,
            fields_stdin,
            shared_client,
        } => {
            let mut new = NewStorage {
                name,
                kind,
                shared_client,
                ..Default::default()
            };
            let kinds = rclone::kinds(ctx).await?;
            let k = kinds
                .iter()
                .find(|k| k.name == new.kind)
                .ok_or_else(|| no_kind(&new.kind))?;
            for pair in &set {
                let (f, v) = split(pair)?;
                if k.fields.iter().any(|x| x.name == f && x.secret) {
                    return Err(GmError::new(
                        ErrorCode::Usage,
                        "a secret must not be an argument, because other programs can read those",
                    )
                    .target(f)
                    .hint("use --fields-stdin, or leave it out to be asked in a terminal"));
                }
                new.fields.insert(f.into(), Secret::new(v));
            }
            if app.global.dry_run {
                return Ok(Reply::planned(format!("add {} as {}", k.description, new.name)));
            }
            if fields_stdin {
                let mut text = String::new();
                std::io::stdin().take(1 << 20).read_to_string(&mut text)?;
                for line in text.lines().filter(|l| !l.trim().is_empty()) {
                    let (f, v) = split(line)?;
                    new.fields.insert(f.into(), Secret::new(v));
                }
            } else if app.can_ask() {
                ask_fields(k, &mut new)?;
            }
            let (setup, progress) = Setup::add(ctx, &new, &tell).await?;
            finish(app, &setup, progress).await?;
            Ok(Reply::new(
                json!({ "name": new.name, "kind": new.kind }),
                format!(
                    "{} is ready. For private repositories put an encrypted remote on top of it: `gm storage encrypt <new name> --on {0}`",
                    new.name
                ),
            ))
        }
        StorageCommand::Encrypt {
            name,
            on,
            dir,
            password_stdin,
        } => {
            if app.global.dry_run {
                return Ok(Reply::planned(format!(
                    "make the encrypted remote {name} on {on}:{dir}"
                )));
            }
            let password = password_stdin.then(secret_from_stdin).transpose()?;
            let new = NewCrypt {
                name: name.clone(),
                on,
                path: dir,
                password,
            };
            rclone::encrypt(ctx, &new).await?;
            Ok(Reply::new(
                json!({ "name": name, "on": new.on, "directory": new.path }),
                format!("{name} is ready. Use it as `rclone-bundle://{name}/<path>`."),
            )
            .warn([SAVE_KEYS.into()]))
        }
        StorageCommand::Connect { name } => {
            if app.global.dry_run {
                return Ok(Reply::planned(format!("log in to {name}")));
            }
            let (setup, progress) = Setup::connect(ctx, &name, &tell).await?;
            finish(app, &setup, progress).await?;
            Ok(Reply::new(
                json!({ "name": setup.name() }),
                format!("Logged in to {}.", setup.name()),
            ))
        }
        StorageCommand::Check { name } => {
            rclone::check(ctx, &name).await?;
            Ok(Reply::new(json!({ "name": name }), format!("{name} can be read.")))
        }
        StorageCommand::Remove { name, confirm } => {
            let plan = rclone::plan_removal(ctx, &name).await?;
            if app.global.dry_run {
                return Ok(Reply::planned(format!("remove the settings of {name}")));
            }
            if confirm.as_deref() != Some(&name) {
                let what = match (plan.loses_keys, plan.keys_saved) {
                    (true, false) => {
                        "this deletes the only keys to what is stored there, and nobody saved a copy of them"
                    }
                    (true, true) => "this deletes the keys to what is stored there from this computer",
                    _ => "this deletes the settings and the login of this storage",
                };
                return Err(GmError::new(ErrorCode::ConfirmationRequired, what)
                    .target(&name)
                    .details(json!({ "removal": plan }))
                    .hint(format!("repeat with --confirm {name}")));
            }
            rclone::remove(ctx, &name).await?;
            Ok(Reply::new(
                json!({ "removed": name }),
                format!("Removed the settings of {name}. The stored files are still there."),
            ))
        }
    }
}

fn no_kind(name: &str) -> GmError {
    GmError::new(ErrorCode::NotFound, "rclone has no such storage type")
        .target(name)
        .hint("`gm storage kinds` lists them")
}

fn split(pair: &str) -> Result<(&str, &str)> {
    // The value may be a secret, so it is not repeated.
    pair.split_once('=')
        .filter(|(f, _)| !f.is_empty())
        .ok_or_else(|| GmError::new(ErrorCode::Usage, "expected FIELD=VALUE"))
}

fn tell(url: &str) {
    eprintln!("rclone opens your browser for the login. If nothing opens, go to {url}");
}

/// Asks for what is required and for secrets. Everything else has a default.
fn ask_fields(k: &StorageKind, new: &mut NewStorage) -> Result<()> {
    for f in k.fields.iter().filter(|f| !f.advanced) {
        let service = new.fields.get("provider").map_or("", Secret::expose);
        // A login with the browser needs no field, except for the client ID of Google Drive.
        let drive = k.name == "drive" && !new.shared_client && f.name.starts_with("client_");
        let wanted = f.required || f.secret && !k.browser_login || f.name == "provider" || drive;
        if !wanted || new.fields.contains_key(&f.name) || !f.applies(service) {
            continue;
        }
        let about = f.help.lines().next().unwrap_or("");
        let answer = if f.secret {
            rpassword::prompt_password(format!("{} - {about} (not shown, empty for none): ", f.name))?
        } else {
            let names: Vec<&str> = f.choices.iter().map(|c| c.value.as_str()).collect();
            if !names.is_empty() {
                eprintln!("{}", names.join(", "));
            }
            ask(&format!("{} - {about}:", f.name))?
        };
        if !answer.is_empty() {
            new.fields.insert(f.name.clone(), Secret::new(answer));
        }
    }
    Ok(())
}

async fn finish(app: &App, setup: &Setup, mut progress: Progress) -> Result<()> {
    while let Progress::Ask(q) = progress {
        if !app.can_ask() {
            return Err(
                GmError::new(ErrorCode::AuthRequired, "rclone has a question that needs a person")
                    .details(json!({ "question": *q }))
                    .hint("run the command in a terminal, or use the window"),
            );
        }
        let answer = ask_question(&q)?;
        progress = setup.answer(&q, &answer, &tell).await?;
    }
    Ok(())
}

fn ask_question(q: &Question) -> Result<Secret> {
    if let Some(e) = &q.error {
        eprintln!("{e}");
    }
    eprintln!("{}", q.help);
    for c in &q.choices {
        eprintln!("  {}  {}", c.value, c.help);
    }
    let text = if q.default.is_empty() {
        "Answer:".into()
    } else {
        format!("Answer [{}]:", q.default)
    };
    let answer = if q.secret {
        rpassword::prompt_password(format!("{text} "))?
    } else {
        ask(&text)?
    };
    Ok(Secret::new(if answer.is_empty() { q.default.clone() } else { answer }))
}
