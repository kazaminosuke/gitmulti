//! One test for every provider: the operations that people rely on, against a repository that
//! exists only for this purpose. Writes nowhere else.

use crate::config::{self, BackupTarget, RepoConfig, Visibility};
use crate::copies::{self, CopyState};
use crate::ctx::Ctx;
use crate::error::{ErrorCode, GmError, Result};
use crate::fsutil::{WorkDir, read_json, write_json};
use crate::git::{Git, Refs, Repo, heads_and_tags};
use crate::journal::{Journal, RefChange, Status, now};
use crate::provider::{Capability, CreateRepo, Implementation, Provider, Registry, RepoInfo, Support, require_enabled};
use crate::push::{self, PushOutcome, PushRequest};
use crate::rebuild::{self, RebuildRequest};
use crate::remote_url::RemoteUrl;
use crate::setup::{ToolState, tool_state};
use crate::stage::{self, Stage};
use crate::sync::{self, SyncRequest, TargetStatus};
use crate::transfer::{self, Options, is_rescue_ref};
use crate::{lfs, restore};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Arc;

/// The branch that marks a test repository. It stays there for the next run.
pub const MARKER: &str = "refs/heads/gmulti-verify";
/// First commit of that branch. Every other ref that gm removes must contain such a commit.
const TITLE: &str = "gmulti verify: repository for automatic tests";
const EXTRA: &str = "refs/heads/gmulti-verify-extra";
const LATER: &str = "refs/heads/gmulti-verify-later";
const TAG: &str = "refs/tags/gmulti-verify-tag";
const TEXT: &str = "This repository is only for `gmulti provider verify`. It may be deleted at any time.\n";

#[derive(Clone)]
pub struct VerifyRequest {
    pub provider: Arc<dyn Provider>,
    /// The test repository. `None` creates one.
    pub url: Option<RemoteUrl>,
    /// Create the test repository first. An existing one is used again.
    pub create: Option<CreateRepo>,
    /// What the user says about the repository when no API can tell.
    pub visibility: Visibility,
    /// Sign the test commits with the user's own Git identity, for services that refuse others.
    pub own_identity: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Passed,
    Failed,
    /// Not possible with this provider, or an earlier step has to work first.
    Skipped,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Check {
    pub name: String,
    pub result: Verdict,
    /// The features that this step has shown.
    pub covers: Vec<String>,
    pub detail: String,
    pub error: Option<serde_json::Value>,
}

/// The result of the last run. It holds no credentials and no content.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Record {
    pub provider: String,
    pub url: String,
    /// The name that gm gave to the repository. The next run with this name uses it again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<String>,
    pub started_at: String,
    pub finished_at: String,
    pub gm_version: String,
    pub tools: Vec<(String, Option<String>)>,
    pub checks: Vec<Check>,
}

impl Record {
    pub fn count(&self, v: Verdict) -> usize {
        self.checks.iter().filter(|c| c.result == v).count()
    }
    /// Whether the last run has shown that a feature works. `None` means that it says nothing.
    pub fn shows(&self, c: Capability) -> Option<bool> {
        let mut seen = None;
        for x in self.checks.iter().filter(|x| x.covers.iter().any(|n| n == c.as_str())) {
            match x.result {
                Verdict::Failed => return Some(false),
                Verdict::Passed => seen = Some(true),
                Verdict::Skipped => {}
            }
        }
        seen
    }
}

fn path(ctx: &Ctx, id: &str) -> PathBuf {
    ctx.paths.state.join("verify").join(format!("{id}.json"))
}

/// The last run, if there was one.
pub fn record(ctx: &Ctx, id: &str) -> Option<Record> {
    read_json(&path(ctx, id)).ok().flatten()
}

/// What [`run`] would do, in order.
pub const STEPS: &[&str] = &[
    "account",
    "create_repository",
    "first_push",
    "repository_list",
    "repository_info",
    "incremental_push",
    "push_without_changes",
    "tag",
    "clone",
    "lfs",
    "fetch_and_restore_branch",
    "force_push_is_refused",
    "force_push_saves_old_commits",
    "branch_deletion_is_protected",
    "failed_sync_is_retried",
    "primary_is_rebuilt",
    "copy_outside",
    "cleanup",
];

type Outcome = Result<String>;

struct Run<'a> {
    ctx: &'a Ctx,
    registry: &'a Registry,
    provider: Arc<dyn Provider>,
    url: RemoteUrl,
    visibility: Visibility,
    repo: Repo,
    /// Holds the other repositories of this run.
    room: PathBuf,
    /// The first commit of the marker branch.
    root: String,
    checks: Vec<Check>,
}

fn broken(message: impl Into<String>) -> GmError {
    GmError::new(ErrorCode::Rejected, message)
}

fn supported(p: &dyn Provider, c: Capability) -> bool {
    !matches!(p.descriptor().support(c), Support::No(_))
}

fn note(checks: &mut Vec<Check>, name: &str, covers: &[Capability], result: Verdict, detail: String) {
    checks.push(Check {
        name: name.into(),
        result,
        covers: covers.iter().map(|c| c.as_str().into()).collect(),
        detail,
        error: None,
    });
}

fn finish(checks: &mut Vec<Check>, name: &str, covers: &[Capability], outcome: Outcome) -> bool {
    match outcome {
        Ok(detail) => {
            note(checks, name, covers, Verdict::Passed, detail);
            true
        }
        Err(e) => {
            note(checks, name, covers, Verdict::Failed, e.message.clone());
            if let Some(last) = checks.last_mut() {
                last.error = serde_json::to_value(&e).ok();
            }
            false
        }
    }
}

/// Refs of any address, whatever carries them.
async fn refs_of(ctx: &Ctx, git: &Git, url: &RemoteUrl) -> Result<Refs> {
    heads_and_tags(&if stage::is_stored(url) {
        stage::refs(ctx, git, url).await?
    } else {
        git.ls_remote(url.as_str()).await?
    })
}

async fn commit(repo: &Repo, file: &str, text: &str, message: &str) -> Result<String> {
    let dir = repo.common_dir.parent().unwrap_or(&repo.common_dir);
    std::fs::write(dir.join(file), text)?;
    repo.git.ok(["add", "--", file]).await?;
    // The user's hooks and signing keys have nothing to do with this repository.
    repo.git
        .ok([
            "commit",
            "--quiet",
            // The files of an earlier run can already have this content.
            "--allow-empty",
            "--no-verify",
            "--no-gpg-sign",
            "-m",
            message,
        ])
        .await?;
    repo.git.ok(["rev-parse", "HEAD"]).await
}

impl Run<'_> {
    async fn refs(&self) -> Result<Refs> {
        refs_of(self.ctx, &self.repo.git, &self.url).await
    }

    async fn push(&self, change: impl FnOnce(&mut PushRequest)) -> Result<PushOutcome> {
        let mut r = PushRequest {
            destination: Some("origin".into()),
            // The test content is public by nature.
            allow_public: true,
            ..Default::default()
        };
        change(&mut r);
        push::run(self.ctx, self.registry, &self.repo, &r).await
    }

    /// Pushes and compares what the remote then has with what it should have.
    async fn send(&self, spec: &str, name: &str) -> Outcome {
        self.push(|r| r.refspecs = vec![spec.into()]).await?;
        let source = spec.split(':').next().unwrap_or(spec).trim_start_matches('+');
        let want = self.repo.git.ok(["rev-parse", source]).await?;
        self.expect(name, Some(&want)).await
    }

    async fn expect(&self, name: &str, want: Option<&str>) -> Outcome {
        let refs = self.refs().await?;
        let is = refs.get(name).map(String::as_str);
        if is == want {
            return Ok(match is {
                Some(o) => format!("{name} is {}", &o[..12.min(o.len())]),
                None => format!("{name} is gone"),
            });
        }
        Err(broken(format!(
            "{name} should be {} on the remote, but it is {}",
            want.unwrap_or("absent"),
            is.unwrap_or("absent")
        )))
    }

    async fn check(&mut self, name: &str, covers: &[Capability], outcome: Outcome) -> bool {
        finish(&mut self.checks, name, covers, outcome)
    }

    fn skip(&mut self, name: &str, covers: &[Capability], why: &str) {
        note(&mut self.checks, name, covers, Verdict::Skipped, why.into());
    }

    async fn listed(&self) -> Outcome {
        let all = self.provider.list_repos(self.ctx, 1000).await?;
        // The list may use another form of the name than the address.
        let mut names = vec![self.provider.repo_name(&self.url)];
        if let Ok(i) = self.provider.repo_info(self.ctx, &names[0]).await {
            names.push(i.name);
        }
        let mine = self.url.identity();
        let found = all.iter().any(|r| {
            names.contains(&r.name)
                || r.clone_url
                    .as_deref()
                    .and_then(|u| RemoteUrl::parse(u, &[]).ok())
                    .is_some_and(|u| u.as_str() == self.url.as_str() || (mine.is_some() && u.identity() == mine))
        });
        if found {
            Ok(format!("{} repositories, with this one", all.len()))
        } else {
            Err(broken(format!(
                "the list has {} repositories, but not this one",
                all.len()
            )))
        }
    }

    async fn info(&self) -> Result<(Visibility, String)> {
        let i = self
            .provider
            .repo_info(self.ctx, &self.provider.repo_name(&self.url))
            .await?;
        let text = format!(
            "{}, default branch {}",
            i.visibility.as_str(),
            i.default_branch.as_deref().unwrap_or("not reported")
        );
        Ok((i.visibility, text))
    }

    /// Copies the whole repository to an empty directory and compares it.
    async fn clone(&self, dir: &str) -> Result<restore::RestoredDir> {
        self.provider.before_read(self.ctx, &self.url).await?;
        let copy = restore::remote_to_dir(self.ctx, &self.url, &self.room.join(dir)).await?;
        let there = self.refs().await?;
        for (n, o) in &there {
            if copy.refs.get(n) != Some(o) {
                return Err(broken(format!("the copy has another commit for {n}")));
            }
        }
        let git = Git::new(self.ctx, self.room.join(dir))?;
        git.ok(["fsck", "--strict", "--no-dangling", "--connectivity-only"])
            .await?;
        Ok(copy)
    }

    async fn lfs(&self) -> Outcome {
        let dir = self.repo.common_dir.parent().unwrap_or(&self.repo.common_dir);
        self.repo.git.ok(["lfs", "install", "--local", "--skip-smudge"]).await?;
        std::fs::write(
            dir.join(".gitattributes"),
            "*.bin filter=lfs diff=lfs merge=lfs -text\n",
        )?;
        self.repo.git.ok(["add", "--", ".gitattributes"]).await?;
        // Always the same content, so that repeated runs need no more space.
        let head = commit(&self.repo, "sample.bin", &TEXT.repeat(20), "Add a Git LFS file").await?;
        let pointers = lfs::pointers(&self.repo.git, std::slice::from_ref(&head), &[]).await?;
        if pointers.is_empty() {
            return Err(broken("Git LFS did not make a pointer"));
        }
        self.send(MARKER, MARKER).await?;
        let copy = self.clone("lfs").await?;
        if copy.lfs_files != pointers.len() {
            return Err(broken("the Git LFS file did not come back").cause(copy.warnings.join("; ")));
        }
        Ok(format!("{} file(s) came back", copy.lfs_files))
    }

    async fn restore_branch(&self) -> Outcome {
        self.provider.before_read(self.ctx, &self.url).await?;
        let dir = self.room.join("fetched");
        let git = Git::new(self.ctx, &self.room)?;
        git.ok(["init", "--quiet", "--template=", "--", &dir.to_string_lossy()])
            .await?;
        let repo = Repo::discover(self.ctx, &dir).await?;
        let got = restore::from_remote(self.ctx, &repo, &self.url, "test", Some(MARKER), Some("restored")).await;
        forget(self.ctx, &repo);
        let got = got?;
        let want = self.refs().await?.remove(MARKER).unwrap_or_default();
        if got.commit != want {
            return Err(broken("the restored branch has another commit"));
        }
        Ok(format!("the branch came back as {}", &want[..12]))
    }

    /// The plan ID, after checking that nothing has happened yet.
    async fn refused(&self, change: impl Fn(&mut PushRequest)) -> Result<String> {
        let before = self.refs().await?;
        let plan = match self.push(&change).await {
            Err(e) if e.code == ErrorCode::ConfirmationRequired => e
                .details
                .as_ref()
                .and_then(|d| d["plan"]["id"].as_str())
                .map(str::to_owned)
                .ok_or_else(|| broken("the refusal has no plan"))?,
            Err(e) => return Err(e),
            Ok(_) => return Err(broken("gm did not ask for a confirmation")),
        };
        if self.refs().await? != before {
            return Err(broken("the remote changed before the confirmation"));
        }
        Ok(plan)
    }

    async fn confirmed(&self, change: impl Fn(&mut PushRequest)) -> Outcome {
        let old = self
            .refs()
            .await?
            .get(EXTRA)
            .cloned()
            .ok_or_else(|| broken("the test branch is missing"))?;
        let plan = self.refused(&change).await?;
        self.push(|r| {
            change(r);
            r.confirm = Some(plan);
        })
        .await?;
        let prefix = &self.ctx.config.backup.rescue_prefix;
        let refs = self.refs().await?;
        let saved = refs.iter().find(|(n, o)| is_rescue_ref(prefix, n) && **o == old);
        let (name, _) = saved.ok_or_else(|| broken("the old commit was not saved on the remote"))?;
        Ok(format!("the old commit is in {name}"))
    }

    async fn sync_again(&self) -> Outcome {
        // Here a local repository is the primary, and the tested one is its backup.
        let primary = self.room.join("primary.git");
        let git = &self.repo.git;
        git.ok([
            "init",
            "--quiet",
            "--bare",
            "--template=",
            "--",
            &primary.to_string_lossy(),
        ])
        .await?;
        git.ok(["remote", "add", "local", &primary.to_string_lossy()]).await?;
        git.ok(["checkout", "--quiet", "-b", "gmulti-verify-later"]).await?;
        let want = commit(&self.repo, "later.txt", TEXT, "Add a commit for a backup").await?;
        git.ok(["push", "--quiet", "--no-verify", "local", MARKER, LATER])
            .await?;
        git.ok(["checkout", "--quiet", "gmulti-verify"]).await?;
        let id = self.provider.descriptor().id;
        self.configure(|c| {
            c.primary = "local".into();
            c.primary_visibility = self.visibility;
            c.backups = vec![BackupTarget {
                name: "service".into(),
                url: self.url.as_str().into(),
                provider: id.into(),
                visibility: self.visibility,
                enabled: true,
                allow_public: true,
                after_push: None,
                lfs: None,
            }];
        })?;
        // A provider that is off makes the first attempt fail without any use of the service. The
        // address decides which one is asked.
        let mut off = self.ctx.clone();
        for id in [id, self.registry.for_url(&self.url)?.descriptor().id] {
            off.config.providers.entry(id.into()).or_default().enabled = Some(false);
        }
        let first = sync::run(&off, self.registry, &self.repo, &SyncRequest::default()).await?;
        if first.targets.iter().any(|t| t.status != TargetStatus::Failed) {
            return Err(broken("the first synchronisation should have failed"));
        }
        let again = SyncRequest {
            retry_failed: true,
            ..Default::default()
        };
        let second = sync::run(self.ctx, self.registry, &self.repo, &again).await?;
        // Whether others have a copy already is the question of another step.
        let sent = |t: &&sync::TargetReport| t.replication.is_none();
        if let Some(e) = second.targets.iter().filter(sent).find_map(|t| t.error.clone()) {
            return Err(e);
        }
        if second.targets.is_empty() {
            return Err(broken("the failure was not remembered"));
        }
        self.expect(LATER, Some(&want)).await?;
        let third = sync::run(self.ctx, self.registry, &self.repo, &again).await?;
        let done = |t: &sync::TargetReport| matches!(t.status, TargetStatus::Synced | TargetStatus::UpToDate);
        if second.targets.iter().all(done) && !third.targets.is_empty() {
            return Err(broken("a successful target was tried again"));
        }
        Ok("the second attempt sent what the first one could not".into())
    }

    async fn rebuild_primary(&self) -> Outcome {
        let fresh = self.room.join("new-primary.git");
        let git = &self.repo.git;
        git.ok([
            "init",
            "--quiet",
            "--bare",
            "--template=",
            "--",
            &fresh.to_string_lossy(),
        ])
        .await?;
        git.ok(["remote", "add", "fresh", &fresh.to_string_lossy()]).await?;
        self.configure(|c| {
            c.primary = "fresh".into();
            c.primary_visibility = self.visibility;
            c.backups = vec![];
        })?;
        let request = RebuildRequest {
            source: self.url.clone(),
            source_provider: self.provider.clone(),
            source_name: "service".into(),
            allow_public: true,
            dry_run: false,
        };
        rebuild::run(self.ctx, self.registry, &self.repo, &request).await?;
        let prefix = &self.ctx.config.backup.rescue_prefix;
        let mut want = self.refs().await?;
        want.retain(|n, _| !is_rescue_ref(prefix, n));
        let url = RemoteUrl::parse(&fresh.to_string_lossy(), &[])?;
        if refs_of(self.ctx, git, &url).await? != want {
            return Err(broken("the new primary has other commits than the backup"));
        }
        Ok(format!("{} branches and tags with the same commit IDs", want.len()))
    }

    /// Reads everything back from outside of this computer, where that is possible.
    async fn outside(&mut self) {
        let name = "copy_outside";
        let expected = match self.refs().await {
            Ok(r) => r,
            Err(e) => {
                self.check(name, &[], Err(e)).await;
                return;
            }
        };
        let r = copies::confirm(self.ctx, self.provider.as_ref(), &self.url, &expected).await;
        match r.state {
            CopyState::Confirmed => self.check(name, &[], Ok(r.detail)).await,
            CopyState::Failed => self.check(name, &[], Err(broken(r.detail))).await,
            // Others may need time, and some networks never tell. gm cannot call either a failure.
            s => {
                self.skip(name, &[], &format!("{}: {}", s.as_str(), r.detail));
                true
            }
        };
    }

    fn configure(&self, change: impl FnOnce(&mut RepoConfig)) -> Result<()> {
        config::update::<RepoConfig, _>(&self.repo.config_path(), |c| {
            change(c);
            Ok(())
        })
    }

    /// Deletes what this kind of test creates. A ref whose history does not begin with the marker
    /// commit belongs to somebody else and stays.
    async fn cleanup(&self) -> Outcome {
        self.configure(|c| {
            c.primary = "origin".into();
            c.backups = vec![];
        })?;
        let (dest, _, _) = push::resolve_destination(self.ctx, self.registry, &self.repo, Some("origin")).await?;
        let objects = self.repo.common_dir.join("objects");
        let stage = if stage::is_stored(&self.url) {
            Some(Stage::open(self.ctx, &self.repo.git, Some(&objects), &self.url).await?)
        } else {
            None
        };
        let via = stage
            .as_ref()
            .map_or_else(|| self.repo.clone(), |s| s.redirect_repo(&self.repo));
        let remote = transfer::read_refs(&via, &dest).await?;
        let mut changes = vec![];
        for (name, old) in heads_and_tags(&remote)? {
            if name != MARKER && self.is_ours(&name, &old).await? {
                changes.push(RefChange {
                    name,
                    old: Some(old),
                    new: None,
                    destructive: true,
                });
            }
        }
        if changes.is_empty() {
            return Ok("nothing was left".into());
        }
        let options = Options {
            no_rescue: true,
            ..Default::default()
        };
        let mut journal = Journal::begin(self.ctx, &self.repo, "verify", "origin", "", changes.clone())?;
        let applied = transfer::apply(self.ctx, &via, &dest, &remote, &changes, &options, &mut journal).await;
        let applied = match applied {
            Ok(a) => push::store(self.ctx, stage.as_ref(), None, a, &mut journal).await,
            Err(e) => Err(e),
        };
        journal.finish(
            if applied.is_ok() {
                Status::Succeeded
            } else {
                Status::Failed
            },
            applied.as_ref().err(),
        )?;
        applied?;
        let left = self.refs().await?;
        if let Some(c) = changes.iter().find(|c| left.contains_key(&c.name)) {
            return Err(broken(format!("{} is still there", c.name)));
        }
        Ok(format!("{} refs were deleted; {MARKER} stays", changes.len()))
    }

    async fn is_ours(&self, name: &str, oid: &str) -> Result<bool> {
        let known = is_rescue_ref(&self.ctx.config.backup.rescue_prefix, name)
            || name.starts_with(EXTRA)
            || name == LATER
            || name == TAG;
        Ok(known
            && self
                .repo
                .git
                .is_ancestor(&self.root, &format!("{oid}^{{commit}}"))
                .await?
                == Some(true))
    }
}

/// The state that gm keeps for a repository, of one that exists only for this test.
fn forget(ctx: &Ctx, repo: &Repo) {
    let dir = ctx.paths.repo_state(&repo.id);
    if let Err(e) = std::fs::remove_dir_all(&dir)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(error = %e, "the state of a test repository could not be removed");
    }
}

/// Finds the first commit of an earlier run, or refuses a repository that has other content.
async fn earlier_run(ctx: &Ctx, repo: &Repo, p: &dyn Provider, url: &RemoteUrl) -> Result<Option<String>> {
    let refs = refs_of(ctx, &repo.git, url).await?;
    if refs.is_empty() {
        return Ok(None);
    }
    let foreign = |name: &str| {
        GmError::new(ErrorCode::Rejected, "this is not a test repository")
            .cause(format!("it has {name}, which gm did not make for a test"))
            .target(url.display())
            .hint(
                "use an empty repository, or `--create <name>`; gm never tests with a repository that holds something",
            )
    };
    if !refs.contains_key(MARKER) {
        return Err(foreign(refs.keys().next().map_or("", String::as_str)));
    }
    p.before_read(ctx, url).await?;
    let objects = repo.common_dir.join("objects");
    let stage = if stage::is_stored(url) {
        Some(Stage::open(ctx, &repo.git, Some(&objects), url).await?)
    } else {
        None
    };
    let at = stage.as_ref().map_or(url, |s| s.at());
    repo.git
        .ok([
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-write-fetch-head",
            "--",
            at.as_str(),
            "+refs/heads/*:refs/gm/verify/heads/*",
            "+refs/tags/*:refs/gm/verify/tags/*",
        ])
        .await?;
    let roots = repo.git.ok(["rev-list", "--max-parents=0", &refs[MARKER]]).await?;
    let title = repo.git.ok(["log", "-1", "--format=%s", roots.trim()]).await;
    if roots.lines().count() != 1 || title.ok().as_deref() != Some(TITLE) {
        return Err(foreign(MARKER));
    }
    // Something else in the repository means that a person uses it.
    for (name, oid) in &refs {
        if repo.git.is_ancestor(roots.trim(), &format!("{oid}^{{commit}}")).await? != Some(true) {
            return Err(foreign(name));
        }
    }
    Ok(Some(roots.trim().to_owned()))
}

async fn account(ctx: &Ctx, p: &dyn Provider) -> Outcome {
    let s = p.auth_status(ctx).await?;
    if s.authenticated {
        Ok(s.account.unwrap_or_else(|| "logged in".into()))
    } else {
        Err(GmError::new(ErrorCode::AuthRequired, "not logged in")
            .cause(s.detail.unwrap_or_default())
            .hint(format!("`gm provider setup {}` shows what to do", p.descriptor().id)))
    }
}

/// Runs the whole test and stores the result. An error means that the test could not start; a
/// failed step is a part of the record.
pub async fn run(ctx: &Ctx, registry: &Registry, r: &VerifyRequest) -> Result<Record> {
    use Capability as C;
    let p = r.provider.clone();
    let d = p.descriptor();
    require_enabled(ctx, d)?;
    d.require(C::Push)?;
    let started_at = now();
    let work = WorkDir::new(&ctx.paths.cache)?;
    let room = work.path().to_owned();
    let dir = room.join("work");
    let outer = Git::new(ctx, &room)?;
    outer
        .ok([
            "-c",
            "init.defaultBranch=gmulti-verify",
            "init",
            "--quiet",
            "--template=",
            "--",
            &dir.to_string_lossy(),
        ])
        .await?;
    let mut repo = Repo::discover(ctx, &dir).await?;
    if !r.own_identity {
        for who in ["AUTHOR", "COMMITTER"] {
            repo.git = repo
                .git
                .with_env(&format!("GIT_{who}_NAME"), "gmulti verify")
                .with_env(&format!("GIT_{who}_EMAIL"), "verify@gmulti.invalid");
        }
    }

    let mut checks = vec![];
    if supported(p.as_ref(), C::AuthStatus) {
        let outcome = account(ctx, p.as_ref()).await;
        finish(&mut checks, "account", &[C::AuthStatus], outcome);
    } else {
        note(
            &mut checks,
            "account",
            &[],
            Verdict::Skipped,
            "this provider has no accounts".into(),
        );
    }

    let mut url = r.url.clone();
    let mut visibility = r.visibility;
    if let Some(request) = &r.create {
        d.require(C::RepoCreate)?;
        commit(&repo, "README.md", TEXT, TITLE).await?;
        let mut request = request.clone();
        request.repo_dir = Some(dir.clone());
        // Some services allow several repositories with one name, so the refusal of a second one
        // is not enough to keep their number small.
        let before = record(ctx, d.id)
            .filter(|b| b.created.as_ref() == Some(&request.name))
            .and_then(|b| RemoteUrl::parse(&b.url, &ctx.config.security.allowed_schemes).ok());
        let known = match before {
            Some(u) if matches!(earlier_run(ctx, &repo, p.as_ref(), &u).await, Ok(Some(_))) => Some(u),
            _ => None,
        };
        let reused = "it exists already and is used again";
        let made = match &known {
            Some(u) => Ok(RepoInfo {
                name: request.name.clone(),
                clone_url: Some(u.as_str().into()),
                web_url: None,
                visibility: p.visibility(ctx, u).await.unwrap_or_default(),
                default_branch: None,
                size_bytes: None,
            }),
            None => p.create_repo(ctx, &request).await,
        };
        let made = match made {
            Ok(i) if known.is_some() => {
                note(&mut checks, "create_repository", &[], Verdict::Skipped, reused.into());
                i
            }
            Ok(i) => {
                let text = format!("{} ({})", i.name, i.visibility.as_str());
                finish(&mut checks, "create_repository", &[C::RepoCreate], Ok(text));
                i
            }
            // One test repository is enough, so an earlier one is used again.
            Err(e) if matches!(e.code, ErrorCode::Rejected) && supported(p.as_ref(), C::RepoInfo) => {
                let i = p.repo_info(ctx, &request.name).await.map_err(|_| e)?;
                note(&mut checks, "create_repository", &[], Verdict::Skipped, reused.into());
                i
            }
            Err(e) => return Err(e),
        };
        if visibility == Visibility::Unknown {
            visibility = made.visibility;
        }
        url = match made.clone_url {
            Some(u) => Some(RemoteUrl::parse(&u, &ctx.config.security.allowed_schemes)?),
            None => None,
        };
    } else {
        let why = "the repository was given".into();
        note(&mut checks, "create_repository", &[], Verdict::Skipped, why);
    }
    let url = url.ok_or_else(|| {
        GmError::new(ErrorCode::Usage, "name the test repository")
            .hint("pass --repo <url> for an empty repository, or --create <name>")
    })?;

    let root = match earlier_run(ctx, &repo, p.as_ref(), &url).await? {
        Some(root) => {
            let tip = "refs/gm/verify/heads/gmulti-verify";
            repo.git.ok(["checkout", "--quiet", "-B", "gmulti-verify", tip]).await?;
            root
        }
        None if r.create.is_some() => repo.git.ok(["rev-parse", "HEAD"]).await?,
        None => commit(&repo, "README.md", TEXT, TITLE).await?,
    };
    // Official tools may have added a remote when they created the repository.
    let known = repo.git.ok(["remote"]).await?;
    let known = known.lines().any(|l| l == "origin");
    let args = if known {
        ["remote", "set-url", "origin", url.as_str()]
    } else {
        ["remote", "add", "origin", url.as_str()]
    };
    repo.git.ok(args).await?;
    let mut t = Run {
        ctx,
        registry,
        provider: p.clone(),
        url: url.clone(),
        visibility,
        repo,
        room,
        root,
        checks,
    };
    t.configure(|c| c.primary_visibility = visibility)?;
    let result = steps(&mut t).await;
    forget(ctx, &t.repo);
    result?;

    let mut tools = vec![];
    for tool in d.tools {
        let ToolState { name, version, .. } = tool_state(ctx, tool).await;
        tools.push((name.to_owned(), version));
    }
    let record = Record {
        provider: d.id.into(),
        url: url.display(),
        created: r.create.as_ref().map(|c| c.name.clone()),
        started_at,
        finished_at: now(),
        gm_version: env!("CARGO_PKG_VERSION").into(),
        tools,
        checks: t.checks,
    };
    write_json(&path(ctx, d.id), &record)?;
    Ok(record)
}

async fn steps(t: &mut Run<'_>) -> Result<()> {
    use Capability as C;
    let p = t.provider.clone();
    let can = |c| p.descriptor().feature(c).implementation == Implementation::Implemented;

    // A commit of its own shows that something arrives, also in a repository that is used again.
    let nonce = crate::paths::random_hex(8)?;
    commit(&t.repo, "run.txt", &format!("{nonce}\n"), "Begin a test").await?;
    let outcome = t.send(MARKER, MARKER).await;
    if !t.check("first_push", &[C::Push, C::BranchCreate], outcome).await {
        for name in &STEPS[3..] {
            t.skip(name, &[], "the first push failed");
        }
        return Ok(());
    }
    if can(C::RepoList) {
        let outcome = t.listed().await;
        t.check("repository_list", &[C::RepoList], outcome).await;
    } else {
        t.skip("repository_list", &[], "the provider has no list");
    }
    if can(C::RepoInfo) {
        // `unknown` is an honest answer, but it shows nothing.
        let (covers, outcome): (&[C], _) = match t.info().await {
            Ok((Visibility::Unknown, text)) => (&[C::RepoInfo], Ok(text)),
            Ok((_, text)) => (&[C::RepoInfo, C::Visibility], Ok(text)),
            Err(e) => (&[C::RepoInfo], Err(e)),
        };
        t.check("repository_info", covers, outcome).await;
    } else {
        t.skip("repository_info", &[], "the provider has no such question");
    }
    commit(&t.repo, "run.txt", &format!("{nonce} again\n"), "Continue a test").await?;
    let outcome = t.send(MARKER, MARKER).await;
    t.check("incremental_push", &[C::Push], outcome).await;

    let outcome = match t.push(|r| r.refspecs = vec![MARKER.into()]).await {
        Ok(o) if o.up_to_date && o.operation.is_none() => Ok("gm sent nothing".into()),
        Ok(_) => Err(broken("gm pushed although nothing had changed")),
        Err(e) => Err(e),
    };
    t.check("push_without_changes", &[C::Push], outcome).await;

    t.repo
        .git
        .ok([
            "tag",
            "--force",
            "--no-sign",
            "-a",
            "-m",
            "A test tag",
            "gmulti-verify-tag",
        ])
        .await?;
    // A tag that an interrupted run left behind would need a confirmation.
    let leftover = t.refs().await.is_ok_and(|r| r.contains_key(TAG));
    if leftover {
        t.skip("tag", &[], "an earlier run left its tag");
    } else {
        let outcome = t.send(TAG, TAG).await;
        t.check("tag", &[C::Tags], outcome).await;
    }

    let outcome = t.clone("clone").await.map(|c| format!("{} refs", c.refs.len()));
    t.check("clone", &[C::Clone, C::Restore], outcome).await;

    if !can(C::Lfs) {
        t.skip("lfs", &[], "the provider cannot store such files");
    } else if crate::exec::which("git-lfs").is_none() {
        t.skip("lfs", &[], "git-lfs is not installed");
    } else {
        let outcome = t.lfs().await;
        if !t.check("lfs", &[C::Lfs], outcome).await {
            // The next steps must not fail because of this file.
            t.repo.git.ok(["reset", "--quiet", "--hard", "HEAD~1"]).await?;
        }
    }

    let outcome = t.restore_branch().await;
    t.check("fetch_and_restore_branch", &[C::Fetch, C::Restore], outcome)
        .await;

    force_and_delete(t).await?;

    let outcome = t.sync_again().await;
    t.check("failed_sync_is_retried", &[C::Push], outcome).await;
    let outcome = t.rebuild_primary().await;
    t.check("primary_is_rebuilt", &[C::Restore], outcome).await;
    t.outside().await;
    if can(C::BranchDelete) {
        let outcome = t.cleanup().await;
        t.check("cleanup", &[C::BranchDelete], outcome).await;
    } else {
        t.skip(
            "cleanup",
            &[],
            "the provider cannot delete refs, so the test branches stay",
        );
    }
    Ok(())
}

async fn force_and_delete(t: &mut Run<'_>) -> Result<()> {
    use Capability as C;
    let names = [
        "force_push_is_refused",
        "force_push_saves_old_commits",
        "branch_deletion_is_protected",
    ];
    let git = t.repo.git.clone();
    git.ok(["checkout", "--quiet", "-b", "gmulti-verify-extra"]).await?;
    commit(&t.repo, "extra.txt", "one\n", "Add a commit that a force push replaces").await?;
    // An interrupted run may have left this branch.
    let extra = format!("+{EXTRA}");
    let prepared = match t.refs().await?.contains_key(EXTRA) {
        true => Err(broken("an earlier run left its branch")),
        false => t.send(EXTRA, EXTRA).await,
    };
    if let Err(e) = prepared {
        for name in names {
            t.skip(name, &[], &e.message);
        }
    } else {
        git.ok(["reset", "--quiet", "--hard", "HEAD~1"]).await?;
        commit(&t.repo, "extra.txt", "two\n", "Replace a commit").await?;
        let replace = |r: &mut PushRequest| r.refspecs = vec![extra.clone()];
        let outcome = t.refused(replace).await.map(|_| "nothing changed".into());
        t.check(names[0], &[C::ForcePush], outcome).await;
        let outcome = t.confirmed(replace).await;
        t.check(names[1], &[C::ForcePush], outcome).await;
        if !supported(t.provider.as_ref(), C::BranchDelete) {
            t.skip(names[2], &[], "the provider cannot delete refs");
            git.ok(["checkout", "--quiet", "gmulti-verify"]).await?;
            return Ok(());
        }
        let delete = |r: &mut PushRequest| {
            r.delete = true;
            r.refspecs = vec![EXTRA.into()];
        };
        let outcome = match t.confirmed(delete).await {
            Ok(text) => t.expect(EXTRA, None).await.map(|_| text),
            Err(e) => Err(e),
        };
        t.check(names[2], &[C::BranchDelete], outcome).await;
    }
    git.ok(["checkout", "--quiet", "gmulti-verify"]).await?;
    Ok(())
}
