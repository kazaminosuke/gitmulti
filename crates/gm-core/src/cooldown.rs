//! Remembers that a service asked gm to wait, so that the next command does not ask again too early.

use crate::ctx::Ctx;
use crate::error::{ErrorCode, GmError, Result};
use crate::fsutil::{Lock, read_json, write_json};
use crate::provider::Descriptor;
use crate::remote_url::RemoteUrl;
use jiff::Timestamp;
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Used when the service does not say how long to wait.
const DEFAULT_SECS: u64 = 60;
const MAX_SECS: u64 = 24 * 3600;

type Until = BTreeMap<String, String>;

/// Where one service's waiting time is kept.
#[derive(Debug, Clone)]
pub struct Cooldown {
    path: PathBuf,
    key: String,
}

impl Cooldown {
    pub fn new(ctx: &Ctx, d: &Descriptor) -> Self {
        // The user's own server has nothing to do with the limits of the public one.
        let own = ctx.config.providers.get(d.id).and_then(|p| p.endpoint.as_deref());
        Self {
            path: ctx.paths.state.join("cooldown.json"),
            key: own.map_or_else(|| d.id.to_owned(), |e| format!("{}:{e}", d.id)),
        }
    }

    /// The generic provider stands for many servers, which do not share a limit.
    pub fn for_url(ctx: &Ctx, d: &Descriptor, url: &RemoteUrl) -> Self {
        let mut c = Self::new(ctx, d);
        if d.hosts.is_empty() {
            c.key = format!("{}:{}", d.id, url.host.as_deref().unwrap_or(""));
        }
        c
    }

    fn load(&self) -> Until {
        // A damaged file only means that gm asks the service again.
        read_json(&self.path).ok().flatten().unwrap_or_default()
    }

    pub fn check(&self) -> Result<()> {
        let until = self.load().get(&self.key).and_then(|t| t.parse::<Timestamp>().ok());
        let left = until.map_or(0, |t| t.as_second() - Timestamp::now().as_second());
        // A clock that was set back must not block a service for years.
        if left <= 0 || left > MAX_SECS as i64 {
            return Ok(());
        }
        Err(GmError::new(
            ErrorCode::RateLimited,
            format!("the service asked gm to wait; {left} second(s) are left"),
        )
        .target(&self.key)
        .details(serde_json::json!({ "retry_after_secs": left }))
        .hint("nothing was sent; run the command again after that time"))
    }

    /// Records the error if it is about a rate limit.
    pub fn note(&self, e: &GmError) {
        if e.code != ErrorCode::RateLimited {
            return;
        }
        let secs = e
            .details
            .as_ref()
            .and_then(|d| d["retry_after_secs"].as_u64())
            .unwrap_or(DEFAULT_SECS)
            .clamp(1, MAX_SECS);
        let Ok(_lock) = Lock::acquire(&self.path.with_extension("lock"), "the waiting times") else {
            return;
        };
        let now = Timestamp::now().as_second();
        let mut all = self.load();
        all.retain(|_, t| t.parse::<Timestamp>().is_ok_and(|t| t.as_second() > now));
        if let Ok(t) = Timestamp::from_second(now + secs as i64) {
            all.insert(self.key.clone(), t.to_string());
            let _ = write_json(&self.path, &all);
        }
    }
}
