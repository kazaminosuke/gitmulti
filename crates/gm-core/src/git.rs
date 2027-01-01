//! A thin layer over the system's Git.

use crate::ctx::Ctx;
use crate::error::{ErrorCode, GmError, Result};
use crate::exec::{Cmd, Output, require};
use crate::paths::{Paths, RepoId};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub type Refs = BTreeMap<String, String>;

pub const MIN_VERSION: (u32, u32) = (2, 36);

/// Git ignores a graft file that does not exist without a message.
const NO_FILE: &str = "/dev/null/none";

#[derive(Debug, Clone)]
pub struct Git {
    program: PathBuf,
    cwd: PathBuf,
    env: Vec<(String, String)>,
    network_timeout: Duration,
}

#[derive(Debug, Clone)]
pub struct Repo {
    pub git: Git,
    pub common_dir: PathBuf,
    pub id: RepoId,
}

impl Git {
    pub fn new(ctx: &Ctx, cwd: impl Into<PathBuf>) -> Result<Self> {
        let program = require("git", "pacman -S git (or your system's package manager)")?;
        Ok(Self {
            program,
            cwd: cwd.into(),
            env: base_env(ctx),
            network_timeout: ctx.timeout(),
        })
    }

    /// An empty repository for questions to a remote from outside of one. Git itself does not
    /// need it, but some remote helpers stop without `GIT_DIR`.
    pub async fn scratch(ctx: &Ctx) -> Result<(crate::fsutil::WorkDir, Self)> {
        let work = crate::fsutil::WorkDir::new(&ctx.paths.cache)?;
        let git = Self::new(ctx, work.path())?.with_env("GIT_DIR", &work.path().to_string_lossy());
        git.ok(["init", "--quiet", "--bare", "--template="]).await?;
        Ok((work, git))
    }

    pub fn cwd(&self) -> &Path {
        &self.cwd
    }

    pub fn with_env(mut self, k: &str, v: &str) -> Self {
        self.env.push((k.into(), v.into()));
        self
    }

    /// Adds a setting for this and every Git process that it starts.
    pub fn with_config(mut self, key: &str, value: &str) -> Self {
        let count = "GIT_CONFIG_COUNT";
        let n: usize = self
            .env
            .iter()
            .find(|(k, _)| k == count)
            .and_then(|(_, v)| v.parse().ok())
            .unwrap_or(0);
        self.env.retain(|(k, _)| k != count);
        self.env.push((count.into(), (n + 1).to_string()));
        self.env.push((format!("GIT_CONFIG_KEY_{n}"), key.into()));
        self.env.push((format!("GIT_CONFIG_VALUE_{n}"), value.into()));
        self
    }

    /// A command with GM's environment but untouched locale, for delegation.
    pub fn delegate(&self, args: &[String]) -> Cmd {
        let mut c = Cmd::new(&self.program)
            .args(args)
            .cwd(&self.cwd)
            .timeout(self.network_timeout);
        for (k, v) in &self.env {
            c = c.env(k, v);
        }
        c
    }

    pub fn cmd<I: IntoIterator<Item = S>, S: AsRef<str>>(&self, args: I) -> Cmd {
        let args: Vec<String> = args.into_iter().map(|a| a.as_ref().to_owned()).collect();
        // Messages are parsed, so they must not be translated.
        self.delegate(&args)
            .env("LC_ALL", "C")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_OPTIONAL_LOCKS", "0")
            // A push sends the real objects. Replacement objects and grafts would show gm other
            // contents and another history than the ones that leave this machine.
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            .env("GIT_GRAFT_FILE", NO_FILE)
            .max_output(i32::MAX as usize)
    }

    /// The start of every push. User settings must not add refs or submodules to the plan.
    pub fn push(&self) -> Cmd {
        self.cmd(["push", "--porcelain", "--no-follow-tags", "--recurse-submodules=no"])
    }

    pub async fn output<I: IntoIterator<Item = S>, S: AsRef<str>>(&self, args: I) -> Result<Output> {
        self.cmd(args).output().await
    }

    /// Runs Git and returns trimmed standard output. Any failure becomes an error.
    pub async fn ok<I: IntoIterator<Item = S>, S: AsRef<str>>(&self, args: I) -> Result<String> {
        let c = self.cmd(args);
        let what = c.display();
        let out = c.output().await?;
        if out.ok() {
            Ok(out.text().trim_end().to_owned())
        } else {
            Err(git_error(&what, &out.stderr))
        }
    }

    pub async fn version(&self) -> Result<(u32, u32, String)> {
        let text = self.ok(["version"]).await?;
        let version = text.trim_start_matches("git version ").to_owned();
        let mut parts = version.split('.').map(|p| p.parse().unwrap_or(0));
        Ok((parts.next().unwrap_or(0), parts.next().unwrap_or(0), version.clone()))
    }

    pub async fn config_get(&self, key: &str) -> Result<Option<String>> {
        let out = self.output(["config", "--get", key]).await?;
        Ok(out.ok().then(|| out.text().trim_end().to_owned()))
    }

    pub async fn rev_parse(&self, rev: &str) -> Result<Option<String>> {
        let out = self
            .output(["rev-parse", "--verify", "--quiet", "--end-of-options", rev])
            .await?;
        Ok(out.ok().then(|| out.text().trim().to_owned()))
    }

    pub async fn has_object(&self, oid: &str) -> Result<bool> {
        Ok(is_oid(oid) && self.output(["cat-file", "-e", oid]).await?.ok())
    }

    /// Whether `old` is an ancestor of `new`. `None` when an object is missing.
    pub async fn is_ancestor(&self, old: &str, new: &str) -> Result<Option<bool>> {
        let out = self.output(["merge-base", "--is-ancestor", old, new]).await?;
        Ok(match out.code {
            Some(0) => Some(true),
            Some(1) => Some(false),
            _ => None,
        })
    }

    pub async fn local_refs(&self, prefix: &str) -> Result<Refs> {
        let text = self
            .ok(["for-each-ref", "--format=%(objectname) %(refname)", prefix])
            .await?;
        Ok(parse_refs(&text))
    }

    /// Heads and tags of a remote.
    pub async fn ls_remote(&self, url: &str) -> Result<Refs> {
        heads_and_tags(&self.ls_remote_all(url).await?)
    }

    /// Every ref that a remote shows, such as notes and pull requests. Peeled tag entries are
    /// left out. Names are not checked, because services use this space for their own refs.
    pub async fn ls_remote_all(&self, url: &str) -> Result<Refs> {
        let text = self.ok(["ls-remote", "--quiet", "--", url]).await?;
        let mut refs = parse_refs(&text);
        refs.retain(|r, _| r.starts_with("refs/") && !r.ends_with("^{}"));
        Ok(refs)
    }

    /// Fetches the named refs of a remote and nothing else.
    pub async fn fetch(&self, options: &[&str], url: &str, specs: &[&str]) -> Result<String> {
        // Git calls a remote without a name by its URL. The helper of Keybase puts that name into
        // a refspec of its own, where the colon of the URL is an error. A name helps.
        let (git, from) = if url.starts_with("keybase:") {
            let named = self.clone().with_config("remote.gm-source.url", url);
            (named, "gm-source")
        } else {
            (self.clone(), url)
        };
        let mut args = vec!["fetch", "--quiet", "--no-tags", "--no-write-fetch-head"];
        args.extend(options);
        args.extend(["--", from]);
        args.extend(specs);
        git.ok(args).await
    }

    /// History ends at a shallow boundary, so a copy of this repository would be incomplete.
    pub async fn is_shallow(&self) -> Result<bool> {
        Ok(self.ok(["rev-parse", "--is-shallow-repository"]).await? == "true")
    }

    /// The URL that a push to `raw` really uses. Git's `url.*.insteadOf` and `pushInsteadOf`
    /// may point reads and writes at different places, so gm resolves them once and uses the
    /// result for both.
    pub async fn resolve_url(&self, raw: &str) -> Result<String> {
        let rules = self.url_rules().await?;
        let url = rules.push(raw);
        self.check_stable(&rules, raw, &url)?;
        Ok(url)
    }

    fn check_stable(&self, rules: &UrlRules, raw: &str, url: &str) -> Result<()> {
        if rules.push(url) == url && rules.fetch(url) == url {
            return Ok(());
        }
        Err(GmError::new(
            ErrorCode::Unsupported,
            "Git's url.*.insteadOf settings rewrite this URL more than once",
        )
        .target(raw)
        .cause("reads and pushes would use different repositories, so gm could not protect the destination")
        .hint("change the insteadOf or pushInsteadOf rule so that its result does not match another rule"))
    }

    async fn url_rules(&self) -> Result<UrlRules> {
        let out = self
            .output([
                "config",
                "--null",
                "--get-regexp",
                r"^url\..*\.(insteadof|pushinsteadof)$",
            ])
            .await?;
        let mut rules = UrlRules::default();
        for (key, prefix) in out.text().split('\0').filter_map(|e| e.split_once('\n')) {
            let Some(rest) = key.strip_prefix("url.") else { continue };
            if let Some(base) = rest.strip_suffix(".pushinsteadof") {
                rules.push.push((prefix.into(), base.into()));
            } else if let Some(base) = rest.strip_suffix(".insteadof") {
                rules.fetch.push((prefix.into(), base.into()));
            }
        }
        Ok(rules)
    }

    pub async fn update_ref(&self, name: &str, oid: &str) -> Result<()> {
        self.ok(["update-ref", "--no-deref", name, oid]).await.map(drop)
    }
    pub async fn delete_ref(&self, name: &str) -> Result<()> {
        self.ok(["update-ref", "--no-deref", "-d", name]).await.map(drop)
    }

    /// Objects reachable from `include` but not from `exclude`, as `(oid, path)`.
    pub async fn new_objects(&self, include: &[String], exclude: &[String]) -> Result<Vec<(String, String)>> {
        let out = self
            .cmd(["rev-list", "--objects", "--stdin"])
            .stdin(rev_input(include, exclude))
            .output()
            .await?;
        if !out.ok() {
            return Err(git_error("git rev-list", &out.stderr));
        }
        Ok(out
            .text()
            .lines()
            .map(|l| match l.split_once(' ') {
                Some((oid, path)) => (oid.to_owned(), path.to_owned()),
                None => (l.to_owned(), String::new()),
            })
            .collect())
    }

    pub async fn commits(&self, include: &[String], exclude: &[String]) -> Result<Vec<String>> {
        let out = self
            .cmd(["rev-list", "--stdin"])
            .stdin(rev_input(include, exclude))
            .output()
            .await?;
        if !out.ok() {
            return Err(git_error("git rev-list", &out.stderr));
        }
        Ok(out.text().lines().map(str::to_owned).collect())
    }

    /// `(oid, type, size)` for each object.
    pub async fn object_info(&self, oids: &[String]) -> Result<Vec<(String, String, u64)>> {
        let out = self
            .cmd(["cat-file", "--batch-check"])
            .stdin(oids.join("\n") + "\n")
            .output()
            .await?;
        if !out.ok() {
            return Err(git_error("git cat-file", &out.stderr));
        }
        out.text()
            .lines()
            .map(|l| {
                let mut p = l.split(' ');
                match (p.next(), p.next(), p.next().and_then(|s| s.parse().ok())) {
                    (Some(o), Some(t), Some(s)) => Ok((o.to_owned(), t.to_owned(), s)),
                    _ => Err(
                        GmError::new(ErrorCode::GitFailed, "an object is missing from the local repository").cause(l),
                    ),
                }
            })
            .collect()
    }

    /// Only objects the local repository has, so they can be used after `--not`.
    pub async fn existing(&self, oids: impl IntoIterator<Item = &String>) -> Result<Vec<String>> {
        let list: Vec<&str> = oids.into_iter().filter(|o| is_oid(o)).map(String::as_str).collect();
        if list.is_empty() {
            return Ok(vec![]);
        }
        let out = self
            .cmd(["cat-file", "--batch-check"])
            .stdin(list.join("\n") + "\n")
            .output()
            .await?;
        Ok(out
            .text()
            .lines()
            .filter(|l| !l.ends_with(" missing"))
            .filter_map(|l| l.split(' ').next().map(str::to_owned))
            .collect())
    }
}

#[derive(Default)]
struct UrlRules {
    /// `(prefix, replacement)`
    fetch: Vec<(String, String)>,
    push: Vec<(String, String)>,
}

impl UrlRules {
    fn apply(rules: &[(String, String)], url: &str) -> Option<String> {
        rules
            .iter()
            .filter(|(prefix, _)| url.starts_with(prefix.as_str()))
            .max_by_key(|(prefix, _)| prefix.len())
            .map(|(prefix, base)| format!("{base}{}", &url[prefix.len()..]))
    }
    fn fetch(&self, url: &str) -> String {
        Self::apply(&self.fetch, url).unwrap_or_else(|| url.into())
    }
    fn push(&self, url: &str) -> String {
        Self::apply(&self.push, url).unwrap_or_else(|| self.fetch(url))
    }
}

/// The refs that make up a backup.
pub fn heads_and_tags(all: &Refs) -> Result<Refs> {
    let refs: Refs = all
        .iter()
        .filter(|(r, _)| r.starts_with("refs/heads/") || r.starts_with("refs/tags/"))
        .map(|(r, o)| (r.clone(), o.clone()))
        .collect();
    for name in refs.keys() {
        check_ref_name(name)?;
    }
    Ok(refs)
}

fn rev_input(include: &[String], exclude: &[String]) -> String {
    let mut s = String::new();
    for i in include {
        s.push_str(i);
        s.push('\n');
    }
    for e in exclude {
        s.push('^');
        s.push_str(e);
        s.push('\n');
    }
    s
}

pub(crate) fn parse_refs(text: &str) -> Refs {
    text.lines()
        .filter_map(|l| l.split_once(['\t', ' ']))
        .filter(|(o, _)| is_oid(o))
        .map(|(o, r)| (r.to_owned(), o.to_owned()))
        .collect()
}

pub fn is_oid(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}
pub fn is_zero(s: &str) -> bool {
    s.bytes().all(|b| b == b'0')
}

/// Ref names come from remotes, so they are checked before they become arguments.
pub fn check_ref_name(name: &str) -> Result<()> {
    let bad = !name.starts_with("refs/")
        || name.contains("..")
        || name.contains("//")
        || name.contains("@{")
        || name.ends_with('/')
        || name.ends_with(".lock")
        || name.ends_with('.')
        || name.split('/').any(|p| p.starts_with('.'))
        || name.chars().any(|c| c.is_control() || " ~^:?*[\\\u{7f}".contains(c));
    if name.contains(char::REPLACEMENT_CHARACTER) {
        return Err(
            GmError::new(ErrorCode::Unsupported, "gm supports only ref names in UTF-8")
                .cause(name.escape_debug().to_string())
                .hint("rename the branch or tag with Git"),
        );
    }
    if bad {
        Err(
            GmError::new(ErrorCode::Rejected, "the remote has a ref with an invalid name")
                .cause(name.escape_debug().to_string()),
        )
    } else {
        Ok(())
    }
}

impl Repo {
    pub async fn discover(ctx: &Ctx, cwd: impl Into<PathBuf>) -> Result<Self> {
        let git = Git::new(ctx, cwd)?;
        let out = git
            .output(["rev-parse", "--path-format=absolute", "--git-common-dir"])
            .await?;
        if !out.ok() {
            let mut e = GmError::new(ErrorCode::NotARepository, "this directory is not in a Git repository")
                .cause(&out.stderr)
                .hint("change to a repository, or run `gm init` or `gm clone`");
            if out.stderr.contains("dubious ownership") {
                e = e.hint(
                    "Git refuses this repository because another user owns it; see `git help config`, safe.directory",
                );
            }
            return Err(e);
        }
        let common_dir = PathBuf::from(out.text().trim_end());
        // A link could make gm write its files somewhere else.
        if common_dir
            .join("gm")
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_symlink())
        {
            return Err(GmError::new(
                ErrorCode::InvalidConfig,
                "the directory `gm` inside the Git directory is a symbolic link",
            )
            .target(common_dir.join("gm").display().to_string())
            .hint("replace the link with a real directory"));
        }
        // A new ID is stored only when gm changes something; see `lock`.
        let id = match Self::stored_id(&git).await? {
            Some(id) => id,
            None => RepoId::generate()?,
        };
        Ok(Self { git, common_dir, id })
    }

    async fn stored_id(git: &Git) -> Result<Option<RepoId>> {
        Ok(git
            .config_get("gm.repositoryid")
            .await?
            .as_deref()
            .and_then(RepoId::parse))
    }

    pub fn config_path(&self) -> PathBuf {
        self.common_dir.join("gm").join("config.toml")
    }
    pub fn config(&self) -> Result<crate::config::RepoConfig> {
        crate::config::load(&self.config_path())
    }
    pub fn state_dir(&self, paths: &Paths) -> PathBuf {
        paths.repo_state(&self.id)
    }
    /// Every change happens under this lock. It also gives the repository its permanent ID.
    pub async fn lock(&self, paths: &Paths) -> Result<crate::fsutil::Lock> {
        if Self::stored_id(&self.git).await?.is_none() {
            let _naming = crate::fsutil::Lock::wait(&self.common_dir.join("gm").join("id.lock"), "this repository")?;
            if Self::stored_id(&self.git).await?.is_none() {
                self.git
                    .ok(["config", "--local", "gm.repositoryid", self.id.as_str()])
                    .await?;
            }
        }
        if Self::stored_id(&self.git).await?.as_ref() != Some(&self.id) {
            return Err(GmError::new(
                ErrorCode::Locked,
                "another gm process has just registered this repository",
            )
            .hint("run the command again"));
        }
        let lock = crate::fsutil::Lock::acquire(&self.state_dir(paths).join("repo.lock"), "this repository")?;
        // The list only saves a person some clicks, so it stops nothing.
        if let Err(error) = crate::known::note(paths, self).await {
            tracing::warn!(%error, "the repository was not added to the list");
        }
        Ok(lock)
    }

    /// The single push URL of a configured remote, with Git's rewriting rules applied.
    pub async fn remote_url(&self, name: &str) -> Result<String> {
        crate::paths::validate_name("remote", name)?;
        let out = self
            .git
            .output(["remote", "get-url", "--push", "--all", "--", name])
            .await?;
        if !out.ok() {
            return Err(GmError::new(ErrorCode::NotFound, format!("no such remote: {name}"))
                .hint("`gm remote -v` lists the remotes; `gm remote add <name> <url>` adds one"));
        }
        let text = out.text();
        let urls: Vec<&str> = text.lines().collect();
        match urls.as_slice() {
            [one] => {
                self.git.check_stable(&self.git.url_rules().await?, one, one)?;
                Ok((*one).to_owned())
            }
            _ => Err(GmError::new(
                ErrorCode::Unsupported,
                format!("remote {name} has {} push URLs", urls.len()),
            )
            .hint("gm protects one destination at a time; keep one push URL and add the others with `gm backup add`")),
        }
    }
}

fn base_env(ctx: &Ctx) -> Vec<(String, String)> {
    let mut entries = vec![("protocol.ext.allow".to_owned(), "never".to_owned())];
    if let Some(exe) = &ctx.helper_exe {
        let exe = exe.to_string_lossy().replace('\'', r"'\''");
        for (host, provider) in &ctx.token_hosts {
            let key = format!("credential.https://{host}.helper");
            // The empty value clears helpers that would answer first.
            entries.push((key.clone(), String::new()));
            entries.push((key, format!("!'{exe}' git-credential {provider}")));
        }
    }
    entries.extend(ctx.git_config.iter().cloned());
    let start: usize = std::env::var("GIT_CONFIG_COUNT")
        .ok()
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    let mut env = vec![("GIT_CONFIG_COUNT".to_owned(), (start + entries.len()).to_string())];
    for (i, (k, v)) in entries.into_iter().enumerate() {
        env.push((format!("GIT_CONFIG_KEY_{}", start + i), k));
        env.push((format!("GIT_CONFIG_VALUE_{}", start + i), v));
    }
    env.extend(ctx.tool_env.iter().cloned());
    if let Some(relay) = &ctx.token_relay {
        env.push((crate::relay::ENV.to_owned(), relay.address()));
    }
    if ctx.non_interactive {
        env.push(("GIT_TERMINAL_PROMPT".into(), "0".into()));
        env.push(("GCM_INTERACTIVE".into(), "never".into()));
        env.push(("SSH_ASKPASS_REQUIRE".into(), "never".into()));
    }
    env
}

pub const KEY_LOCKED: &str = "a passphrase protects the key, and no SSH agent has it unlocked: unlock it once (for Radicle with `gm auth login radicle`). It then stays unlocked for the command and the window until this computer restarts";

/// Whether a tool failed because it cannot use its own key. Radicle says so in three ways, one of
/// which looks like a failed connection.
pub fn key_is_locked(message: &str) -> bool {
    let s = message.to_ascii_lowercase();
    s.contains("a passphrase is required to read")
        || s.contains("error connecting to ssh-agent")
        || (s.contains("error: identity ") && s.contains(" not found in agent"))
}

/// Maps Git's English messages to a stable code.
pub fn classify(stderr: &str) -> (ErrorCode, Option<&'static str>) {
    let s = stderr.to_ascii_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|n| s.contains(n));
    // Git advises a `git push` here, which nobody would scan.
    if has(&["has no upstream branch"]) {
        (
            ErrorCode::GitFailed,
            Some("name the destination once: `gm push -u <remote> <branch>`; a plain `git push` would skip the scan"),
        )
    } else if has(&[
        "does not match\nthe name of your current branch",
        "you are not currently on a branch",
    ]) {
        (
            ErrorCode::GitFailed,
            Some(
                "name both sides: `gm push <remote> HEAD:<branch on the remote>`; a plain `git push` would skip the scan",
            ),
        )
    } else if has(&["src refspec"]) {
        (
            ErrorCode::GitFailed,
            Some("there is no local branch, tag or commit with this name; see `gm branch --all` and `gm tag`"),
        )
    } else if key_is_locked(stderr) {
        (ErrorCode::AuthRequired, Some(KEY_LOCKED))
    } else if crate::http::out_of_reach(stderr) {
        (ErrorCode::Network, Some(crate::http::OUT_OF_REACH))
    } else if has(&[
        "ssl certificate problem",
        "certificate verify failed",
        "certificate verification failed",
    ]) {
        (
            ErrorCode::Network,
            Some(
                "somebody else may answer in place of the server, such as the login page of this network; nothing was sent. Do not switch the check off",
            ),
        )
    } else if has(&["error: 429", "http 429", "rate limit", "too many requests"]) {
        (ErrorCode::RateLimited, Some("wait for the limit to reset, then retry"))
    } else if has(&[
        "error: 413",
        "http 413",
        "exceeds github's file size limit",
        "exceeds maximum allowed size",
        "push request limit",
    ]) {
        (
            ErrorCode::LimitExceeded,
            Some("the service refuses pushes of this size; see `gm provider info`"),
        )
    } else if has(&[
        "authentication failed",
        "could not read username",
        "could not read password",
        "terminal prompts disabled",
        "permission denied (publickey",
        "error: 401",
        "error: 403",
        "invalid username or",
        "access denied",
        "permission denied to",
    ]) {
        (
            ErrorCode::AuthFailed,
            Some(
                "check `gm auth status`; the account may lack access to this repository. A 403 can also come from a protection in front of the server",
            ),
        )
    } else if has(&["host key verification failed"]) {
        (
            ErrorCode::AuthFailed,
            Some("verify the server's SSH host key and add it to known_hosts yourself"),
        )
    } else if has(&["unable to find remote helper", "'remote-"]) {
        (
            ErrorCode::DependencyMissing,
            Some("the remote helper for this URL is not installed; see `gm doctor`"),
        )
    } else if has(&[
        "stale info",
        "fetch first",
        "non-fast-forward",
        "cannot lock ref",
        "remote ref updated since checkout",
    ]) {
        (
            ErrorCode::RemoteChanged,
            Some("the remote changed; fetch, review and retry"),
        )
    } else if has(&["[remote rejected]", "pre-receive hook declined", "protected branch"]) {
        (
            ErrorCode::Rejected,
            Some("the service refused the update; check its branch rules"),
        )
    } else if has(&[
        "repository not found",
        "error: 404",
        "does not appear to be a git repository",
        "does not exist",
        "not found",
    ]) {
        (
            ErrorCode::NotFound,
            Some("check the URL and your access; private repositories look missing without permission"),
        )
    } else if has(&[
        "connection reset",
        "early eof",
        "hung up unexpectedly",
        "operation timed out",
    ]) {
        (
            ErrorCode::Network,
            Some("check the connection; the operation is safe to retry"),
        )
    } else {
        (ErrorCode::GitFailed, None)
    }
}

pub fn git_error(what: &str, stderr: &str) -> GmError {
    let (code, hint) = classify(stderr);
    let mut e = GmError::new(code, format!("`{what}` failed")).cause(stderr);
    if let Some(h) = hint {
        e = e.hint(h);
    }
    e
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_real_messages() {
        for (text, code) in [
            (
                "fatal: unable to access 'https://x/': Could not resolve host: x",
                ErrorCode::Network,
            ),
            ("fatal: Authentication failed for 'https://x/'", ErrorCode::AuthFailed),
            (
                "git@github.com: Permission denied (publickey).\nfatal: Could not read from remote repository.",
                ErrorCode::AuthFailed,
            ),
            // Both printed by git-remote-rad 1.12.0.
            (
                "error: error connecting to ssh-agent: Unable to read environment variable 'SSH_AUTH_SOCK': environment variable not found\nerror: failed to push some refs to 'rad://z1/z6Mk'",
                ErrorCode::AuthRequired,
            ),
            (
                "error: Identity z6Mk not found in agent.\nerror: failed to push some refs to 'rad://z1/z6Mk'",
                ErrorCode::AuthRequired,
            ),
            (" ! [rejected] main -> main (stale info)", ErrorCode::RemoteChanged),
            (
                " ! [remote rejected] main -> main (protected branch: force-push not allowed)",
                ErrorCode::Rejected,
            ),
            (
                "error: RPC failed; HTTP 413 curl 22 The requested URL returned error: 413",
                ErrorCode::LimitExceeded,
            ),
            (
                "fatal: unable to access 'x': The requested URL returned error: 429",
                ErrorCode::RateLimited,
            ),
            (
                "fatal: unable to find remote helper for 'htree'",
                ErrorCode::DependencyMissing,
            ),
            (
                "git: 'remote-nostr' is not a git command. See 'git --help'.",
                ErrorCode::DependencyMissing,
            ),
            ("remote: Repository not found.", ErrorCode::NotFound),
            ("something else", ErrorCode::GitFailed),
        ] {
            assert_eq!(classify(text).0, code, "{text}");
        }
    }

    #[test]
    fn hostile_ref_names_are_refused() {
        for bad in [
            "main",
            "refs/heads/a..b",
            "refs/heads/a b",
            "refs/heads/a:b",
            "refs/heads/.x",
            "refs/heads/x\n",
            "refs/heads/a.lock",
        ] {
            assert!(check_ref_name(bad).is_err(), "{bad:?}");
        }
        check_ref_name("refs/heads/feature/x-1").unwrap();
    }
}
