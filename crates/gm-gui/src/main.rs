use anti_webui::prelude::*;
use gm_core::paths::Paths;
use gm_core::secretstore::OsStore;
use gm_core::{Ctx, Result, session};
use gm_gui::app::App as Window;
use gm_gui::backend::Backend;
use gm_gui::{desktop, ui};
use std::io::{Read, Write};
use std::process::ExitCode;
use std::sync::Arc;

/// Git starts this program again to ask for a token. It never shows a window then.
fn credential(provider: &str, action: &str) -> Result<()> {
    let ctx = Ctx::new(Paths::from_env()?, Arc::new(OsStore))?;
    let mut question = String::new();
    std::io::stdin().take(1 << 16).read_to_string(&mut question)?;
    let registry = gm_providers::registry();
    if let Some(answer) = session::credential(&ctx, &registry, provider, action, &question)? {
        write!(std::io::stdout(), "{}\n\n", answer.expose())?;
    }
    Ok(())
}

/// Git has to find its helpers too, so this program starts again with the complete PATH.
fn with_usual_places() {
    use std::os::unix::process::CommandExt;
    let path = std::env::var_os("PATH").unwrap_or_default();
    let more = std::env::home_dir().and_then(|home| desktop::complete_path(&path, &home));
    if let (Some(path), Ok(own)) = (more, std::env::current_exe()) {
        // Without success, the window opens with what there is.
        let error = std::process::Command::new(own).env("PATH", path).exec();
        eprintln!("the PATH could not be completed: {error}");
    }
}

fn backend() -> Result<&'static Backend> {
    let backend = Backend::new(
        Paths::from_env()?,
        Arc::new(OsStore),
        gm_providers::registry(),
        std::env::current_exe().ok(),
    )?;
    Ok(Box::leak(Box::new(backend)))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] => {
            with_usual_places();
            backend()
        }
        ["git-credential", provider, action] => {
            return match credential(provider, action) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("{e}");
                    ExitCode::from(e.code.exit_code())
                }
            };
        }
        ["--version" | "-V"] => {
            println!("gmulti-gui {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        _ => {
            eprintln!("usage: gmulti-gui [--version]\nThe command `gmulti` does everything else.");
            return ExitCode::from(2);
        }
    };
    let backend = match result {
        Ok(b) => b,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(e.code.exit_code());
        }
    };
    let run = App::new()
        .title("GitMulti")
        .app_id("gmulti-gui")
        .size(1180, 800)
        .run(move || {
            let app = Window::new(backend);
            app.begin();
            ui::root(app)
        });
    match run {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("the window could not be opened: {e}");
            ExitCode::FAILURE
        }
    }
}
