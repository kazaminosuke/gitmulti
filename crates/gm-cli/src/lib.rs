//! The `gm` command. Everything here is presentation; the rules live in `gm-core`.

mod args;
mod commands;
mod delegate;
mod doctor;
mod logging;
mod output;
mod providers;

use args::{Cli, Command};
use clap::CommandFactory;
use gm_core::paths::Paths;
use gm_core::provider::{Registry, is_enabled};
use gm_core::relay;
use gm_core::secretstore::{OsStore, Secret};
use gm_core::{Ctx, ErrorCode, GmError, Result};
use output::Reply;
use std::io::IsTerminal;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

pub struct App {
    pub ctx: Ctx,
    pub registry: Registry,
    pub global: args::Global,
    pub cwd: PathBuf,
}

impl App {
    /// Whether a person can answer a question.
    pub fn can_ask(&self) -> bool {
        !self.ctx.non_interactive && std::io::stdin().is_terminal() && std::io::stderr().is_terminal()
    }
}

/// The full command definition, for documentation and tests.
pub fn command() -> clap::Command {
    renamed(Cli::command().name(output::program()))
}

/// Commands in help texts use the name that the user typed, like those in messages.
fn renamed(mut c: clap::Command) -> clap::Command {
    if let Some(t) = c.get_about().map(|t| output::named(&t.to_string())) {
        c = c.about(t);
    }
    if let Some(t) = c.get_long_about().map(|t| output::named(&t.to_string())) {
        c = c.long_about(t);
    }
    if let Some(t) = c.get_after_help().map(|t| output::named(&t.to_string())) {
        c = c.after_help(t);
    }
    if let Some(t) = c.get_after_long_help().map(|t| output::named(&t.to_string())) {
        c = c.after_long_help(t);
    }
    c.mut_args(|a| match a.get_help().map(|t| output::named(&t.to_string())) {
        Some(t) => a.help(t),
        None => a,
    })
    .mut_subcommands(renamed)
}

pub fn main() -> ExitCode {
    let parsed = command()
        .try_get_matches()
        .and_then(|m| <Cli as clap::FromArgMatches>::from_arg_matches(&m));
    let mut cli = match parsed {
        Ok(c) => c,
        Err(e) => return ExitCode::from(usage_error(&e)),
    };
    take_flags(&mut cli);
    let name = name(&cli.command);
    let json = cli.global.json;
    let runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(r) => r,
        Err(e) => {
            return ExitCode::from(output::finish(
                name,
                json,
                Err(GmError::new(ErrorCode::Internal, "cannot start").cause(e)),
            ));
        }
    };
    let result = runtime.block_on(run(cli));
    let code = output::finish(name, json, result);
    tracing::info!(command = name, exit_code = code, "finished");
    ExitCode::from(code)
}

fn usage_error(e: &clap::Error) -> u8 {
    use clap::error::ErrorKind;
    let json = std::env::args_os().take_while(|a| a != "--").any(|a| a == "--json");
    if matches!(e.kind(), ErrorKind::DisplayHelp | ErrorKind::DisplayVersion) || !json {
        let _ = e.print();
        return if e.use_stderr() { 2 } else { 0 };
    }
    let text = e.render().to_string();
    let message = text
        .lines()
        .next()
        .unwrap_or("wrong usage")
        .trim_start_matches("error: ")
        .to_owned();
    let error = GmError::new(ErrorCode::Usage, message)
        .cause(text)
        .hint("`gm --help` and `gm <command> --help` describe the options");
    output::finish("", true, Err(error))
}

fn take_flags(cli: &mut Cli) {
    let g = &mut cli.global;
    match &mut cli.command {
        Command::Init(a)
        | Command::Clone(a)
        | Command::Add(a)
        | Command::Commit(a)
        | Command::Pull(a)
        | Command::Fetch(a)
        | Command::Status(a)
        | Command::Branch(a)
        | Command::Remote(a)
        | Command::Log(a) => delegate::split_flags(&mut a.args, g),
        Command::Restore(a) => delegate::split_flags(&mut a.git, g),
        _ => {}
    }
    g.non_interactive |= g.json;
}

fn name(c: &Command) -> &'static str {
    match c {
        Command::Init(_) => "init",
        Command::Clone(_) => "clone",
        Command::Add(_) => "add",
        Command::Commit(_) => "commit",
        Command::Push(_) => "push",
        Command::Pull(_) => "pull",
        Command::Fetch(_) => "fetch",
        Command::Status(_) => "status",
        Command::Branch(_) => "branch",
        Command::Remote(_) => "remote",
        Command::Log(_) => "log",
        Command::Sync(_) => "sync",
        Command::Restore(_) => "restore",
        Command::History { .. } => "history",
        Command::Config(_) => "config",
        Command::Auth(_) => "auth",
        Command::Account(_) => "account",
        Command::Repo(_) => "repo",
        Command::Provider(_) => "provider",
        Command::Backup(_) => "backup",
        Command::Primary(_) => "primary",
        Command::Doctor { .. } => "doctor",
        Command::Scan(_) => "scan",
        Command::Archive(_) => "archive",
        Command::GitCredential { .. } => "git-credential",
    }
}

async fn run(cli: Cli) -> Result<Reply> {
    let paths = Paths::from_env()?;
    logging::init(&paths, cli.global.verbose);
    if let Err(e) = gm_core::fsutil::WorkDir::sweep(&paths.cache) {
        tracing::warn!(error = %e, "temporary files of an interrupted run could not be removed");
    }
    let cwd = match &cli.global.directory {
        Some(d) => std::path::absolute(d)?,
        None => std::env::current_dir()?,
    };
    if !cwd.is_dir() {
        return Err(GmError::new(
            ErrorCode::NotFound,
            format!("no such directory: {}", cwd.display()),
        ));
    }
    let registry = gm_providers::registry();
    let mut ctx = match Ctx::new(paths.clone(), Arc::new(OsStore)) {
        Ok(c) => c,
        // Diagnosis and repair must work with a broken configuration.
        Err(e) if matches!(cli.command, Command::Doctor { .. }) => return Ok(doctor::broken_config(e)),
        Err(_) if commands::repairs_config(&cli.command) => {
            Ctx::with_config(paths.clone(), Default::default(), Arc::new(OsStore))
        }
        Err(e) => return Err(e),
    };
    ctx.non_interactive = cli.global.non_interactive;
    ctx.helper_exe = std::env::current_exe().ok();
    let mut from_environment = vec![];
    for p in &registry.0 {
        let d = p.descriptor();
        if is_enabled(&ctx, d) {
            let more = p.environment(&ctx);
            ctx.tool_env.extend(more);
            let settings = p.git_config(&ctx);
            ctx.git_config.extend(settings);
        }
        if let Some(t) = d.token
            && is_enabled(&ctx, d)
        {
            let own = std::env::var(t.env).ok().filter(|v| !v.trim().is_empty());
            // Asking the credential store here could open an unlock dialog for every Git command.
            let has_token = own.is_some()
                || relay::offers(d.id)
                || ctx.config.providers.get(d.id).is_some_and(|c| c.account.is_some());
            if has_token {
                ctx.token_hosts.push((t.git_host.into(), d.id.into()));
            }
            if let Some(token) = own {
                from_environment.push((d.id.to_owned(), Secret::new(token)));
            }
        }
    }
    ctx.token_relay = relay::Relay::serve(from_environment)?.map(Arc::new);
    let app = App {
        ctx,
        registry,
        global: cli.global,
        cwd,
    };
    commands::dispatch(&app, cli.command).await
}
