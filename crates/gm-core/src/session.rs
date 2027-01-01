//! What every program that uses the core does before its first operation.

use crate::ctx::Ctx;
use crate::error::Result;
use crate::provider::{Registry, is_enabled};
use crate::relay::{self, Relay};
use crate::secretstore::Secret;
use std::path::PathBuf;
use std::sync::Arc;

/// Adds what the enabled providers need. `helper` is a program that answers
/// `git-credential <provider> get` with [`credential`].
pub fn prepare(ctx: &mut Ctx, registry: &Registry, helper: Option<PathBuf>) -> Result<()> {
    ctx.helper_exe = helper;
    ctx.tool_env.clear();
    ctx.git_config.clear();
    ctx.token_hosts.clear();
    ctx.ssh_agent = crate::agent::find(&ctx.paths);
    ctx.tool_env
        .extend(ctx.ssh_agent.as_ref().and_then(crate::agent::variable));
    let mut from_environment = vec![];
    for p in &registry.0 {
        let d = p.descriptor();
        if !is_enabled(ctx, d) {
            continue;
        }
        let more = p.environment(ctx);
        ctx.tool_env.extend(more);
        let settings = p.git_config(ctx);
        ctx.git_config.extend(settings);
        let Some(t) = d.token else { continue };
        let own = std::env::var(t.env).ok().filter(|v| !v.trim().is_empty());
        // Asking the credential store here could open an unlock dialog for every Git command.
        let has_token =
            own.is_some() || relay::offers(d.id) || ctx.config.providers.get(d.id).is_some_and(|c| c.account.is_some());
        if has_token {
            ctx.token_hosts.push((t.git_host.into(), d.id.into()));
        }
        if let Some(token) = own {
            from_environment.push((d.id.to_owned(), Secret::new(token)));
        }
    }
    ctx.token_relay = Relay::serve(from_environment)?.map(Arc::new);
    Ok(())
}

/// The answer to Git's credential protocol, for the provider's own host over HTTPS only. It holds
/// a token, so it goes to Git and nowhere else.
pub fn credential(ctx: &Ctx, registry: &Registry, id: &str, action: &str, input: &str) -> Result<Option<Secret>> {
    if action != "get" {
        return Ok(None);
    }
    let field = |k: &str| input.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix('='));
    let p = registry.get(id)?;
    let d = p.descriptor();
    let Some(t) = d.token else { return Ok(None) };
    if field("protocol") != Some("https") || field("host") != Some(t.git_host) {
        return Ok(None);
    }
    Ok(ctx.token(d)?.map(|(token, _)| {
        let user = t.git_user.map_or_else(|| ctx.account(d.id), str::to_owned);
        Secret::new(format!("username={user}\npassword={}", token.expose()))
    }))
}
