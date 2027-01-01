//! Accounts, keys and the switch of each provider. Official tools keep what belongs to them.

use crate::config::{self, GlobalConfig};
use crate::ctx::Ctx;
use crate::error::{ErrorCode, GmError, Result, err};
use crate::fsutil::{WorkDir, create_private};
use crate::provider::{Capability, Descriptor, LoginOutcome, Provider};
use crate::retired::Retired;
use crate::secretstore::{Secret, token_key};
use std::io::Write;
use std::path::Path;

fn save(ctx: &Ctx, provider: &str, account: Option<String>) -> Result<()> {
    config::update::<GlobalConfig, _>(&ctx.paths.global_config(), |c| {
        c.providers.entry(provider.into()).or_default().account = account;
        Ok(())
    })
}

/// The settings with the account that a login is for.
pub fn for_account(ctx: &Ctx, d: &Descriptor, account: Option<&str>) -> Ctx {
    let mut ctx = ctx.clone();
    if let Some(a) = account {
        ctx.config.providers.entry(d.id.into()).or_default().account = Some(a.into());
    }
    ctx
}

/// Logs in, or returns the official program that has to do it with a person.
pub async fn login(ctx: &Ctx, p: &dyn Provider, account: Option<&str>, token: Option<Secret>) -> Result<LoginOutcome> {
    let d = p.descriptor();
    d.require(Capability::Login)?;
    let ctx = for_account(ctx, d, account);
    p.check_login(&ctx, token.is_some())?;
    let outcome = p.login(&ctx, token).await?;
    if d.token.is_some() {
        save(&ctx, d.id, Some(ctx.account(d.id)))?;
    }
    Ok(outcome)
}

pub struct LoggedOut {
    /// The account of a token that gm kept. `None`: the official tool ended its own session.
    pub account: Option<String>,
    /// Whether there was something to remove.
    pub removed: bool,
    /// What the official tool did.
    pub detail: Option<String>,
    /// This variable still holds a token.
    pub still_in: Option<&'static str>,
}

pub async fn logout(ctx: &Ctx, p: &dyn Provider) -> Result<LoggedOut> {
    let d = p.descriptor();
    d.require(Capability::Logout)?;
    let Some(t) = d.token else {
        return Ok(LoggedOut {
            account: None,
            removed: true,
            detail: Some(p.logout(ctx).await?),
            still_in: None,
        });
    };
    let account = ctx.account(d.id);
    let removed = ctx.secrets.delete(&token_key(d.id, &account))?;
    save(ctx, d.id, None)?;
    Ok(LoggedOut {
        account: Some(account),
        removed,
        detail: None,
        still_in: std::env::var_os(t.env).is_some().then_some(t.env),
    })
}

/// Removes the token and the settings of a service that gm no longer supports.
pub fn logout_retired(ctx: &Ctx, r: &Retired) -> Result<LoggedOut> {
    let account = ctx.account(r.id);
    let removed = ctx.secrets.delete(&token_key(r.id, &account))?;
    config::update::<GlobalConfig, _>(&ctx.paths.global_config(), |c| {
        c.providers.remove(r.id);
        Ok(())
    })?;
    Ok(LoggedOut {
        account: Some(account),
        removed,
        detail: None,
        still_in: None,
    })
}

/// Selects one of several accounts.
pub async fn choose(ctx: &Ctx, p: &dyn Provider, account: &str, dry_run: bool) -> Result<()> {
    let d = p.descriptor();
    if !p.selects_accounts() {
        return Err(GmError::new(
            ErrorCode::Unsupported,
            format!("gm does not select accounts for {}", d.name),
        )
        .hint("use the official tool to switch the account"));
    }
    if d.token.is_none() {
        if !p.identities(ctx).await?.iter().any(|i| i.id == account) {
            return Err(
                GmError::new(ErrorCode::NotFound, format!("{} has no account {account}", d.name))
                    .hint(format!("`gm account list {}` shows them", d.id)),
            );
        }
    } else if ctx.secrets.get(&token_key(d.id, account))?.is_none() {
        return Err(
            GmError::new(ErrorCode::NotFound, format!("no token is stored for {account}")).hint(format!(
                "run `gm auth login {} --account {account} --token-stdin`",
                d.id
            )),
        );
    }
    if dry_run {
        return Ok(());
    }
    save(ctx, d.id, Some(account.into()))
}

/// Whether an export can start.
pub fn check_export(p: &dyn Provider, to: &Path) -> Result<()> {
    p.descriptor().require(Capability::IdentityExport)?;
    if to.exists() {
        return err(ErrorCode::Rejected, format!("{} already exists", to.display()));
    }
    Ok(())
}

/// Writes the private key to new files that only the user can read, and returns their names. The
/// caller must have an explicit confirmation of the user.
pub async fn export(ctx: &Ctx, p: &dyn Provider, to: &Path, phrase: Option<&Secret>) -> Result<Vec<String>> {
    check_export(p, to)?;
    // The tool writes the file. In a private directory nobody can read it in between.
    let work = WorkDir::new(&ctx.paths.cache)?;
    p.export_identity(ctx, &work.path().join("identity"), phrase).await?;
    let mut files = vec![];
    // Some tools put more files next to the first one, with a longer name.
    for entry in std::fs::read_dir(work.path())? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let mut target = to.as_os_str().to_owned();
        target.push(name.strip_prefix("identity").unwrap_or(&name));
        let mut file = create_private(target.as_ref())?;
        file.write_all(&std::fs::read(entry.path())?)?;
        file.sync_all()?;
        files.push(target.to_string_lossy().into_owned());
    }
    files.sort();
    p.exported(ctx).await?;
    Ok(files)
}

/// Allows or forbids gm to use a provider. Returns what the user should know about it.
pub fn switch(ctx: &Ctx, d: &Descriptor, on: bool) -> Result<Vec<String>> {
    config::update::<GlobalConfig, _>(&ctx.paths.global_config(), |c| {
        c.providers.entry(d.id.into()).or_default().enabled = Some(on);
        Ok(())
    })?;
    Ok(if on { remarks(d) } else { vec![] })
}

/// What the user should know before the first use.
pub fn remarks(d: &Descriptor) -> Vec<String> {
    let first = if d.public_only {
        Some("everything sent to this provider is public and may be permanent")
    } else if d.permanent {
        Some("nobody can withdraw what was sent to this provider")
    } else {
        None
    };
    first.iter().chain(d.notes).map(|n| (*n).to_owned()).collect()
}
