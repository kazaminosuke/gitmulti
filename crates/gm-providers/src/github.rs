//! GitHub through the official `gh` CLI, which keeps the credential.

use crate::{check_repo_name, tool, tool_cmd, tool_error, tool_json};
use async_trait::async_trait;
use gm_core::config::Visibility;
use gm_core::exec::Output;
use gm_core::provider::*;
use gm_core::secretstore::Secret;
use gm_core::{Ctx, ErrorCode, GmError, Result};
use serde_json::Value;

pub struct GitHub;

const SUBSTITUTE: Support = Support::Partial("uses gh; tested with a substitute gh, not on GitHub");
const TRANSPORT: Support = Support::Partial("standard Git transport; not tested with an account");

static D: Descriptor = Descriptor {
    id: "github",
    name: "GitHub",
    kind: Kind::Hosted,
    maturity: Maturity::Stable,
    evidence: Evidence::ToolRun,
    default_enabled: true,
    public_only: false,
    hosts: &["github.com", "ssh.github.com"],
    schemes: &[],
    homepage: "https://github.com",
    tools: &[Tool {
        name: "gh",
        install: "pacman -S github-cli, or https://cli.github.com",
    }],
    token: None,
    limits: Limits {
        max_push_bytes: Some(2 << 30),
        max_object_bytes: Some(100 << 20),
        max_repo_bytes: None,
        note: "GitHub blocks files above 100 MiB and pushes above 2 GiB; larger files need Git LFS",
    },
    capabilities: &[
        (Capability::AuthStatus, Support::Yes),
        (
            Capability::Login,
            Support::Partial("starts `gh auth login`; the interactive part was not tested"),
        ),
        (
            Capability::Logout,
            Support::Partial("run `gh auth logout`; gm does not remove credentials that gh owns"),
        ),
        (Capability::Identities, SUBSTITUTE),
        (
            Capability::IdentityExport,
            Support::No("accounts are managed by GitHub; there is no key to export"),
        ),
        (Capability::RepoCreate, SUBSTITUTE),
        (Capability::RepoList, SUBSTITUTE),
        (Capability::RepoInfo, SUBSTITUTE),
        (Capability::Clone, Support::Yes),
        (Capability::Fetch, Support::Yes),
        (Capability::Push, TRANSPORT),
        (Capability::ForcePush, TRANSPORT),
        (Capability::BranchCreate, TRANSPORT),
        (Capability::BranchDelete, TRANSPORT),
        (Capability::Tags, TRANSPORT),
        (Capability::PrivateRepos, SUBSTITUTE),
        (
            Capability::Lfs,
            Support::Partial("Git LFS uploads the files; gm does not scan or copy them"),
        ),
    ],
    notes: &[
        "A backup repository on GitHub runs the workflows that it receives. Turn Actions off in its settings.",
        "Git over HTTPS needs a credential helper; `gh auth setup-git` configures one.",
        "Commits removed by a force push stay reachable by their ID and through pull requests until GitHub support removes them.",
    ],
};

const FIELDS: &str = "nameWithOwner,url,sshUrl,visibility,defaultBranchRef,diskUsage";

fn info(v: &Value) -> RepoInfo {
    RepoInfo {
        name: v["nameWithOwner"].as_str().unwrap_or("").into(),
        clone_url: v["url"].as_str().map(|u| format!("{u}.git")),
        web_url: v["url"].as_str().map(Into::into),
        visibility: match v["visibility"].as_str() {
            Some("PUBLIC") => Visibility::Public,
            // Internal repositories are visible to the whole organisation, not to the public.
            Some("PRIVATE" | "INTERNAL") => Visibility::Private,
            _ => Visibility::Unknown,
        },
        default_branch: v["defaultBranchRef"]["name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(Into::into),
        size_bytes: v["diskUsage"].as_u64().map(|k| k * 1024),
    }
}

fn failure(what: &str, out: &Output) -> GmError {
    if out.code == Some(4) {
        return GmError::new(ErrorCode::AuthRequired, "gh is not logged in")
            .target(D.id)
            .hint("run `gh auth login`");
    }
    let mut e = tool_error(&D, what, out);
    let s = out.stderr.to_ascii_lowercase();
    if s.contains("rate limit") {
        e.code = ErrorCode::RateLimited;
    } else if s.contains("could not resolve to a repository") {
        e.code = ErrorCode::NotFound;
        e = e.hint("check the name; private repositories look missing without permission");
    } else if s.contains("error connecting") || s.contains("dial tcp") {
        e.code = ErrorCode::Network;
    }
    e.retryable = e.code.retryable();
    e
}

impl GitHub {
    async fn accounts(&self, ctx: &Ctx) -> Result<Vec<Value>> {
        let out = tool(
            ctx,
            &D,
            &["auth", "status", "--hostname", "github.com", "--json", "hosts"],
        )
        .await?;
        if !out.ok() {
            return Err(failure("read its login state", &out));
        }
        Ok(tool_json(&D, &out)?["hosts"]["github.com"]
            .as_array()
            .cloned()
            .unwrap_or_default())
    }
}

#[async_trait]
impl Provider for GitHub {
    fn descriptor(&self) -> &'static Descriptor {
        &D
    }

    async fn auth_status(&self, ctx: &Ctx) -> Result<AuthStatus> {
        let accounts = self.accounts(ctx).await?;
        let active = accounts.iter().find(|a| a["active"] == true);
        Ok(AuthStatus {
            authenticated: active.is_some_and(|a| a["state"] == "success"),
            account: active.and_then(|a| a["login"].as_str()).map(Into::into),
            managed_by: "gh".into(),
            detail: active.map(|a| {
                format!(
                    "state {}, git protocol {}",
                    a["state"].as_str().unwrap_or("?"),
                    a["gitProtocol"].as_str().unwrap_or("?")
                )
            }),
        })
    }

    async fn login(&self, ctx: &Ctx, token: Option<Secret>) -> Result<LoginOutcome> {
        if token.is_some() {
            return Err(D
                .unsupported(Capability::Login)
                .cause("gh owns the GitHub credential")
                .hint("pass the token to `gh auth login --with-token` yourself"));
        }
        Ok(LoginOutcome::RunInteractive(tool_cmd(ctx, &D)?.args([
            "auth",
            "login",
            "--hostname",
            "github.com",
        ])))
    }

    async fn identities(&self, ctx: &Ctx) -> Result<Vec<Identity>> {
        Ok(self
            .accounts(ctx)
            .await?
            .iter()
            .filter_map(|a| {
                Some(Identity {
                    id: a["login"].as_str()?.into(),
                    label: None,
                    active: a["active"] == true,
                })
            })
            .collect())
    }

    async fn create_repo(&self, ctx: &Ctx, r: &CreateRepo) -> Result<RepoInfo> {
        check_repo_name(&r.name)?;
        let flag = match r.visibility {
            Visibility::Private => "--private",
            Visibility::Public => "--public",
            v => {
                return Err(GmError::new(
                    ErrorCode::Unsupported,
                    format!("GitHub has no {} repositories", v.as_str()),
                )
                .hint("use private or public"));
            }
        };
        let mut args = vec!["repo", "create", &r.name, flag];
        if let Some(d) = &r.description {
            args.extend(["--description", d]);
        }
        let out = tool(ctx, &D, &args).await?;
        if !out.ok() {
            return Err(failure("create the repository", &out));
        }
        let created = out.text();
        // A warning may stand next to the address.
        let slug = created
            .split_whitespace()
            .find_map(|w| w.strip_prefix("https://github.com/"))
            .unwrap_or(&r.name)
            .to_owned();
        if !slug.contains('/') {
            return Err(GmError::new(
                ErrorCode::ExternalToolFailed,
                "gh reported success, but did not name the new repository",
            )
            .target(&r.name)
            .hint("look at `gh repo list` before you try again"));
        }
        self.repo_info(ctx, &slug).await
    }

    async fn list_repos(&self, ctx: &Ctx, limit: usize) -> Result<Vec<RepoInfo>> {
        let out = tool(
            ctx,
            &D,
            &["repo", "list", "--limit", &limit.to_string(), "--json", FIELDS],
        )
        .await?;
        if !out.ok() {
            return Err(failure("list repositories", &out));
        }
        Ok(tool_json(&D, &out)?
            .as_array()
            .map(|a| a.iter().map(info).collect())
            .unwrap_or_default())
    }

    async fn repo_info(&self, ctx: &Ctx, name: &str) -> Result<RepoInfo> {
        check_repo_name(name)?;
        // Without the host, GH_HOST could redirect the request.
        let out = tool(
            ctx,
            &D,
            &["repo", "view", &format!("github.com/{name}"), "--json", FIELDS],
        )
        .await?;
        if !out.ok() {
            return Err(failure("read the repository", &out));
        }
        Ok(info(&tool_json(&D, &out)?))
    }

    async fn check(&self, ctx: &Ctx) -> Result<Vec<String>> {
        let s = self.auth_status(ctx).await?;
        Ok(vec![format!(
            "gh account: {} ({})",
            s.account.as_deref().unwrap_or("none"),
            if s.authenticated { "valid" } else { "not usable" }
        )])
    }
}
