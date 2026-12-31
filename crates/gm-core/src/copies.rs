//! Whether the data of a push left this computer. On some networks a push ends in a program on the
//! same computer, which passes it on later or never. Such a push is not a backup yet.

use crate::bundle_remote;
use crate::ctx::Ctx;
use crate::error::{GmError, Result};
use crate::fsutil::WorkDir;
use crate::git::{Git, Refs};
use crate::provider::{Kind, Provider};
use crate::remote_url::RemoteUrl;
use crate::restore;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CopyState {
    /// Saved here and nowhere else.
    LocalOnly,
    /// Offered to others, but none has said that it has the present state.
    Waiting,
    /// Outside of this computer, as the service or other nodes say.
    Sent,
    /// gm got everything back from outside and it was the same.
    Confirmed,
    /// The official tool or the check reported a problem.
    Failed,
    /// Nothing on this network can tell. Never a reason to believe in a copy.
    Unknown,
}

impl CopyState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LocalOnly => "local_only",
            Self::Waiting => "waiting",
            Self::Sent => "sent",
            Self::Confirmed => "confirmed",
            Self::Failed => "failed",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Replication {
    pub state: CopyState,
    /// Who says so, or what is missing.
    pub detail: String,
    /// How many others have the present state. `None`: nobody counts them.
    pub copies: Option<usize>,
    pub checked_at: String,
    /// The network may drop the copy later, whatever the state says now.
    #[serde(default)]
    pub may_vanish: bool,
}

impl Replication {
    pub fn new(state: CopyState, detail: impl Into<String>) -> Self {
        Self {
            state,
            detail: detail.into(),
            copies: None,
            checked_at: jiff::Timestamp::now().to_string(),
            may_vanish: false,
        }
    }
    pub fn copies(mut self, n: usize) -> Self {
        self.copies = Some(n);
        self
    }
    /// Whether a copy is there and whether it stays are two questions.
    fn of(mut self, provider: &dyn Provider) -> Self {
        self.may_vanish = provider.descriptor().evicts;
        self
    }
    pub fn failed(e: &GmError) -> Self {
        let mut text = e.message.clone();
        if let Some(c) = e.cause.as_ref().and_then(|c| c.lines().find(|l| !l.trim().is_empty())) {
            text = format!("{text}: {c}");
        }
        Self::new(CopyState::Failed, text)
    }
}

/// How gm can read a repository without the copies on this computer.
pub enum ReadBack {
    /// From its own address. The variables keep the official tool away from its cache.
    Restore(Vec<(String, String)>),
    /// The provider did it, and these refs arrived with all of their commits.
    Done(Refs),
    /// Not possible, and why.
    Impossible(String),
}

/// What holds for a provider that has nothing better to say.
pub(crate) fn usual(kind: Kind, url: &RemoteUrl) -> Replication {
    if url.is_local() {
        return Replication::new(
            CopyState::LocalOnly,
            "a directory of this computer; gm cannot tell whether it lies on another device",
        );
    }
    match kind {
        Kind::Decentralized => Replication::new(CopyState::Unknown, "the network does not say who has a copy"),
        Kind::Storage => Replication::new(
            CopyState::Sent,
            "rclone read it from its storage; gm does not know on which computer that is",
        ),
        _ => Replication::new(CopyState::Sent, "the server shows the commits"),
    }
}

/// The state after a push. A problem is part of the answer, because the push itself succeeded.
pub async fn after_push(ctx: &Ctx, provider: &dyn Provider, url: &RemoteUrl) -> Replication {
    ask(ctx, provider, url, true).await
}

/// What the provider says without a read of the whole repository. `announce` also offers the
/// commits to others.
pub async fn ask(ctx: &Ctx, provider: &dyn Provider, url: &RemoteUrl, announce: bool) -> Replication {
    match provider.replication(ctx, url, announce).await {
        Ok(r) => r,
        Err(e) => Replication::failed(&e),
    }
    .of(provider)
}

/// Gets the whole repository from outside of this computer into an empty directory, and compares
/// it with the branches and tags in `expected`.
pub async fn confirm(ctx: &Ctx, provider: &dyn Provider, url: &RemoteUrl, expected: &Refs) -> Replication {
    compare(ctx, provider, url, expected).await.of(provider)
}

async fn compare(ctx: &Ctx, provider: &dyn Provider, url: &RemoteUrl, expected: &Refs) -> Replication {
    if expected.is_empty() {
        return Replication::new(CopyState::Unknown, "there is nothing to compare");
    }
    match read_back(ctx, provider, url).await {
        Ok(Ok(got)) => {
            let different: Vec<&str> = expected
                .iter()
                .filter(|(n, o)| got.get(*n) != Some(*o))
                .map(|(n, _)| n.as_str())
                .collect();
            if different.is_empty() {
                let n = expected.len();
                return Replication::new(
                    CopyState::Confirmed,
                    format!("{n} ref(s) came back from outside with all of their commits"),
                );
            }
            Replication::new(
                CopyState::Waiting,
                format!("the copy outside is older or incomplete: {}", different.join(", ")),
            )
        }
        Ok(Err(why)) => {
            // What the tool says still counts, but it must not look like a check.
            let mut r = match provider.replication(ctx, url, false).await {
                Ok(r) => r,
                Err(e) => return Replication::failed(&e),
            };
            r.detail = format!("{}. gm could not read it back: {why}", r.detail);
            r
        }
        Err(e) => Replication::failed(&e),
    }
}

async fn read_back(ctx: &Ctx, provider: &dyn Provider, url: &RemoteUrl) -> Result<std::result::Result<Refs, String>> {
    if url.is_local() {
        return Ok(Err("it is a directory of this computer".into()));
    }
    let work = WorkDir::new(&ctx.paths.cache)?;
    let variables = match provider.read_back(ctx, url, work.path()).await? {
        ReadBack::Impossible(why) => return Ok(Err(why)),
        ReadBack::Done(refs) => return Ok(Ok(refs)),
        ReadBack::Restore(v) => v,
    };
    let mut ctx = ctx.clone();
    ctx.tool_env.extend(variables);
    let dir = work.path().join("copy");
    if url.scheme == bundle_remote::SCHEME {
        restore::remote_bundle_to_dir(&ctx, url, None, &dir).await?;
    } else {
        restore::remote_to_dir(&ctx, url, &dir).await?;
    }
    Ok(Ok(all_refs(&ctx, &dir).await?))
}

async fn all_refs(ctx: &Ctx, dir: &Path) -> Result<Refs> {
    let git = Git::new(ctx, dir)?;
    let mut refs = git.local_refs("refs/heads/").await?;
    refs.extend(git.local_refs("refs/tags/").await?);
    Ok(refs)
}
