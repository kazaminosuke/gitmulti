use crate::*;
use async_trait::async_trait;

pub struct Radicle;

const PRIVATE: &str = "Radicle's developers advise against private repositories until a vulnerability in the network protocol is fixed; no fixed release exists yet";

static D: Descriptor = Descriptor {
    id: "radicle",
    name: "Radicle",
    kind: Kind::Decentralized,
    maturity: Maturity::Experimental,
    evidence: Evidence::LocalRoundTrip,
    default_enabled: false,
    public_only: false,
    permanent: false,
    evicts: false,
    hosts: &[],
    schemes: &["rad"],
    homepage: "https://radicle.dev",
    tools: &[
        Tool::new(
            "rad",
            "pacman -S radicle, or the official programs from https://radicle.dev/download",
        )
        .version(&["--version"], "1.1.0", "1.12.0"),
        Tool::new("git-remote-rad", "installed together with rad").version(&["--version"], "1.1.0", "1.12.0"),
    ],
    token: None,
    limits: limits("depends on the nodes that seed the repository"),
    features: |c| match c {
        Capability::AuthStatus
        | Capability::Identities
        | Capability::IdentityCreate
        | Capability::IdentityExport
        | Capability::IdentityImport
        | Capability::RepoCreate
        | Capability::RepoList
        | Capability::RepoInfo
        | Capability::Visibility
        | Capability::Push
        | Capability::ForcePush
        | Capability::BranchCreate
        | Capability::BranchDelete
        | Capability::Tags => Feature::TOOL,
        Capability::Clone | Capability::Fetch | Capability::Restore => {
            Feature::TOOL.note("a repository that is not on this computer yet needs a running node (`rad node start`)")
        }
        Capability::Login => {
            Feature::MOCK.note("starts `rad auth`, which unlocks the key or creates the first identity")
        }
        Capability::Logout => KEY_IS_ACCOUNT,
        Capability::PrivateRepos => Feature::impossible(PRIVATE),
        Capability::Lfs => NO_LFS,
    },
    notes: &[
        "Tested with rad 1.12.0 and two nodes on one computer, without the public network.",
        "A push URL needs your node ID: rad://<repository>/<node>. `gm repo create` prints it.",
        "Private repositories are refused: an attacker can pose as an allowed node and fetch them. See https://radicle.dev/2026/09/23/disclosure-of-vulnerability-in-network-protocol",
        "A push alone stays on this computer. gm then seeds the repository, announces it and counts the other nodes that report the present state.",
    ],
};

async fn home_dir(ctx: &Ctx) -> Result<PathBuf> {
    let out = done(&D, "find its directory", tool_cmd(ctx, &D)?.arg("path")).await?;
    Ok(PathBuf::from(out.text().trim()))
}

/// The repository ID in any form of the address. It is case-sensitive.
fn rid(name: &str) -> Result<String> {
    let id = name
        .trim_start_matches("rad:")
        .trim_start_matches('/')
        .split('/')
        .next()
        .unwrap_or("");
    if !id.starts_with('z') || !id.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(GmError::new(ErrorCode::Usage, "expected a Radicle repository ID (rad:z...)").target(name));
    }
    Ok(id.into())
}

async fn inspect(ctx: &Ctx, id: &str) -> Result<RepoInfo> {
    let full = format!("rad:{id}");
    let read = async |what: &str| -> Result<Output> {
        done(
            &D,
            "read the repository",
            tool_cmd(ctx, &D)?.args(["inspect", &full, what]),
        )
        .await
    };
    let mut info = repo(
        &full,
        Some(format!("rad://{id}")),
        match read("--visibility").await?.text().split_whitespace().next() {
            Some("public") => Visibility::Public,
            Some("private") => Visibility::Private,
            _ => Visibility::Unknown,
        },
    );
    // Other kinds of repositories have no project in their payload.
    if let Ok(payload) = read("--payload").await.and_then(|o| tool_json(&D, &o)) {
        info.default_branch = payload["xyz.radicle.project"]["defaultBranch"].as_str().map(Into::into);
    }
    Ok(info)
}

/// Whether a passphrase protects a private key. The file says so before the protected part.
fn needs_phrase(key: &str) -> Option<bool> {
    use base64::Engine as _;
    let body: String = key.lines().filter(|l| !l.starts_with("-----")).map(str::trim).collect();
    let start = base64::engine::general_purpose::STANDARD.decode(body.get(..64)?).ok()?;
    let rest = start.strip_prefix(b"openssh-key-v1\0")?;
    let (len, rest) = rest.split_first_chunk::<4>()?;
    Some(rest.get(..u32::from_be_bytes(*len) as usize)? != b"none")
}

/// Whether the SSH agent has the key, and why not.
async fn in_agent(ctx: &Ctx) -> Result<std::result::Result<(), &'static str>> {
    let Some(add) = gm_core::exec::which("ssh-add") else {
        return Ok(Err("`ssh-add` is not installed, so gm cannot ask the SSH agent"));
    };
    let list = Cmd::new(add).arg("-l").timeout(ctx.timeout()).output().await?;
    if list.code == Some(2) {
        return Ok(Err("no SSH agent runs for this program"));
    }
    let own = tool_cmd(ctx, &D)?.args(["self", "--ssh-fingerprint"]);
    let own = done(&D, "read the fingerprint of its key", own).await?.text();
    let held = list
        .text()
        .lines()
        .any(|l| l.split_whitespace().nth(1) == Some(own.trim()));
    Ok(if held {
        Ok(())
    } else {
        Err("the SSH agent does not have it")
    })
}

/// The state of the private key. `None`: there is none yet.
async fn key_step(ctx: &Ctx) -> Result<Option<Step>> {
    let Ok(key) = std::fs::read_to_string(home_dir(ctx).await?.join("keys").join("radicle")) else {
        return Ok(None);
    };
    let locked = needs_phrase(&key);
    if locked == Some(false) {
        return Ok(Some(Step::ok("key", "no passphrase protects it")));
    }
    if std::env::var_os("RAD_PASSPHRASE").is_some() {
        return Ok(Some(Step::ok("key", "RAD_PASSPHRASE holds a passphrase for it")));
    }
    Ok(Some(match (in_agent(ctx).await?, locked) {
        (Ok(()), _) => Step::ok("key", "unlocked in the SSH agent"),
        (Err(why), Some(true)) => Step::todo(
            "key",
            format!("a passphrase protects it, and {why}, so nothing can be pushed or signed"),
            "run `gm auth login radicle` in a terminal where `ssh-agent` runs, or add --passphrase-stdin",
        ),
        (Err(why), _) => Step::note(
            "key",
            format!("gm cannot tell whether it is locked: {why}"),
            "run `rad auth`",
        ),
    }))
}

async fn node_runs(ctx: &Ctx) -> Result<bool> {
    let out = tool(ctx, &D, &["node", "status"]).await?;
    Ok(out.ok() && !out.text().contains("Node is stopped"))
}

/// Another node that has the repository, as `rad sync status` lists it.
#[derive(Debug, PartialEq)]
struct Other {
    /// The first and the last characters of the node ID.
    nid: String,
    current: bool,
}

impl Other {
    fn is(&self, nid: &str) -> bool {
        match self.nid.split_once('…') {
            Some((start, end)) => !start.is_empty() && nid.starts_with(start) && nid.ends_with(end),
            None => self.nid == nid,
        }
    }
}

/// The cells of a table that `rad` drew.
fn rows(text: &str) -> impl Iterator<Item = Vec<&str>> {
    text.lines()
        .filter_map(|l| l.trim().strip_prefix('│')?.strip_suffix('│'))
        .map(|l| l.split_whitespace().collect())
}

async fn others(ctx: &Ctx, full: &str) -> Result<Vec<Other>> {
    let out = done(&D, "ask who has it", tool_cmd(ctx, &D)?.args(["sync", "status", full])).await?;
    Ok(parse_others(&out.text()))
}

fn parse_others(text: &str) -> Vec<Other> {
    let mark = |w: &&str| matches!(*w, "✓" | "✗" | "!" | "•");
    rows(text)
        .filter(|r| r.first().is_some_and(|n| n.starts_with('z')))
        .filter_map(|r| {
            // A node without a name has no second cell. The name itself may look like a mark.
            let state = r.get(2).filter(|w| mark(w)).or(r.get(1).filter(|w| mark(w)))?;
            Some(Other {
                nid: r[0].into(),
                current: *state == "✓",
            })
        })
        .collect()
}

/// The ID and the address of each node that is connected.
fn connections(text: &str) -> Vec<(String, String)> {
    rows(text)
        .filter(|r| r.len() > 2 && r[0].starts_with('z') && r[2] == "✓" && !r[1].starts_with('-'))
        .map(|r| (r[0].to_owned(), r[1].to_owned()))
        .collect()
}

async fn fetch_elsewhere(
    ctx: &Ctx,
    full: &str,
    owner: &str,
    peers: &[(String, String)],
    work: &Path,
) -> Result<gm_core::git::Refs> {
    let home = work.join("rad");
    let rad = |args: &[&str]| -> Result<Cmd> {
        Ok(tool_cmd(ctx, &D)?
            .args(args)
            .env("RAD_HOME", &home)
            .env("RAD_PASSPHRASE", "")
            // The key of this node must not enter the user's agent.
            .env_remove("SSH_AUTH_SOCK")
            .cwd(work))
    };
    let key = rad(&["auth", "--alias", "gmulti-check", "--stdin"])?.stdin("\n");
    done(&D, "prepare a second node", key).await?;
    // It talks only to the nodes below, and nobody can reach it.
    let file = home.join("config.json");
    let mut config: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&file)?).map_err(|_| unknown_format(&D))?;
    config["preferredSeeds"] = serde_json::json!([]);
    config["node"]["listen"] = serde_json::json!([]);
    config["node"]["connect"] = serde_json::json!([]);
    config["node"]["peers"] = serde_json::json!({ "type": "static" });
    std::fs::write(&file, config.to_string())?;

    let node = Cmd::new(require("radicle-node", D.tools[0].install)?)
        .env("RAD_HOME", &home)
        .env("RAD_PASSPHRASE", "")
        .env_remove("SSH_AUTH_SOCK")
        .cwd(work)
        .timeout(std::time::Duration::from_secs(300));
    let get = async {
        let mut problem = None;
        for _ in 0..50 {
            if rad(&["node", "status", "--only", "nid"])?.output().await?.ok() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        for (nid, address) in peers.iter().take(3) {
            let at = format!("{nid}@{address}");
            let connect = rad(&["node", "connect", &at, "--timeout", "15s"])?;
            let clone = rad(&[
                "clone",
                full,
                "--seed",
                nid,
                "--scope",
                "all",
                "--bare",
                "--timeout",
                "60s",
            ])?
            .timeout(std::time::Duration::from_secs(90));
            let result = async {
                done(&D, "connect to another node", connect).await?;
                done(&D, "get the repository from another node", clone).await
            };
            match result.await {
                Ok(_) => return Ok(()),
                Err(e) => problem = Some(e.target(at)),
            }
        }
        Err(problem.unwrap_or_else(|| GmError::new(ErrorCode::Network, "no other node answered")))
    };
    // The node ends when this future is dropped, whatever happened.
    tokio::select! {
        ended = node.output() => {
            let out = ended?;
            return Err(tool_error(&D, "run a second node", &out));
        }
        got = get => got?,
    }
    let store = home.join("storage").join(full.trim_start_matches("rad:"));
    let git = gm_core::git::Git::new(ctx, &store)?;
    let space = format!("refs/namespaces/{owner}/");
    let mut refs = gm_core::git::Refs::new();
    for kind in ["refs/heads/", "refs/tags/"] {
        for (name, oid) in git.local_refs(&format!("{space}{kind}")).await? {
            // Reads the commit and everything below it.
            git.ok(["rev-list", "--objects", "--quiet", &oid, "--"]).await?;
            refs.insert(name[space.len()..].to_owned(), oid);
        }
    }
    Ok(refs)
}

/// The tool keeps the public key next to the private one.
fn public_part(key: &Path) -> PathBuf {
    let mut name = key.as_os_str().to_owned();
    name.push(".pub");
    name.into()
}

#[async_trait]
impl Provider for Radicle {
    fn descriptor(&self) -> &'static Descriptor {
        &D
    }

    async fn auth_status(&self, ctx: &Ctx) -> Result<AuthStatus> {
        Ok(key_status(&D, &self.identities(ctx).await?))
    }

    async fn login(&self, ctx: &Ctx, token: Option<Secret>) -> Result<LoginOutcome> {
        refuse_token(&D, token.as_ref())?;
        Ok(LoginOutcome::RunInteractive(tool_cmd(ctx, &D)?.arg("auth")))
    }

    fn unlocks(&self) -> bool {
        true
    }

    /// `rad` gives the open key to the SSH agent, and gm keeps nothing.
    async fn unlock(&self, ctx: &Ctx, phrase: &Secret) -> Result<AuthStatus> {
        // Without a key `rad auth` would create a new identity.
        if self.identities(ctx).await?.is_empty() {
            return Err(
                GmError::new(ErrorCode::AuthRequired, "there is no Radicle identity to unlock")
                    .hint("run `gm account create radicle --name <public name>`"),
            );
        }
        let cmd = tool_cmd(ctx, &D)?
            .args(["auth", "--stdin"])
            .stdin(format!("{}\n", phrase.expose()));
        done(&D, "unlock the key", cmd).await?;
        if let Err(why) = in_agent(ctx).await? {
            return Err(
                GmError::new(ErrorCode::AuthRequired, format!("the key is still locked: {why}"))
                    .target(D.id)
                    .hint("start `ssh-agent`, and run gm where its variable SSH_AUTH_SOCK is set"),
            );
        }
        self.auth_status(ctx).await
    }

    async fn identities(&self, ctx: &Ctx) -> Result<Vec<Identity>> {
        if !home_dir(ctx).await?.join("keys").join("radicle.pub").exists() {
            return Ok(vec![]);
        }
        let out = done(&D, "read the identity", tool_cmd(ctx, &D)?.args(["self", "--did"])).await?;
        Ok(vec![identity(out.text().trim(), None, true)])
    }

    fn account_help(&self) -> Option<&'static str> {
        Some(
            "run `gm account create radicle --name <public name>`, or for an existing key `gm account import radicle --from <key file> --name <public name>`. The file `<key file>.pub` must stand next to it",
        )
    }

    async fn check_identity(&self, ctx: &Ctx, new: &NewIdentity, from: Option<&Path>) -> Result<()> {
        refuse_second(&D, &self.identities(ctx).await?)?;
        if let Some(from) = from {
            key_file(from, "a private SSH key as Radicle keeps it", |c| {
                c.starts_with(b"-----BEGIN OPENSSH PRIVATE KEY-----")
            })?;
            key_file(&public_part(from), "the public part of an Ed25519 key", |c| {
                c.starts_with(b"ssh-ed25519 ")
            })?;
            // The name stands in the settings of the node, not in the key.
            if home_dir(ctx).await?.join("config.json").exists() {
                return Ok(());
            }
        }
        let name = need_name(new)?;
        // The rules of Radicle for an alias.
        if name.len() > 32 || name.contains(char::is_whitespace) {
            return Err(
                GmError::new(ErrorCode::Usage, "a Radicle name has at most 32 bytes and no spaces").target(name),
            );
        }
        Ok(())
    }

    async fn create_identity(&self, ctx: &Ctx, new: &NewIdentity) -> Result<LoginOutcome> {
        self.check_identity(ctx, new, None).await?;
        let phrase = new.passphrase.as_ref().map_or("", Secret::expose);
        let cmd = tool_cmd(ctx, &D)?
            .args(["auth", "--alias", need_name(new)?, "--stdin"])
            .stdin(format!("{phrase}\n"));
        done(&D, "create the identity", cmd).await?;
        Ok(LoginOutcome::Done(self.auth_status(ctx).await?))
    }

    async fn import_identity(&self, ctx: &Ctx, from: &Path, new: &NewIdentity) -> Result<LoginOutcome> {
        self.check_identity(ctx, new, Some(from)).await?;
        let (key, public) = (std::fs::read(from)?, std::fs::read(public_part(from))?);
        let home = home_dir(ctx).await?;
        let dir = home.join("keys");
        std::fs::create_dir_all(&dir)?;
        let files = [dir.join("radicle"), dir.join("radicle.pub")];
        write_secret(&files[0], &key)?;
        write_secret(&files[1], &public)?;
        let finish = async || -> Result<AuthStatus> {
            if !home.join("config.json").exists() {
                let cmd = tool_cmd(ctx, &D)?.args(["config", "init", "--alias", need_name(new)?]);
                done(&D, "write its settings", cmd).await?;
            }
            self.auth_status(ctx).await
        };
        match finish().await {
            Ok(s) => Ok(LoginOutcome::Done(s)),
            Err(e) => {
                // Both files are the ones from above.
                for f in files {
                    std::fs::remove_file(f)?;
                }
                Err(e)
            }
        }
    }

    async fn export_identity(&self, ctx: &Ctx, to: &Path, _phrase: Option<&Secret>) -> Result<()> {
        let dir = home_dir(ctx).await?.join("keys");
        let read = |f: &str| {
            std::fs::read(dir.join(f))
                .map_err(|e| GmError::new(ErrorCode::AuthRequired, "no Radicle identity was found").cause(e))
        };
        write_secret(to, &read("radicle")?)?;
        write_secret(&public_part(to), &read("radicle.pub")?)
    }

    fn check_create(&self, r: &CreateRepo) -> Result<()> {
        check_repo_name(&r.name)?;
        if r.visibility != Visibility::Public {
            return Err(GmError::new(
                ErrorCode::VisibilityPolicy,
                "gm does not create private Radicle repositories",
            )
            .cause(PRIVATE)
            .hint("pass --public if everything in the repository may be published permanently"));
        }
        need_dir(&D, r).map(drop)
    }

    async fn create_repo(&self, ctx: &Ctx, r: &CreateRepo) -> Result<RepoInfo> {
        self.check_create(r)?;
        let (_, name) = check_repo_name(&r.name)?;
        let dir = need_dir(&D, r)?;
        let git = gm_core::git::Git::new(ctx, &dir)?;
        let branch = git.ok(["symbolic-ref", "--short", "HEAD"]).await?;
        let description = r.description.as_deref().unwrap_or("");
        // `rad init` copies this branch into the storage from which other nodes read.
        let local = gm_core::git::Repo::discover(ctx, &dir).await?;
        gm_core::scan::before_publication(ctx, &local, &format!("refs/heads/{branch}")).await?;
        let cmd = tool_cmd(ctx, &D)?
            .args(["init", "--name", name, "--description", description])
            .args(["--default-branch", &branch, "--public", "--no-confirm", "--no-seed"])
            .cwd(&dir);
        done(&D, "create the repository", cmd).await?;
        let mut info = repo(&r.name, git.config_get("remote.rad.pushurl").await?, r.visibility);
        info.default_branch = Some(branch);
        Ok(info)
    }

    async fn list_repos(&self, ctx: &Ctx, limit: usize) -> Result<Vec<RepoInfo>> {
        // Each repository is a directory with its ID as the name.
        let dir = match std::fs::read_dir(home_dir(ctx).await?.join("storage")) {
            Ok(d) => d,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
            Err(e) => return Err(e.into()),
        };
        let mut ids: Vec<String> = dir
            .filter_map(|e| rid(&e.ok()?.file_name().to_string_lossy()).ok())
            .collect();
        ids.sort();
        let mut out = vec![];
        for id in ids.iter().take(limit) {
            out.push(inspect(ctx, id).await?);
        }
        Ok(out)
    }

    async fn repo_info(&self, ctx: &Ctx, name: &str) -> Result<RepoInfo> {
        inspect(ctx, &rid(name)?).await
    }

    fn repo_name(&self, url: &RemoteUrl) -> String {
        url.as_str().to_owned()
    }

    /// The Git helper reads only the local storage. `rad` fills it from the network.
    async fn before_read(&self, ctx: &Ctx, url: &RemoteUrl) -> Result<()> {
        let id = rid(url.as_str())?;
        if home_dir(ctx).await?.join("storage").join(&id).exists() {
            return Ok(());
        }
        let full = format!("rad:{id}");
        let seed = tool_cmd(ctx, &D)?.args(["seed", &full, "--no-fetch"]);
        done(&D, "follow the repository", seed).await?;
        let sync = tool_cmd(ctx, &D)?.args(["sync", "--fetch", &full]);
        done(&D, "get the repository from the network", sync).await?;
        Ok(())
    }

    /// `git push` only fills the storage on this computer. The node offers it to others, but only
    /// repositories that it seeds, and `gm repo create` leaves that out until something was scanned.
    async fn replication(&self, ctx: &Ctx, url: &RemoteUrl, announce: bool) -> Result<Replication> {
        let id = rid(url.as_str())?;
        let full = format!("rad:{id}");
        if !node_runs(ctx).await? {
            return Ok(Replication::new(
                CopyState::LocalOnly,
                "the Radicle node is stopped; `rad node start` lets others fetch the commits",
            )
            .copies(0));
        }
        let policy = tool_cmd(ctx, &D)?.args(["inspect", &full, "--policy"]);
        let policy = done(&D, "read whether the node offers the repository", policy).await?;
        // Otherwise it says "is not being seeded".
        let mut offered = policy.text().contains(" is being seeded");
        let mut others = others(ctx, &full).await?;
        if announce && !others.iter().any(|n| n.current) {
            let first = !offered;
            if first {
                let seed = tool_cmd(ctx, &D)?.args(["seed", &full, "--no-fetch"]);
                done(&D, "offer the repository to other nodes", seed).await?;
                offered = true;
            }
            // It ends without an error when nobody took the commits, so only the list counts.
            let sync = tool_cmd(ctx, &D)?.args(["sync", "--announce", &full]);
            done(&D, "announce the commits", sync).await?;
            others = self::others(ctx, &full).await?;
            // The tool waits for nodes that have the repository. The first time there is none, and
            // a node that wants it needs a moment.
            for _ in 0..5 {
                if !first || others.iter().any(|n| n.current) {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                others = self::others(ctx, &full).await?;
            }
        }
        let current = others.iter().filter(|n| n.current).count();
        Ok(if current > 0 {
            let detail = format!("{current} of {} other node(s) report the present state", others.len());
            Replication::new(CopyState::Sent, detail)
        } else if !offered {
            Replication::new(
                CopyState::LocalOnly,
                "the node does not offer this repository to others; `gm sync` starts that",
            )
        } else if others.is_empty() {
            Replication::new(
                CopyState::Waiting,
                "announced, but no other node has the repository yet. Each node decides itself what it keeps",
            )
        } else {
            let detail = format!(
                "announced, but {} other node(s) still have an older state",
                others.len()
            );
            Replication::new(CopyState::Waiting, detail)
        }
        .copies(current))
    }

    /// A second node with its own directory and key gets the repository from one of the others.
    async fn read_back(&self, ctx: &Ctx, url: &RemoteUrl, work: &Path) -> Result<ReadBack> {
        let id = rid(url.as_str())?;
        let full = format!("rad:{id}");
        if !node_runs(ctx).await? {
            return Ok(ReadBack::Impossible("the Radicle node is stopped".into()));
        }
        let have: Vec<Other> = others(ctx, &full).await?.into_iter().filter(|n| n.current).collect();
        if have.is_empty() {
            return Ok(ReadBack::Impossible("no other node reports the present state".into()));
        }
        let status = done(&D, "list its connections", tool_cmd(ctx, &D)?.args(["node", "status"])).await?;
        let peers: Vec<(String, String)> = connections(&status.text())
            .into_iter()
            .filter(|(nid, _)| have.iter().any(|o| o.is(nid)))
            .collect();
        if peers.is_empty() {
            return Ok(ReadBack::Impossible(
                "none of the nodes that have it is connected at the moment".into(),
            ));
        }
        let me = self
            .identities(ctx)
            .await?
            .first()
            .and_then(|i| i.id.strip_prefix("did:key:"))
            .unwrap_or_default()
            .to_owned();
        let owner = url
            .path
            .split('/')
            .nth(1)
            .filter(|n| !n.is_empty())
            .unwrap_or(&me)
            .to_owned();
        fetch_elsewhere(ctx, &full, &owner, &peers, work)
            .await
            .map(ReadBack::Done)
    }

    async fn diagnose(&self, ctx: &Ctx, _online: bool) -> Result<Vec<Step>> {
        let node = if node_runs(ctx).await? {
            Step::ok("node", "running")
        } else {
            Step::note(
                "node",
                "stopped, so changes stay on this computer",
                "run `rad node start`",
            )
        };
        Ok(key_step(ctx).await?.into_iter().chain([node]).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Printed by rad 1.12.0 with two nodes on one computer.
    const SYNC: &str = "╭──╮
│ Node ID           Alias   ?   SigRefs   Timestamp      │
├──┤
│ (you)             alice   ✓   b2e9cad   11 seconds ago │
│ z6Mkgo4…zPdJgsn   bob     ✗   f86666b   12 seconds ago │
│ z6MkaaA…zzzzzzz   ✗       ✓   b2e9cad   now            │
│ z6MkbbB…yyyyyyy           ✓   b2e9cad   now            │
╰──╯
✗ Hint:
   ? … Status:
       ✓ … in sync          ✗ … out of sync";

    #[test]
    fn only_other_nodes_with_the_present_state_count() {
        let all = parse_others(SYNC);
        let state: Vec<_> = all.iter().map(|o| (o.nid.as_str(), o.current)).collect();
        assert_eq!(
            state,
            [
                ("z6Mkgo4…zPdJgsn", false),
                ("z6MkaaA…zzzzzzz", true),
                ("z6MkbbB…yyyyyyy", true)
            ]
        );
        assert!(all[0].is("z6Mkgo4Fbf2pBq7iGRGdgBUsFzMzodgJLQs2sd6sxzPdJgsn"));
        assert!(!all[1].is("z6Mkgo4Fbf2pBq7iGRGdgBUsFzMzodgJLQs2sd6sxzPdJgsn"));
    }

    /// The starts of two keys of `rad`, which hold no secret part.
    #[test]
    fn a_key_says_whether_it_needs_a_passphrase() {
        use base64::Engine as _;
        let key = |cipher: &str| {
            let mut b = b"openssh-key-v1\0".to_vec();
            b.extend(u32::try_from(cipher.len()).unwrap().to_be_bytes());
            b.extend(cipher.as_bytes());
            b.resize(60, 0);
            let text = base64::engine::general_purpose::STANDARD.encode(b);
            format!("-----BEGIN X-----\n{}\n{}\n-----END X-----\n", &text[..40], &text[40..])
        };
        assert_eq!(needs_phrase(&key("aes256-ctr")), Some(true));
        assert_eq!(needs_phrase(&key("none")), Some(false));
        for bad in ["", "-----BEGIN X-----\nAAAA\n", &"é".repeat(80), &"A".repeat(80)] {
            assert_eq!(needs_phrase(bad), None);
        }
    }

    #[test]
    fn only_open_connections_can_be_asked() {
        let text = "✓ Node is running with Node ID z6MkMe.
│ Node ID   Address                  ?   ⤭   Since           │
│ z6MkA     seed.example.org:8776    ✓   ↗   27.83 minute(s) │
│ z6MkB     other.example.org:8776   ✗   ↗   1 minute(s)     │";
        assert_eq!(connections(text), [("z6MkA".into(), "seed.example.org:8776".into())]);
    }
}
