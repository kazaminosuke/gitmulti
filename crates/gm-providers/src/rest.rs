//! Services with an HTTP API and a token that gm keeps in the system credential store.

use crate::{UNTESTED, check_repo_name};
use async_trait::async_trait;
use gm_core::config::Visibility;
use gm_core::http::{Api, Auth, segment};
use gm_core::provider::*;
use gm_core::remote_url::RemoteUrl;
use gm_core::secretstore::{Secret, token_key};
use gm_core::{Ctx, ErrorCode, GmError, Result};
use serde_json::{Value, json};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq)]
enum Flavor {
    GitLab,
    Rebasely,
    Gitmoap,
    SmolForge,
    Gerrit,
    Gitly,
}

struct Rest {
    d: &'static Descriptor,
    api: &'static str,
    flavor: Flavor,
}

pub fn all() -> Vec<Arc<dyn Provider>> {
    vec![
        Arc::new(Rest {
            d: &GITGUD,
            api: "https://gitgud.io/api/v4",
            flavor: Flavor::GitLab,
        }),
        Arc::new(Rest {
            d: &GITMOAP,
            api: "https://api.gitmoap.com",
            flavor: Flavor::Gitmoap,
        }),
        Arc::new(Rest {
            d: &SMOLFORGE,
            api: "https://forge.smol.ai",
            flavor: Flavor::SmolForge,
        }),
        Arc::new(Rest {
            d: &REBASELY,
            api: "https://rebasely.com/api/v1",
            flavor: Flavor::Rebasely,
        }),
        Arc::new(Rest {
            d: &GERRITHUB,
            api: "https://review.gerrithub.io",
            flavor: Flavor::Gerrit,
        }),
        Arc::new(Rest {
            d: &GITLY,
            api: "https://gitly.org/api/v1",
            flavor: Flavor::Gitly,
        }),
    ]
}

const SERVER_ACCOUNT: Support = Support::No("accounts are managed by the service; there is no key to export");

static GITGUD: Descriptor = Descriptor {
    id: "gitgud",
    name: "GitGud",
    kind: Kind::Hosted,
    maturity: Maturity::Stable,
    evidence: Evidence::ToolRun,
    default_enabled: true,
    public_only: false,
    hosts: &["gitgud.io", "ssh.gitgud.io"],
    schemes: &[],
    homepage: "https://gitgud.io",
    tools: &[],
    token: Some(TokenAuth {
        env: "GM_GITGUD_TOKEN",
        git_host: "gitgud.io",
        git_user: Some("oauth2"),
        help: "GitGud > Preferences > Access tokens; scopes: api, write_repository",
    }),
    limits: Limits {
        max_push_bytes: None,
        max_object_bytes: None,
        max_repo_bytes: None,
        note: "no limit is published in the API; check the project settings",
    },
    capabilities: &[
        (
            Capability::AuthStatus,
            Support::Partial("GitLab API v4; tested against a mock server, not with an account"),
        ),
        (Capability::Login, Support::Yes),
        (Capability::Logout, Support::Yes),
        (Capability::Identities, Support::Yes),
        (Capability::IdentityExport, SERVER_ACCOUNT),
        (
            Capability::RepoCreate,
            Support::Partial("GitLab API v4; tested against a mock server, not with an account"),
        ),
        (
            Capability::RepoList,
            Support::Partial("GitLab API v4; tested against a mock server, not with an account"),
        ),
        (Capability::RepoInfo, Support::Yes),
        (Capability::Clone, Support::Yes),
        (Capability::Fetch, Support::Yes),
        (
            Capability::Push,
            Support::Partial("standard Git transport; not tested with an account"),
        ),
        (
            Capability::ForcePush,
            Support::Partial("GitLab protects the default branch by default; allow force pushes in its settings"),
        ),
        (
            Capability::BranchCreate,
            Support::Partial("standard Git transport; not tested with an account"),
        ),
        (
            Capability::BranchDelete,
            Support::Partial("standard Git transport; not tested with an account"),
        ),
        (
            Capability::Tags,
            Support::Partial("standard Git transport; not tested with an account"),
        ),
        (Capability::PrivateRepos, Support::Yes),
        (
            Capability::Lfs,
            Support::Partial("Git LFS uploads the files; gm does not scan or copy them"),
        ),
    ],
    notes: &[
        "SSH uses the host ssh.gitgud.io.",
        "GitGud's terms forbid spam and automated posting. gm sends `ci.skip` with each synchronisation, never repeats an unchanged one and waits when the server asks for it.",
    ],
};

static GITMOAP: Descriptor = Descriptor {
    id: "gitmoap",
    name: "Gitmoap",
    kind: Kind::Hosted,
    maturity: Maturity::Experimental,
    evidence: Evidence::ToolRun,
    default_enabled: false,
    public_only: false,
    hosts: &["git.gitmoap.com"],
    schemes: &[],
    homepage: "https://gitmoap.com",
    tools: &[],
    token: Some(TokenAuth {
        env: "GM_GITMOAP_TOKEN",
        git_host: "git.gitmoap.com",
        git_user: Some("gm"),
        help: "Gitmoap > Settings > Access tokens; scopes: git:read, git:write and repository access",
    }),
    limits: Limits {
        max_push_bytes: None,
        max_object_bytes: None,
        max_repo_bytes: Some(5 << 30),
        note: "the Free plan includes 5 GiB in total and 60 pushes per minute, according to the documentation",
    },
    capabilities: &caps(
        UNTESTED,
        READ_PUBLICLY,
        Support::No("Gitmoap's documentation says that Git LFS is not supported"),
    ),
    notes: &[
        "Repository names must include the group: GROUP/NAME.",
        "No SSH access.",
        "Reading public repositories was checked against the service on 2026-12-30; everything that needs an account was not.",
    ],
};

static SMOLFORGE: Descriptor = Descriptor {
    id: "smolforge",
    name: "SmolForge",
    kind: Kind::Hosted,
    maturity: Maturity::Experimental,
    evidence: Evidence::DocsOnly,
    default_enabled: false,
    public_only: false,
    hosts: &["forge.smol.ai"],
    schemes: &[],
    homepage: "https://forge.smol.ai",
    tools: &[],
    token: Some(TokenAuth {
        env: "GM_SMOLFORGE_TOKEN",
        git_host: "forge.smol.ai",
        git_user: Some("gm"),
        help: "a personal access token (forge_pat_...) from the SmolForge settings",
    }),
    limits: Limits {
        max_push_bytes: Some(500 << 20),
        max_object_bytes: None,
        max_repo_bytes: None,
        note: "the documentation states 500 MiB per push",
    },
    capabilities: &caps(UNTESTED, UNTESTED, UNTESTED),
    notes: &[
        "The service calls itself a preview; do not keep the only copy there.",
        "Unlisted repositories can be read by anyone who has the URL.",
    ],
};

static REBASELY: Descriptor = Descriptor {
    id: "rebasely",
    name: "Rebasely",
    kind: Kind::Hosted,
    maturity: Maturity::Experimental,
    evidence: Evidence::DocsOnly,
    default_enabled: false,
    public_only: false,
    hosts: &["rebasely.com"],
    schemes: &[],
    homepage: "https://rebasely.com",
    tools: &[],
    token: Some(TokenAuth {
        env: "GM_REBASELY_TOKEN",
        git_host: "rebasely.com",
        git_user: Some("gm"),
        help: "a token (dgp_... or dga_...) with repo:read, repo:write and repo:create",
    }),
    limits: Limits {
        max_push_bytes: Some(100_000_000),
        max_object_bytes: Some(100 << 20),
        max_repo_bytes: Some(5_000_000_000),
        note: "the documentation states 100 MB per push, 100 MiB per object, 5 GB per repository, 300 pushes per hour and 100 new repositories per day",
    },
    capabilities: &caps(
        Support::No("the API has no endpoint that lists repositories"),
        UNTESTED,
        Support::No("Rebasely's documentation says that Git LFS is not supported"),
    ),
    notes: &[
        "Beta: the service warns that data may be erased.",
        "New repositories are always private; publishing needs an owner's approval on the website.",
        "No SSH access.",
    ],
};

const READ_PUBLICLY: Support = Support::Partial("checked with public repositories; private ones were not tested");

/// Hosted services that were only read about share this shape.
const fn caps(list: Support, read: Support, lfs: Support) -> [(Capability, Support); 17] {
    [
        (Capability::AuthStatus, UNTESTED),
        (Capability::Login, UNTESTED),
        (
            Capability::Logout,
            Support::Partial("removes the token from this computer; revoke it on the website too"),
        ),
        (Capability::Identities, UNTESTED),
        (Capability::IdentityExport, SERVER_ACCOUNT),
        (Capability::RepoCreate, UNTESTED),
        (Capability::RepoList, list),
        (Capability::RepoInfo, read),
        (Capability::Clone, read),
        (Capability::Fetch, read),
        (Capability::Push, UNTESTED),
        (Capability::ForcePush, UNTESTED),
        (Capability::BranchCreate, UNTESTED),
        (Capability::BranchDelete, UNTESTED),
        (Capability::Tags, UNTESTED),
        (Capability::PrivateRepos, UNTESTED),
        (Capability::Lfs, lfs),
    ]
}

static GERRITHUB: Descriptor = Descriptor {
    id: "gerrithub",
    name: "GerritHub",
    kind: Kind::Hosted,
    maturity: Maturity::Experimental,
    evidence: Evidence::ToolRun,
    default_enabled: false,
    public_only: false,
    hosts: &["review.gerrithub.io"],
    schemes: &[],
    homepage: "https://www.gerrithub.io",
    tools: &[],
    token: Some(TokenAuth {
        env: "GM_GERRITHUB_TOKEN",
        git_host: "review.gerrithub.io",
        git_user: None,
        help: "GerritHub > Settings > HTTP Credentials; also pass --account <user name>",
    }),
    limits: Limits {
        max_push_bytes: None,
        max_object_bytes: None,
        max_repo_bytes: None,
        note: "no limit is published",
    },
    capabilities: &[
        (
            Capability::AuthStatus,
            Support::Partial("standard Gerrit API; tested against a mock server, not with an account"),
        ),
        (Capability::Login, Support::Yes),
        (Capability::Logout, Support::Yes),
        (Capability::Identities, Support::Yes),
        (Capability::IdentityExport, SERVER_ACCOUNT),
        (
            Capability::RepoCreate,
            Support::No(
                "repositories are imported from GitHub on the GerritHub website, which asks for access to your GitHub account",
            ),
        ),
        (
            Capability::RepoList,
            Support::Partial("lists every project that you can see, not only yours"),
        ),
        (
            Capability::RepoInfo,
            Support::Partial("Gerrit does not report whether a project is public"),
        ),
        (Capability::Clone, Support::Yes),
        (Capability::Fetch, Support::Yes),
        (
            Capability::Push,
            Support::Partial("reviews go to refs/for/<branch>; a direct push needs extra permissions"),
        ),
        (
            Capability::ForcePush,
            Support::Partial("needs the Force Push permission on the project"),
        ),
        (
            Capability::BranchCreate,
            Support::Partial("needs the Create Reference permission"),
        ),
        (
            Capability::BranchDelete,
            Support::Partial("needs the Delete Reference permission"),
        ),
        (
            Capability::Tags,
            Support::Partial("needs the Create Annotated Tag permission"),
        ),
        (
            Capability::PrivateRepos,
            Support::Partial("follows the GitHub repository; not tested"),
        ),
        (Capability::Lfs, UNTESTED),
    ],
    notes: &[
        "A code review front end for GitHub repositories, not an independent mirror.",
        "GerritHub replicates to GitHub and overwrites branches there. Do not use it as a backup of the same GitHub repository.",
    ],
};

const GITLY_SOURCE: Support = Support::Partial("written from the source code; the public server did not answer");

static GITLY: Descriptor = Descriptor {
    id: "gitly",
    name: "Gitly",
    kind: Kind::Hosted,
    maturity: Maturity::Experimental,
    evidence: Evidence::SourceRead,
    default_enabled: false,
    public_only: false,
    hosts: &["gitly.org"],
    schemes: &[],
    homepage: "https://gitly.org",
    tools: &[],
    token: Some(TokenAuth {
        env: "GM_GITLY_TOKEN",
        git_host: "gitly.org",
        git_user: None,
        help: "Gitly > Settings > API tokens; scopes: read_api, read_repository, write_repository. Also pass --account <user name>",
    }),
    limits: Limits {
        max_push_bytes: None,
        max_object_bytes: None,
        max_repo_bytes: None,
        note: "no limit is published",
    },
    capabilities: &[
        (Capability::AuthStatus, GITLY_SOURCE),
        (Capability::Login, GITLY_SOURCE),
        (
            Capability::Logout,
            Support::Partial("removes the token from this computer; revoke it on the website too"),
        ),
        (Capability::Identities, GITLY_SOURCE),
        (Capability::IdentityExport, SERVER_ACCOUNT),
        (
            Capability::RepoCreate,
            Support::No("the source code has no API route that creates a repository; use the website"),
        ),
        (Capability::RepoList, GITLY_SOURCE),
        (Capability::RepoInfo, GITLY_SOURCE),
        (
            Capability::Clone,
            Support::Partial("standard Git transport; the public server did not answer"),
        ),
        (
            Capability::Fetch,
            Support::Partial("standard Git transport; the public server did not answer"),
        ),
        (
            Capability::Push,
            Support::Partial("standard Git transport; the public server did not answer"),
        ),
        (Capability::ForcePush, Support::Partial("protected branches refuse it")),
        (
            Capability::BranchCreate,
            Support::Partial("standard Git transport; the public server did not answer"),
        ),
        (
            Capability::BranchDelete,
            Support::Partial("standard Git transport; the public server did not answer"),
        ),
        (
            Capability::Tags,
            Support::Partial("standard Git transport; the public server did not answer"),
        ),
        (
            Capability::PrivateRepos,
            Support::Partial("present in the source code; not tested"),
        ),
        (
            Capability::Lfs,
            Support::Partial("present in the source code; not tested"),
        ),
    ],
    notes: &[
        "gitly.org returned HTTP 502 or did not answer on 2026-12-30. For your own server, set providers.gitly.endpoint.",
    ],
};

fn text(v: &Value, key: &str) -> Option<String> {
    v[key].as_str().filter(|s| !s.is_empty()).map(str::to_owned)
}

fn visibility(v: &Value) -> Visibility {
    match v["visibility"].as_str() {
        Some("public") => Visibility::Public,
        Some("unlisted") => Visibility::Unlisted,
        // "internal" is limited to signed-in users or a group, but anyone may sign up on a
        // public server, so it does not count as private.
        Some("internal") => Visibility::Unlisted,
        Some("private") => Visibility::Private,
        _ => Visibility::Unknown,
    }
}

impl Rest {
    fn client(&self, ctx: &Ctx, token: Option<Secret>) -> Result<Api> {
        let auth = match (token, self.flavor) {
            (None, _) => Auth::None,
            (Some(t), Flavor::Gerrit) => Auth::Basic(ctx.account(self.d.id), t),
            (Some(t), _) => Auth::Bearer(t),
        };
        let mut api = Api::new(&ctx.endpoint(self.d.id, self.api), auth)?;
        api.cooldown = Some(gm_core::cooldown::Cooldown::new(ctx, self.d));
        api.strip_xssi = self.flavor == Flavor::Gerrit;
        Ok(api)
    }

    fn signed_in(&self, ctx: &Ctx) -> Result<Api> {
        let Some((token, _)) = ctx.token(self.d)? else {
            let help = self.d.token.map_or("", |t| t.help);
            return Err(
                GmError::new(ErrorCode::AuthRequired, format!("not logged in to {}", self.d.name))
                    .target(self.d.id)
                    .hint(format!(
                        "create a token ({help}), then run `gm auth login {} --token-stdin`",
                        self.d.id
                    )),
            );
        };
        self.client(ctx, Some(token))
    }

    async fn whoami(&self, api: &Api) -> Result<String> {
        let path = match self.flavor {
            Flavor::GitLab | Flavor::Rebasely | Flavor::Gitmoap => "/user",
            Flavor::SmolForge => "/api/auth/whoami",
            Flavor::Gerrit => "/a/accounts/self",
            Flavor::Gitly => "/me",
        };
        let body = api.get(path).await?.body;
        ["username", "login", "name", "handle", "email"]
            .iter()
            .find_map(|k| [&body, &body["user"], &body["account"]].iter().find_map(|v| text(v, k)))
            .ok_or_else(|| {
                GmError::new(ErrorCode::ExternalToolFailed, "the service did not name the account").target(self.d.id)
            })
    }

    fn info(&self, v: &Value, git: &str) -> RepoInfo {
        let (name, clone_url, web_url, vis) = match self.flavor {
            Flavor::GitLab => (
                text(v, "path_with_namespace"),
                text(v, "http_url_to_repo"),
                text(v, "web_url"),
                visibility(v),
            ),
            Flavor::Gitmoap => {
                let path = text(v, "full_path");
                (
                    path.clone(),
                    text(v, "clone_url").or_else(|| path.map(|p| format!("{git}/{p}.git"))),
                    None,
                    visibility(v),
                )
            }
            Flavor::SmolForge => {
                let name = text(&v["owner"], "username")
                    .zip(text(v, "name"))
                    .map(|(o, n)| format!("{o}/{n}"));
                (
                    name.clone(),
                    name.map(|n| format!("{git}/{n}.git")),
                    None,
                    visibility(v),
                )
            }
            Flavor::Rebasely => {
                let name = text(v, "full_name")
                    .or_else(|| text(v, "org").zip(text(v, "name")).map(|(o, n)| format!("{o}/{n}")));
                (
                    name.clone(),
                    name.map(|n| format!("{git}/{n}.git")),
                    None,
                    visibility(v),
                )
            }
            Flavor::Gerrit => (
                text(v, "name"),
                text(v, "name").map(|n| format!("{git}/{n}")),
                None,
                Visibility::Unknown,
            ),
            Flavor::Gitly => (
                text(v, "full_name"),
                text(v, "http_url"),
                None,
                match v["is_public"].as_bool() {
                    Some(true) => Visibility::Public,
                    Some(false) => Visibility::Private,
                    None => Visibility::Unknown,
                },
            ),
        };
        RepoInfo {
            name: name.unwrap_or_default(),
            clone_url,
            web_url,
            visibility: vis,
            default_branch: text(v, "default_branch"),
            size_bytes: v["size_bytes"].as_u64().or(v["statistics"]["repository_size"].as_u64()),
        }
    }

    fn git_base(&self) -> String {
        self.d
            .token
            .map_or_else(String::new, |t| format!("https://{}", t.git_host))
    }
}

#[async_trait]
impl Provider for Rest {
    fn descriptor(&self) -> &'static Descriptor {
        self.d
    }

    fn pacing(&self) -> Pacing {
        Pacing {
            after_push: true,
            min_interval_secs: 0,
            // A copy must not start the CI jobs of the original.
            push_options: if self.flavor == Flavor::GitLab {
                &["ci.skip"]
            } else {
                &[]
            },
        }
    }

    fn replicates_to(&self, url: &RemoteUrl) -> Option<String> {
        // GerritHub pushes every project to the GitHub repository with the same name.
        let name = url.slug().strip_prefix("a/").unwrap_or(url.slug());
        (self.flavor == Flavor::Gerrit).then(|| format!("github.com/{name}").to_ascii_lowercase())
    }

    async fn auth_status(&self, ctx: &Ctx) -> Result<AuthStatus> {
        self.d.require(Capability::AuthStatus)?;
        let Some((token, source)) = ctx.token(self.d)? else {
            return Ok(AuthStatus {
                authenticated: false,
                account: None,
                managed_by: "gm".into(),
                detail: Some("no token is stored".into()),
            });
        };
        match self.whoami(&self.client(ctx, Some(token))?).await {
            Ok(name) => Ok(AuthStatus {
                authenticated: true,
                account: Some(name),
                managed_by: source.into(),
                detail: None,
            }),
            Err(e) if e.code == ErrorCode::AuthFailed => Ok(AuthStatus {
                authenticated: false,
                account: None,
                managed_by: source.into(),
                detail: Some("the service refused the token".into()),
            }),
            Err(e) => Err(e),
        }
    }

    async fn login(&self, ctx: &Ctx, token: Option<Secret>) -> Result<LoginOutcome> {
        self.d.require(Capability::Login)?;
        let token = token.filter(|t| !t.is_empty()).ok_or_else(|| {
            GmError::new(ErrorCode::Usage, "a token is required").hint(self.d.token.map_or("", |t| t.help))
        })?;
        // Checked before it is stored, so that a typing error does not replace a working token.
        let name = self.whoami(&self.client(ctx, Some(token.clone()))?).await?;
        ctx.secrets
            .set(&token_key(self.d.id, &ctx.account(self.d.id)), &token)?;
        Ok(LoginOutcome::Done(AuthStatus {
            authenticated: true,
            account: Some(name),
            managed_by: "gm".into(),
            detail: None,
        }))
    }

    async fn identities(&self, ctx: &Ctx) -> Result<Vec<Identity>> {
        self.d.require(Capability::Identities)?;
        let name = self.whoami(&self.signed_in(ctx)?).await?;
        Ok(vec![Identity {
            id: name,
            label: Some(ctx.account(self.d.id)),
            active: true,
        }])
    }

    async fn create_repo(&self, ctx: &Ctx, r: &CreateRepo) -> Result<RepoInfo> {
        self.d.require(Capability::RepoCreate)?;
        let (owner, name) = check_repo_name(&r.name)?;
        let need_owner = || GmError::new(ErrorCode::Usage, format!("{} needs OWNER/NAME", self.d.name)).target(&r.name);
        let vis = r.visibility.as_str();
        let refused = |why: &str| {
            Err(GmError::new(
                ErrorCode::Unsupported,
                format!("{} cannot create {vis} repositories", self.d.name),
            )
            .cause(why))
        };
        if r.visibility == Visibility::Unknown {
            return Err(GmError::new(ErrorCode::Usage, "choose a visibility"));
        }
        if r.visibility == Visibility::Unlisted && self.flavor != Flavor::SmolForge {
            return refused("the service has no unlisted repositories");
        }
        let api = self.signed_in(ctx)?;
        let mut body = json!({ "name": name, "visibility": vis });
        if let Some(d) = &r.description {
            body["description"] = json!(d);
        }
        let created = match self.flavor {
            Flavor::GitLab => {
                body["path"] = json!(name);
                if let Some(o) = owner {
                    let found = api.get(&format!("/namespaces/{}", segment(o))).await?.body;
                    // Without a number GitLab would create the repository in the user's own namespace.
                    let id = found["id"].as_u64().ok_or_else(|| {
                        GmError::new(ErrorCode::NotFound, format!("no such group or user: {o}")).target(self.d.id)
                    })?;
                    body["namespace_id"] = json!(id);
                }
                api.post("/projects", body).await?.body
            }
            Flavor::Rebasely => {
                if r.visibility != Visibility::Private {
                    return refused("new repositories are always private; an owner publishes them on the website");
                }
                let org = owner.ok_or_else(need_owner)?;
                body.as_object_mut().expect("object").remove("visibility");
                api.post(&format!("/orgs/{}/repos", segment(org)), body).await?;
                return self.repo_info(ctx, &r.name).await;
            }
            Flavor::Gitmoap => {
                let group = owner.ok_or_else(need_owner)?;
                let found = api.get(&format!("/groups/by-path/{}", segment(group))).await?.body;
                let id = text(&found, "group_id")
                    .ok_or_else(|| GmError::new(ErrorCode::NotFound, format!("no such group: {group}")))?;
                let request =
                    json!({ "repository_name": name, "group_id": id, "visibility": vis, "description": r.description });
                api.post("/repositories", request).await?.body
            }
            Flavor::SmolForge => {
                if let Some(o) = owner {
                    let me = self.whoami(&api).await?;
                    if o != me {
                        return Err(GmError::new(
                            ErrorCode::Unsupported,
                            "gm creates SmolForge repositories only in your own account",
                        )
                        .target(o));
                    }
                }
                api.post("/api/repos", body).await?.body["repository"].clone()
            }
            Flavor::Gerrit | Flavor::Gitly => return Err(self.d.unsupported(Capability::RepoCreate)),
        };
        let mut info = self.info(&created, &self.git_base());
        if info.name.is_empty() {
            info.name.clone_from(&r.name);
        }
        Ok(info)
    }

    async fn list_repos(&self, ctx: &Ctx, limit: usize) -> Result<Vec<RepoInfo>> {
        self.d.require(Capability::RepoList)?;
        let api = self.signed_in(ctx)?;
        let git = self.git_base();
        let mut out = vec![];
        match self.flavor {
            Flavor::GitLab => {
                let mut page = 1;
                while out.len() < limit {
                    let body = api
                        .get(&format!(
                            "/projects?membership=true&order_by=id&per_page=100&page={page}"
                        ))
                        .await?
                        .body;
                    let items = body.as_array().cloned().unwrap_or_default();
                    out.extend(items.iter().map(|v| self.info(v, &git)));
                    if items.len() < 100 {
                        break;
                    }
                    page += 1;
                }
            }
            Flavor::Gitmoap => {
                let mut next = String::new();
                while out.len() < limit {
                    let body = api.get(&format!("/user/repositories?limit=100{next}")).await?.body;
                    out.extend(
                        body["items"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|v| self.info(v, &git)),
                    );
                    match text(&body, "next_token") {
                        Some(t) => next = format!("&next_token={}", segment(&t)),
                        None => break,
                    }
                }
            }
            Flavor::SmolForge => {
                let body = api.get("/api/repos").await?.body;
                out.extend(
                    body["repositories"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|v| self.info(v, &git)),
                );
            }
            Flavor::Gerrit => {
                let body = api.get(&format!("/a/projects/?n={limit}")).await?.body;
                for name in body.as_object().into_iter().flat_map(|o| o.keys()) {
                    out.push(self.info(&json!({ "name": name }), &git));
                }
            }
            Flavor::Gitly => {
                let me = self.whoami(&api).await?;
                let body = api.get(&format!("/users/{}/repos", segment(&me))).await?.body;
                out.extend(body.as_array().into_iter().flatten().map(|v| self.info(v, &git)));
            }
            Flavor::Rebasely => return Err(self.d.unsupported(Capability::RepoList)),
        }
        out.truncate(limit);
        Ok(out)
    }

    async fn repo_info(&self, ctx: &Ctx, name: &str) -> Result<RepoInfo> {
        self.d.require(Capability::RepoInfo)?;
        let (owner, short) = check_repo_name(name)?;
        let token = ctx.token(self.d)?.map(|(t, _)| t);
        let signed = token.is_some();
        let api = self.client(ctx, token)?;
        let owner = || owner.ok_or_else(|| GmError::new(ErrorCode::Usage, "use OWNER/NAME").target(name));
        let body = match self.flavor {
            Flavor::GitLab => {
                api.get(&format!(
                    "/projects/{}{}",
                    segment(name),
                    if signed { "?statistics=true" } else { "" }
                ))
                .await?
                .body
            }
            Flavor::Gitmoap => api.get(&format!("/repositories/by-path/{}", segment(name))).await?.body,
            Flavor::SmolForge => api
                .get(&format!("/api/repos/{}/{}", segment(owner()?), segment(short)))
                .await?
                .body["repository"]
                .clone(),
            Flavor::Rebasely | Flavor::Gitly => {
                api.get(&format!("/repos/{}/{}", segment(owner()?), segment(short)))
                    .await?
                    .body
            }
            Flavor::Gerrit => {
                let name = name.strip_prefix("a/").unwrap_or(name);
                api.get(&format!(
                    "{}/projects/{}",
                    if signed { "/a" } else { "" },
                    segment(name)
                ))
                .await?
                .body
            }
        };
        let mut info = self.info(&body, &self.git_base());
        if info.name.is_empty() {
            info.name = name.into();
        }
        Ok(info)
    }

    async fn check(&self, ctx: &Ctx) -> Result<Vec<String>> {
        let s = self.auth_status(ctx).await?;
        Ok(vec![match s.account {
            Some(a) => format!("signed in as {a}"),
            None => s.detail.unwrap_or_else(|| "not signed in".into()),
        }])
    }
}
