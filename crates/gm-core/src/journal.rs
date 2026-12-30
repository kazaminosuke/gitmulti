//! One file per operation, written before and after each step, so that an interrupted
//! operation can be understood and repaired.

use crate::ctx::Ctx;
use crate::error::{ErrorCode, GmError, Result};
use crate::fsutil::{read_json, write_json};
use crate::git::Repo;
use crate::paths::random_hex;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Running,
    Succeeded,
    /// The main change was made, but a later step failed.
    Partial,
    Failed,
    /// The process ended without finishing.
    Interrupted,
    /// The connection failed during the push and the remote could not be read afterwards.
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RefChange {
    pub name: String,
    pub old: Option<String>,
    pub new: Option<String>,
    /// The old commit is not reachable from the new one.
    pub destructive: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Rescue {
    pub original: String,
    pub commit: String,
    /// Local ref that keeps the commit alive.
    pub local_ref: Option<String>,
    pub remote_ref: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Step {
    pub at: String,
    pub name: String,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Operation {
    pub id: String,
    pub kind: String,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub status: Status,
    pub target: String,
    pub url: String,
    pub changes: Vec<RefChange>,
    pub rescues: Vec<Rescue>,
    pub backup: Option<String>,
    pub steps: Vec<Step>,
    pub error: Option<serde_json::Value>,
    pub note: Option<String>,
}

pub fn now() -> String {
    // Cut, not rounded, so that the time is never in the future.
    let t = jiff::Timestamp::now();
    jiff::Timestamp::from_second(t.as_second()).unwrap_or(t).to_string()
}

/// Time part of generated names. Sorts by time.
pub fn stamp() -> String {
    jiff::Timestamp::now().strftime("%Y%m%dT%H%M%S%3fZ").to_string()
}

pub struct Journal {
    dir: PathBuf,
    pub op: Operation,
}

fn dir(ctx: &Ctx, repo: &Repo) -> PathBuf {
    repo.state_dir(&ctx.paths).join("journal")
}

impl Journal {
    /// The caller must hold the repository lock.
    pub fn begin(ctx: &Ctx, repo: &Repo, kind: &str, target: &str, url: &str, changes: Vec<RefChange>) -> Result<Self> {
        let stamp = stamp();
        let journal = Self {
            dir: dir(ctx, repo),
            op: Operation {
                id: format!("op-{stamp}-{}", random_hex(4)?),
                kind: kind.into(),
                started_at: now(),
                finished_at: None,
                status: Status::Running,
                target: target.into(),
                url: url.into(),
                changes,
                rescues: vec![],
                backup: None,
                steps: vec![],
                error: None,
                note: None,
            },
        };
        journal.save()?;
        Ok(journal)
    }

    pub fn save(&self) -> Result<()> {
        write_json(&self.dir.join(format!("{}.json", self.op.id)), &self.op)
    }

    pub fn step(&mut self, name: &str, ok: bool, detail: Option<String>) -> Result<()> {
        self.op.steps.push(Step {
            at: now(),
            name: name.into(),
            ok,
            detail,
        });
        self.save()
    }

    pub fn finish(mut self, status: Status, error: Option<&GmError>) -> Result<Operation> {
        self.op.status = status;
        self.op.finished_at = Some(now());
        self.op.error = error.and_then(|e| serde_json::to_value(e).ok());
        self.save()?;
        Ok(self.op)
    }
}

/// Newest first.
pub fn list(ctx: &Ctx, repo: &Repo) -> Result<Vec<Operation>> {
    let mut ops: Vec<Operation> = vec![];
    if let Ok(entries) = std::fs::read_dir(dir(ctx, repo)) {
        for path in entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "json"))
        {
            match read_json(&path) {
                Ok(Some(op)) => ops.push(op),
                Ok(None) => {}
                Err(error) => tracing::warn!(%error, "skipped a damaged journal entry"),
            }
        }
    }
    ops.sort_by(|a, b| b.id.cmp(&a.id));
    Ok(ops)
}

pub fn get(ctx: &Ctx, repo: &Repo, id: &str) -> Result<Operation> {
    crate::paths::validate_name("operation", id)?;
    read_json(&dir(ctx, repo).join(format!("{id}.json")))?.ok_or_else(|| {
        GmError::new(ErrorCode::NotFound, format!("no such operation: {id}")).hint("`gm history` lists the operations")
    })
}

/// Marks operations that a dead process left behind. The caller holds the repository lock,
/// so no other operation can be running.
pub async fn recover(ctx: &Ctx, repo: &Repo) -> Result<Vec<String>> {
    let mut found = vec![];
    for mut op in list(ctx, repo)? {
        if op.status == Status::Running {
            op.status = Status::Interrupted;
            op.finished_at = Some(now());
            op.note =
                Some("the process ended before this operation finished; compare `changes` with the remote".into());
            write_json(&dir(ctx, repo).join(format!("{}.json", op.id)), &op)?;
            found.push(op.id);
        }
    }
    // Whatever these refs held for a dead process is on the remote or in its backup.
    for prefix in ["refs/gm/tmp/", "refs/gm/purge/"] {
        for name in repo.git.local_refs(prefix).await?.keys() {
            repo.git.delete_ref(name).await?;
        }
    }
    Ok(found)
}
