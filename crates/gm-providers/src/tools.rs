//! Networks that are used through their official command-line tools and Git remote helpers.

use crate::{check_repo_name, tool, tool_cmd, tool_error, tool_json};
use async_trait::async_trait;
use gm_core::config::Visibility;
use gm_core::exec::Output;
use gm_core::provider::*;
use gm_core::secretstore::Secret;
use gm_core::{Ctx, ErrorCode, GmError, Result};
use std::path::Path;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq)]
enum Which {
    Tangled,
    Nostr,
    Radicle,
    Twigpine,
    Iris,
    Freenet,
    Keybase,
}

struct Tooled {
    d: &'static Descriptor,
    which: Which,
}

pub fn all() -> Vec<Arc<dyn Provider>> {
    [
        (&TANGLED, Which::Tangled),
        (&NOSTR, Which::Nostr),
        (&RADICLE, Which::Radicle),
        (&TWIGPINE, Which::Twigpine),
        (&IRIS, Which::Iris),
        (&FREENET, Which::Freenet),
        (&KEYBASE, Which::Keybase),
    ]
    .into_iter()
    .map(|(d, which)| Arc::new(Tooled { d, which }) as Arc<dyn Provider>)
    .collect()
}

const NONE: Limits = Limits {
    max_push_bytes: None,
    max_object_bytes: None,
    max_repo_bytes: None,
    note: "no fixed limit is documented",
};
const SOURCE: Support = Support::Partial("written from the tool's source code and not run against the network");
const HELPER: Support = Support::Partial("done by the official Git remote helper; not run against the network");
const OWN_LOGOUT: Support = Support::No("the official tool owns the identity; gm never removes it");

const TANGLED_READ: Support = Support::Partial("checked with a public repository; private ones were not tested");

static TANGLED: Descriptor = Descriptor {
    id: "tangled",
    name: "Tangled",
    kind: Kind::Decentralized,
    maturity: Maturity::Experimental,
    evidence: Evidence::ToolRun,
    default_enabled: false,
    public_only: false,
    hosts: &["tangled.org", "tangled.sh"],
    schemes: &[],
    homepage: "https://tangled.org",
    tools: &[Tool {
        name: "tangled",
        install: "https://cli.tangled.org/install",
    }],
    token: None,
    limits: Limits {
        note: "depends on the knot that hosts the repository",
        ..NONE
    },
    capabilities: &[
        (
            Capability::AuthStatus,
            Support::Partial("only the answer without a login was seen"),
        ),
        (
            Capability::Login,
            Support::Partial("starts `tangled auth login`; the login itself was not tested"),
        ),
        (
            Capability::Logout,
            Support::Partial("run `tangled auth logout`; gm does not remove credentials of other tools"),
        ),
        (
            Capability::Identities,
            Support::No("the CLI has no machine-readable account list"),
        ),
        (
            Capability::IdentityExport,
            Support::No("the identity is an AT Protocol account; back up its recovery key with your PDS"),
        ),
        (Capability::RepoCreate, crate::UNTESTED),
        (
            Capability::RepoList,
            Support::No("the CLI has no command that lists repositories"),
        ),
        (
            Capability::RepoInfo,
            Support::Partial("tangled 0.1.0 does not print the visibility of a repository; declare it yourself"),
        ),
        (Capability::Clone, TANGLED_READ),
        (Capability::Fetch, TANGLED_READ),
        (Capability::Push, crate::UNTESTED),
        (Capability::ForcePush, crate::UNTESTED),
        (Capability::BranchCreate, crate::UNTESTED),
        (Capability::BranchDelete, crate::UNTESTED),
        (Capability::Tags, crate::UNTESTED),
        (
            Capability::PrivateRepos,
            Support::Partial("the CLI documents a private option; the guarantee depends on the knot"),
        ),
        (Capability::Lfs, Support::No("not documented")),
    ],
    notes: &[
        "Tested with tangled 0.1.0 without an account: only public data was read.",
        "Repository metadata is published on the AT Protocol network.",
        "Run `tangled auth setup-git` in each checkout to push over HTTPS.",
    ],
};

static NOSTR: Descriptor = Descriptor {
    id: "nostr",
    name: "ngit / Nostr / GRASP",
    kind: Kind::Decentralized,
    maturity: Maturity::Experimental,
    evidence: Evidence::ToolRun,
    default_enabled: false,
    public_only: true,
    hosts: &[],
    schemes: &["nostr", "grasp"],
    homepage: "https://ngit.dev",
    tools: &[
        Tool {
            name: "ngit",
            install: "cargo install ngit, or https://ngit.dev/install",
        },
        Tool {
            name: "git-remote-nostr",
            install: "installed together with ngit",
        },
    ],
    token: None,
    limits: Limits {
        note: "depends on the GRASP servers that store the repository",
        ..NONE
    },
    capabilities: &[
        (Capability::AuthStatus, Support::Yes),
        (
            Capability::Login,
            Support::Partial("starts `ngit account login -i`; the interactive part was not tested"),
        ),
        (
            Capability::Logout,
            Support::Partial("run `ngit account logout --keep-credentials`; gm does not remove keys of other tools"),
        ),
        (Capability::Identities, Support::Yes),
        (
            Capability::IdentityExport,
            Support::Partial("run `ngit account export-keys` yourself; gm does not read the nsec"),
        ),
        (
            Capability::RepoCreate,
            Support::Partial("uses `ngit init`, which publishes events; tested with a substitute ngit only"),
        ),
        (
            Capability::RepoList,
            Support::No("ngit has no command that lists your repositories"),
        ),
        (
            Capability::RepoInfo,
            Support::No("ngit only describes the repository in the current directory; run `ngit repo --json`"),
        ),
        (Capability::Clone, HELPER),
        (Capability::Fetch, HELPER),
        (Capability::Push, HELPER),
        (Capability::ForcePush, HELPER),
        (Capability::BranchCreate, HELPER),
        (Capability::BranchDelete, HELPER),
        (Capability::Tags, HELPER),
        (
            Capability::PrivateRepos,
            Support::No("ngit offers a private option, but gm treats every relay and GRASP server as public"),
        ),
        (Capability::Lfs, Support::No("not supported by git-remote-nostr")),
    ],
    notes: &[
        "Events cannot be withdrawn: relays may keep and forward them.",
        "Your npub is public. The nsec is the identity itself; whoever has it is you, and nobody can reset it.",
        "gittr and other NIP-34 clients use the same repositories.",
    ],
};

const RADICLE_PRIVATE: &str = "Radicle's developers advise against private repositories until a vulnerability in the network protocol is fixed; no fixed release exists yet";

static RADICLE: Descriptor = Descriptor {
    id: "radicle",
    name: "Radicle",
    kind: Kind::Decentralized,
    maturity: Maturity::Experimental,
    evidence: Evidence::LocalRoundTrip,
    default_enabled: false,
    public_only: false,
    hosts: &[],
    schemes: &["rad"],
    homepage: "https://radicle.dev",
    tools: &[
        Tool {
            name: "rad",
            install: "https://radicle.dev/download",
        },
        Tool {
            name: "git-remote-rad",
            install: "installed together with rad",
        },
    ],
    token: None,
    limits: Limits {
        note: "depends on the nodes that seed the repository",
        ..NONE
    },
    capabilities: &[
        (Capability::AuthStatus, Support::Yes),
        (
            Capability::Login,
            Support::Partial("starts `rad auth`; the interactive part was not tested"),
        ),
        (Capability::Logout, OWN_LOGOUT),
        (Capability::Identities, Support::Yes),
        (
            Capability::IdentityExport,
            Support::No(
                "copy the `keys` directory shown by `rad self --home` yourself; the key is protected by your passphrase",
            ),
        ),
        (Capability::RepoCreate, Support::Yes),
        (
            Capability::RepoList,
            Support::No("`rad ls` has no machine-readable output"),
        ),
        (Capability::RepoInfo, Support::Partial("reports visibility only")),
        (Capability::Clone, Support::Partial("needs a running node")),
        (Capability::Fetch, Support::Yes),
        (Capability::Push, Support::Yes),
        (Capability::ForcePush, Support::Yes),
        (Capability::BranchCreate, Support::Yes),
        (Capability::BranchDelete, Support::Yes),
        (Capability::Tags, Support::Yes),
        (Capability::PrivateRepos, Support::No(RADICLE_PRIVATE)),
        (Capability::Lfs, Support::No("not supported by git-remote-rad")),
    ],
    notes: &[
        "Tested with rad 1.11.0 on local storage, without contacting other nodes.",
        "A push URL needs your node ID: rad://<repository>/<node>. `gm repo create` prints it.",
        "Private repositories are refused: every release up to 1.11.0 lets an attacker pose as an allowed node and fetch them. See https://radicle.dev/2026/09/23/disclosure-of-vulnerability-in-network-protocol",
        "Data reaches other computers only while a node runs and the repository is seeded.",
    ],
};

static TWIGPINE: Descriptor = Descriptor {
    id: "twigpine",
    name: "Twigpine (formerly Gitlawb)",
    kind: Kind::Decentralized,
    maturity: Maturity::Experimental,
    evidence: Evidence::ToolRun,
    default_enabled: false,
    public_only: false,
    hosts: &[],
    schemes: &["twigpine", "gitlawb"],
    homepage: "https://twigpine.com",
    tools: &[
        Tool {
            name: "twigpine",
            install: "npm install -g @twigpine/cli",
        },
        Tool {
            name: "git-remote-gitlawb",
            install: "installed together with twigpine",
        },
    ],
    token: None,
    limits: Limits {
        note: "depends on the node",
        ..NONE
    },
    capabilities: &[
        (Capability::AuthStatus, Support::Yes),
        (
            Capability::Login,
            Support::No("run `twigpine identity new` yourself; it creates the key that is your identity"),
        ),
        (Capability::Logout, OWN_LOGOUT),
        (Capability::Identities, Support::Yes),
        (Capability::IdentityExport, Support::Yes),
        (
            Capability::RepoCreate,
            Support::Partial("the command and its options exist in 0.10.1; it was not run against a node"),
        ),
        (
            Capability::RepoList,
            Support::No("`twigpine repo list` has no machine-readable output"),
        ),
        (
            Capability::RepoInfo,
            Support::No("`twigpine repo info` has no machine-readable output"),
        ),
        (Capability::Clone, HELPER),
        (Capability::Fetch, HELPER),
        (Capability::Push, HELPER),
        (Capability::ForcePush, HELPER),
        (Capability::BranchCreate, HELPER),
        (Capability::BranchDelete, HELPER),
        (Capability::Tags, HELPER),
        (
            Capability::PrivateRepos,
            Support::Partial("the CLI has a private option; the node operator can read the data"),
        ),
        (Capability::Lfs, Support::No("not supported by the remote helper")),
    ],
    notes: &[
        "Tested with twigpine 0.10.1 without contacting a node.",
        "TWIGPINE_NODE selects the node. Run `twigpine register` before the first repository.",
        "The identity is one unencrypted key file (~/.twigpine/identity.pem). Back it up; it cannot be recovered.",
    ],
};

static IRIS: Descriptor = Descriptor {
    id: "iris",
    name: "Iris Git / Hashtree",
    kind: Kind::Decentralized,
    maturity: Maturity::Experimental,
    evidence: Evidence::SourceRead,
    default_enabled: false,
    public_only: true,
    hosts: &[],
    schemes: &["htree"],
    homepage: "https://git.iris.to",
    tools: &[
        Tool {
            name: "htree",
            install: "cargo install hashtree-cli",
        },
        Tool {
            name: "git-remote-htree",
            install: "cargo install git-remote-htree",
        },
    ],
    token: None,
    limits: Limits {
        note: "depends on the Blossom servers that store the data",
        ..NONE
    },
    capabilities: &[
        (Capability::AuthStatus, SOURCE),
        (
            Capability::Login,
            Support::No("run `htree user <nsec|npub>` yourself; gm does not handle the key"),
        ),
        (Capability::Logout, OWN_LOGOUT),
        (Capability::Identities, SOURCE),
        (
            Capability::IdentityExport,
            Support::No("copy ~/.hashtree/keys yourself; it holds the nsec in plain text"),
        ),
        (
            Capability::RepoCreate,
            Support::No("the first push to htree://self/<name> creates the repository"),
        ),
        (
            Capability::RepoList,
            Support::No("no machine-readable list of repositories"),
        ),
        (
            Capability::RepoInfo,
            Support::No("no machine-readable repository information"),
        ),
        (Capability::Clone, HELPER),
        (Capability::Fetch, HELPER),
        (Capability::Push, HELPER),
        (Capability::ForcePush, HELPER),
        (Capability::BranchCreate, HELPER),
        (Capability::BranchDelete, HELPER),
        (Capability::Tags, HELPER),
        (
            Capability::PrivateRepos,
            Support::No(
                "the #private option encrypts data on public servers; gm treats it as public because the ciphertext cannot be withdrawn",
            ),
        ),
        (Capability::Lfs, Support::No("not supported by the remote helper")),
    ],
    notes: &["Identities are Nostr keys: the npub is public, the nsec is secret."],
};

static FREENET: Descriptor = Descriptor {
    id: "freenet",
    name: "Freenet Git",
    kind: Kind::Decentralized,
    maturity: Maturity::Experimental,
    evidence: Evidence::SourceRead,
    default_enabled: false,
    public_only: true,
    hosts: &[],
    schemes: &["freenet"],
    homepage: "https://freenet.org",
    tools: &[
        Tool {
            name: "freenet-git",
            install: "cargo install freenet-git",
        },
        Tool {
            name: "git-remote-freenet",
            install: "installed together with freenet-git",
        },
    ],
    token: None,
    limits: Limits {
        note: "nodes drop data that nobody requests, so a repository can disappear",
        ..NONE
    },
    capabilities: &[
        (Capability::AuthStatus, SOURCE),
        (
            Capability::Login,
            Support::No("run `freenet-git init-identity` yourself; it creates the key that is your identity"),
        ),
        (Capability::Logout, OWN_LOGOUT),
        (Capability::Identities, SOURCE),
        (Capability::IdentityExport, SOURCE),
        (
            Capability::RepoCreate,
            Support::No("run `freenet-git create`; its output has no stable format that gm could read"),
        ),
        (
            Capability::RepoList,
            Support::No("no machine-readable list of repositories"),
        ),
        (
            Capability::RepoInfo,
            Support::No("no machine-readable repository information"),
        ),
        (Capability::Clone, HELPER),
        (Capability::Fetch, HELPER),
        (Capability::Push, HELPER),
        (Capability::ForcePush, HELPER),
        (Capability::BranchCreate, HELPER),
        (Capability::BranchDelete, HELPER),
        (Capability::Tags, HELPER),
        (Capability::PrivateRepos, Support::No("everything on Freenet is public")),
        (Capability::Lfs, Support::No("not supported by the remote helper")),
    ],
    notes: &[
        "Needs a local Freenet node.",
        "Not a safe only backup: unused data is evicted from the network.",
    ],
};

static KEYBASE: Descriptor = Descriptor {
    id: "keybase",
    name: "Keybase Git",
    kind: Kind::Hosted,
    maturity: Maturity::Experimental,
    evidence: Evidence::SourceRead,
    default_enabled: false,
    public_only: false,
    hosts: &[],
    schemes: &["keybase"],
    homepage: "https://keybase.io",
    tools: &[
        Tool {
            name: "keybase",
            install: "https://keybase.io/download",
        },
        Tool {
            name: "git-remote-keybase",
            install: "installed together with keybase",
        },
    ],
    token: None,
    limits: Limits {
        note: "the announcement from 2017 names 100 GB in total; the current value was not confirmed",
        ..NONE
    },
    capabilities: &[
        (Capability::AuthStatus, crate::UNTESTED),
        (Capability::Login, crate::UNTESTED),
        (Capability::Logout, OWN_LOGOUT),
        (Capability::Identities, crate::UNTESTED),
        (
            Capability::IdentityExport,
            Support::No("keys belong to devices; add a paper key with `keybase paperkey`"),
        ),
        (Capability::RepoCreate, crate::UNTESTED),
        (
            Capability::RepoList,
            Support::No("`keybase git list` has no machine-readable output"),
        ),
        (
            Capability::RepoInfo,
            Support::Partial("derived from the URL: private and team repositories are end-to-end encrypted"),
        ),
        (Capability::Clone, HELPER),
        (Capability::Fetch, HELPER),
        (Capability::Push, HELPER),
        (Capability::ForcePush, HELPER),
        (Capability::BranchCreate, HELPER),
        (Capability::BranchDelete, HELPER),
        (Capability::Tags, HELPER),
        (Capability::PrivateRepos, HELPER),
        (Capability::Lfs, Support::Partial("announced by Keybase; not tested")),
    ],
    notes: &["Losing every device and paper key makes the repositories unreadable."],
};

impl Tooled {
    async fn run(&self, ctx: &Ctx, args: &[&str]) -> Result<Output> {
        tool(ctx, self.d, args).await
    }

    fn signed_out(&self, detail: &str) -> AuthStatus {
        AuthStatus {
            authenticated: false,
            account: None,
            managed_by: self.d.tools[0].name.into(),
            detail: Some(detail.into()),
        }
    }

    async fn ids(&self, ctx: &Ctx) -> Result<Vec<Identity>> {
        let one = |id: String| {
            vec![Identity {
                id,
                label: None,
                active: true,
            }]
        };
        let args: &[&str] = match self.which {
            Which::Tangled => return Err(self.d.unsupported(Capability::Identities)),
            Which::Nostr => &["account", "whoami", "--json", "--offline"],
            Which::Radicle => &["self", "--did"],
            // `whoami` asks the node when TWIGPINE_NODE is set, and fails when it is offline.
            Which::Twigpine => &["identity", "show"],
            Which::Iris => &["user", "list", "--json"],
            Which::Freenet => &["whoami"],
            Which::Keybase => &["whoami"],
        };
        let out = self.run(ctx, args).await?;
        if !out.ok() {
            let e = tool_error(self.d, "read the identity", &out);
            return if matches!(e.code, ErrorCode::AuthRequired | ErrorCode::NotFound) {
                Ok(vec![])
            } else {
                Err(e)
            };
        }
        Ok(match self.which {
            Which::Nostr => tool_json(self.d, &out)?["accounts"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|a| {
                    Some(Identity {
                        id: a["npub"].as_str()?.into(),
                        label: a["name"].as_str().map(Into::into),
                        active: a["active"] == true,
                    })
                })
                .collect(),
            Which::Twigpine => out
                .text()
                .split_whitespace()
                .find(|w| w.starts_with("did:"))
                .map(|d| one(d.into()))
                .unwrap_or_default(),
            Which::Iris => tool_json(self.d, &out)?
                .as_array()
                .into_iter()
                .flatten()
                .filter(|u| u["can_sign"] == true)
                .filter_map(|u| {
                    Some(Identity {
                        id: u["npub"].as_str()?.into(),
                        label: u["alias"].as_str().map(Into::into),
                        active: u["default"] == true,
                    })
                })
                .collect(),
            // The first line is "name <address>", the second the public identifier.
            Which::Freenet => out
                .text()
                .lines()
                .nth(1)
                .map(|l| one(l.trim().into()))
                .unwrap_or_default(),
            _ => out
                .text()
                .lines()
                .next()
                .filter(|l| !l.is_empty())
                .map(|l| one(l.trim().into()))
                .unwrap_or_default(),
        })
    }
}

#[async_trait]
impl Provider for Tooled {
    fn descriptor(&self) -> &'static Descriptor {
        self.d
    }

    async fn auth_status(&self, ctx: &Ctx) -> Result<AuthStatus> {
        if self.which == Which::Tangled {
            let out = self.run(ctx, &["auth", "status"]).await?;
            if !out.ok() {
                let e = tool_error(self.d, "read the login state", &out);
                return if e.code == ErrorCode::AuthRequired {
                    Ok(self.signed_out("run `tangled auth login`"))
                } else {
                    Err(e)
                };
            }
            let detail = out.text().lines().next().unwrap_or("").to_owned();
            return Ok(AuthStatus {
                authenticated: true,
                account: None,
                managed_by: "tangled".into(),
                detail: Some(detail),
            });
        }
        let ids = self.ids(ctx).await?;
        Ok(match ids.iter().find(|i| i.active) {
            Some(i) => AuthStatus {
                authenticated: true,
                account: Some(i.id.clone()),
                managed_by: self.d.tools[0].name.into(),
                detail: i.label.clone(),
            },
            None if ids.is_empty() => self.signed_out("no identity was found"),
            None => self.signed_out("identities exist, but none is active"),
        })
    }

    async fn login(&self, ctx: &Ctx, token: Option<Secret>) -> Result<LoginOutcome> {
        self.d.require(Capability::Login)?;
        if token.is_some() {
            return Err(GmError::new(
                ErrorCode::Usage,
                format!("{} does not use a token through gm", self.d.name),
            ));
        }
        let args: &[&str] = match self.which {
            Which::Tangled => &["auth", "login"],
            Which::Nostr => &["account", "login", "-i"],
            Which::Radicle => &["auth"],
            Which::Keybase => &["login"],
            _ => return Err(self.d.unsupported(Capability::Login)),
        };
        Ok(LoginOutcome::RunInteractive(tool_cmd(ctx, self.d)?.args(args)))
    }

    async fn identities(&self, ctx: &Ctx) -> Result<Vec<Identity>> {
        self.d.require(Capability::Identities)?;
        self.ids(ctx).await
    }

    async fn export_identity(&self, ctx: &Ctx, to: &Path) -> Result<()> {
        let path = to.to_string_lossy();
        let args: Vec<&str> = match self.which {
            Which::Twigpine => vec!["identity", "backup", "--out", &path],
            Which::Freenet => vec!["export-identity", "--", &path],
            _ => return Err(self.d.unsupported(Capability::IdentityExport)),
        };
        let out = self.run(ctx, &args).await?;
        if out.ok() {
            Ok(())
        } else {
            Err(tool_error(self.d, "export the identity", &out))
        }
    }

    async fn create_repo(&self, ctx: &Ctx, r: &CreateRepo) -> Result<RepoInfo> {
        self.d.require(Capability::RepoCreate)?;
        let (_, name) = check_repo_name(&r.name)?;
        let description = r.description.as_deref().unwrap_or("");
        if self.d.public_only && r.visibility != Visibility::Public {
            return Err(GmError::new(
                ErrorCode::VisibilityPolicy,
                format!("{} can only hold public repositories", self.d.name),
            )
            .hint("pass --public if everything in the repository may be published permanently"));
        }
        if self.which == Which::Radicle && r.visibility != Visibility::Public {
            return Err(GmError::new(
                ErrorCode::VisibilityPolicy,
                "gm does not create private Radicle repositories",
            )
            .cause(RADICLE_PRIVATE)
            .hint("pass --public if everything in the repository may be published permanently"));
        }
        let mut info = RepoInfo {
            name: r.name.clone(),
            clone_url: None,
            web_url: None,
            visibility: r.visibility,
            default_branch: None,
            size_bytes: None,
        };
        let vis = match r.visibility {
            Visibility::Public => "public",
            Visibility::Private => "private",
            v => {
                return Err(GmError::new(
                    ErrorCode::Unsupported,
                    format!("{} has no {} repositories", self.d.name, v.as_str()),
                ));
            }
        };
        let need_dir = || {
            r.repo_dir.clone().ok_or_else(|| {
                GmError::new(
                    ErrorCode::NotARepository,
                    format!("{} creates a repository from a local one", self.d.name),
                )
                .hint("run this inside a Git repository that has a commit")
            })
        };
        let fail = |out: &Output| tool_error(self.d, "create the repository", out);
        match self.which {
            Which::Tangled => {
                let mut args = vec!["repo", "create", "--visibility", vis, "--template", "json"];
                if !description.is_empty() {
                    args.extend(["-d", description]);
                }
                args.push(name);
                let out = self.run(ctx, &args).await?;
                if !out.ok() {
                    return Err(fail(&out));
                }
                let v = tool_json(self.d, &out)?;
                info.clone_url = v["url"].as_str().map(Into::into);
                info.default_branch = v["defaultBranch"].as_str().map(Into::into);
            }
            Which::Nostr => {
                let mut args = vec!["init", "--name", name, "--defaults", "--json"];
                if !description.is_empty() {
                    args.extend(["--description", description]);
                }
                let out = tool_cmd(ctx, self.d)?.args(&args).cwd(need_dir()?).output().await?;
                if !out.ok() {
                    return Err(fail(&out));
                }
                // The URL goes to standard output as part of a JSON document; its key was not confirmed.
                info.clone_url = find_url(&tool_json(self.d, &out)?, "nostr://");
            }
            Which::Radicle => {
                let dir = need_dir()?;
                let git = gm_core::git::Git::new(ctx, &dir)?;
                let branch = git.ok(["symbolic-ref", "--short", "HEAD"]).await?;
                let flag = format!("--{vis}");
                let out = tool_cmd(ctx, self.d)?
                    .args([
                        "init",
                        "--name",
                        name,
                        "--description",
                        description,
                        "--default-branch",
                        &branch,
                        &flag,
                        "--no-confirm",
                        "--no-seed",
                    ])
                    .cwd(&dir)
                    .output()
                    .await?;
                if !out.ok() {
                    return Err(fail(&out));
                }
                info.clone_url = git.config_get("remote.rad.pushurl").await?;
                info.default_branch = Some(branch);
            }
            Which::Twigpine => {
                let mut args = vec!["repo", "create", name];
                if !description.is_empty() {
                    args.extend(["--description", description]);
                }
                if r.visibility == Visibility::Private {
                    args.push("--private");
                }
                let out = self.run(ctx, &args).await?;
                if !out.ok() {
                    return Err(fail(&out));
                }
                info.clone_url = out
                    .text()
                    .split_whitespace()
                    .find(|w| w.starts_with("gitlawb://") || w.starts_with("twigpine://"))
                    .map(Into::into);
                if info.clone_url.is_none() {
                    let me = self.ids(ctx).await?;
                    info.clone_url = me.first().map(|i| format!("gitlawb://{}/{name}", i.id));
                }
            }
            Which::Keybase => {
                if r.visibility != Visibility::Private {
                    return Err(GmError::new(
                        ErrorCode::Unsupported,
                        "gm creates only private Keybase repositories",
                    ));
                }
                let out = self.run(ctx, &["git", "create", name]).await?;
                if !out.ok() {
                    return Err(fail(&out));
                }
                let me = self.ids(ctx).await?;
                info.clone_url = me.first().map(|i| format!("keybase://private/{}/{name}", i.id));
            }
            Which::Iris | Which::Freenet => return Err(self.d.unsupported(Capability::RepoCreate)),
        }
        Ok(info)
    }

    async fn repo_info(&self, ctx: &Ctx, name: &str) -> Result<RepoInfo> {
        self.d.require(Capability::RepoInfo)?;
        let mut info = RepoInfo {
            name: name.into(),
            clone_url: None,
            web_url: None,
            visibility: Visibility::Unknown,
            default_branch: None,
            size_bytes: None,
        };
        match self.which {
            Which::Tangled => {
                let (owner, _) = check_repo_name(name)?;
                if owner.is_none() {
                    return Err(GmError::new(ErrorCode::Usage, "use OWNER/NAME").target(name));
                }
                let out = self
                    .run(ctx, &["repo", "view", "--template", "json", "--repo", name])
                    .await?;
                if !out.ok() {
                    return Err(tool_error(self.d, "read the repository", &out));
                }
                let v = tool_json(self.d, &out)?;
                info.clone_url = v["url"].as_str().map(Into::into);
                info.web_url.clone_from(&info.clone_url);
                info.default_branch = v["defaultBranch"].as_str().map(Into::into);
                info.visibility = match v["visibility"].as_str() {
                    Some("public") => Visibility::Public,
                    Some("private") => Visibility::Private,
                    _ => Visibility::Unknown,
                };
            }
            Which::Radicle => {
                let rid = name
                    .trim_start_matches("rad:")
                    .trim_start_matches('/')
                    .split('/')
                    .next()
                    .unwrap_or("");
                if !rid.starts_with('z') || !rid.bytes().all(|b| b.is_ascii_alphanumeric()) {
                    return Err(
                        GmError::new(ErrorCode::Usage, "expected a Radicle repository ID (rad:z...)").target(name),
                    );
                }
                let id = format!("rad:{rid}");
                let out = self.run(ctx, &["inspect", &id, "--visibility"]).await?;
                if !out.ok() {
                    return Err(tool_error(self.d, "read the repository", &out));
                }
                info.visibility = match out.text().split_whitespace().next() {
                    Some("public") => Visibility::Public,
                    Some("private") => Visibility::Private,
                    _ => Visibility::Unknown,
                };
                info.clone_url = Some(format!("rad://{rid}"));
                info.name = id;
            }
            Which::Keybase => {
                let path = name.trim_start_matches("keybase://");
                info.visibility = match path.split('/').next() {
                    Some("private" | "team") => Visibility::Private,
                    Some("public") => Visibility::Public,
                    _ => Visibility::Unknown,
                };
            }
            _ => return Err(self.d.unsupported(Capability::RepoInfo)),
        }
        Ok(info)
    }

    fn repo_name(&self, url: &gm_core::remote_url::RemoteUrl) -> String {
        match self.which {
            // The identifier is case-sensitive and stands where a host name usually is.
            Which::Radicle | Which::Keybase => url.as_str().to_owned(),
            _ => url.slug().to_owned(),
        }
    }

    async fn check(&self, ctx: &Ctx) -> Result<Vec<String>> {
        let mut lines = vec![];
        for t in &self.d.tools[1..] {
            gm_core::exec::require(t.name, t.install)?;
        }
        let s = self.auth_status(ctx).await?;
        lines.push(match s.account {
            Some(a) => format!("identity: {a}"),
            None => s.detail.unwrap_or_else(|| "no identity".into()),
        });
        Ok(lines)
    }
}

fn find_url(v: &serde_json::Value, prefix: &str) -> Option<String> {
    match v {
        serde_json::Value::String(s) if s.starts_with(prefix) => Some(s.clone()),
        serde_json::Value::Array(a) => a.iter().find_map(|x| find_url(x, prefix)),
        serde_json::Value::Object(o) => o.values().find_map(|x| find_url(x, prefix)),
        _ => None,
    }
}
