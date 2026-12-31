//! `gm doctor`: shows the checks of the core.

use crate::App;
use crate::output::{Reply, row, table};
use gm_core::doctor::{self, Check};
use gm_core::{ErrorCode, GmError, Result};
use serde_json::json;

fn reply(checks: &[Check]) -> Reply {
    let rows: Vec<Vec<String>> = checks
        .iter()
        .flat_map(|c| {
            let mut r = vec![row([c.status, &c.name, &c.detail])];
            r.extend(c.hint.iter().map(|h| row(["", "", &format!("-> {h}")])));
            r
        })
        .collect();
    let errors = checks.iter().filter(|c| c.status == "error").count();
    let mut reply = Reply::new(json!({ "healthy": errors == 0, "checks": checks }), table(&rows));
    if errors > 0 {
        reply.error = Some(
            GmError::new(ErrorCode::DependencyMissing, format!("{errors} check(s) failed"))
                .hint("see `data.checks`, or the lines marked error"),
        );
    }
    reply
}

pub fn broken_config(e: GmError) -> Reply {
    let mut r = reply(&doctor::broken_config(&e));
    r.error = Some(e);
    r
}

pub async fn run(app: &App, online: bool) -> Result<Reply> {
    Ok(reply(&doctor::run(&app.ctx, &app.registry, &app.cwd, online).await?))
}
