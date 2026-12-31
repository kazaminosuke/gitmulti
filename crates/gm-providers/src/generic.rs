//! Destinations that are plain Git servers.

use crate::*;
use async_trait::async_trait;
use gm_core::secretstore::token_key;

pub struct Generic;

const NO_ACCOUNT: Feature = Feature::impossible(
    "Git has no operation for accounts; your SSH agent or Git's credential helper takes care of the login",
);

static GENERIC: Descriptor = Descriptor {
    id: "generic",
    name: "Generic Git remote",
    kind: Kind::Helper,
    maturity: Maturity::Stable,
    evidence: Evidence::LocalRoundTrip,
    default_enabled: true,
    public_only: false,
    permanent: false,
    evicts: false,
    hosts: &[],
    schemes: &[],
    homepage: "https://git-scm.com",
    tools: &[],
    token: None,
    limits: limits("unknown; the server decides"),
    features: |c| {
        match c {
        Capability::AuthStatus
        | Capability::Login
        | Capability::Logout
        | Capability::Identities
        | Capability::IdentityCreate
        | Capability::IdentityExport
        | Capability::IdentityImport => NO_ACCOUNT,
        Capability::RepoCreate => Feature::TOOL.note(
            "for a directory on this computer or on a server that you reach with SSH; HTTPS servers have no common way to create one",
        ),
        Capability::RepoList => {
            Feature::impossible("Git has no operation that lists the repositories of a server")
        }
        Capability::RepoInfo => Feature::TOOL.note("give the URL instead of a name"),
        Capability::Visibility => Feature::SERVICE.note(
            "an HTTPS address that answers without a login is public; everything else is unknown, so declare it",
        ),
        Capability::Lfs => Feature::TOOL.note("if the server supports it"),
        _ => Feature::TOOL,
    }
    },
    notes: &["Any https, ssh or local Git repository. Other helper schemes need security.allowed_schemes."],
};

/// Splits an SSH address into the arguments for `ssh` and the path on the server.
fn ssh_target(url: &RemoteUrl) -> Result<(Vec<String>, String)> {
    let raw = url.as_str();
    let bad = || GmError::new(ErrorCode::InvalidUrl, "gm cannot create a repository at this address").target(raw);
    let (login, port, path) = match raw.split_once("://") {
        Some((_, rest)) => {
            let (authority, path) = rest.split_once('/').ok_or_else(bad)?;
            let (login, port) = match authority.rsplit_once(':') {
                Some((l, p)) => (l, Some(p)),
                None => (authority, None),
            };
            // `/~/x` is relative to the home directory.
            let path = path.strip_prefix("~/").map_or_else(|| format!("/{path}"), Into::into);
            (login, port, path)
        }
        None => {
            let (login, path) = raw.split_once(':').ok_or_else(bad)?;
            (login, None, path.to_owned())
        }
    };
    let plain = |s: &str, more: &[u8]| {
        !s.is_empty() && !s.starts_with('-') && s.bytes().all(|b| b.is_ascii_alphanumeric() || more.contains(&b))
    };
    // A shell on the server reads the path.
    if !plain(login, b"-_.@") || !plain(&path, b"-_./") || port.is_some_and(|p| p.parse::<u16>().is_err()) {
        return Err(bad());
    }
    let mut args = vec!["-o".to_owned(), "BatchMode=yes".into()];
    if let Some(p) = port {
        args.extend(["-p".into(), p.into()]);
    }
    args.extend(["--".into(), login.into()]);
    Ok((args, path))
}

#[async_trait]
impl Provider for Generic {
    fn descriptor(&self) -> &'static Descriptor {
        &GENERIC
    }

    async fn create_repo(&self, ctx: &Ctx, r: &CreateRepo) -> Result<RepoInfo> {
        let url = RemoteUrl::parse(&r.name, &[])?;
        let exists = || GmError::new(ErrorCode::Rejected, "something already exists at this address").target(&r.name);
        match url.scheme.as_str() {
            "file" => {
                let path = PathBuf::from(r.name.trim_start_matches("file://"));
                if std::fs::read_dir(&path).map_or(path.exists(), |mut d| d.next().is_some()) {
                    return Err(exists());
                }
                gm_core::git::Git::new(ctx, std::env::current_dir()?)?
                    .ok(["init", "--quiet", "--bare", "--", &path.to_string_lossy()])
                    .await?;
            }
            "ssh" => {
                let (args, path) = ssh_target(&url)?;
                let ssh = require("ssh", "install OpenSSH")?;
                let out = Cmd::new(ssh)
                    .args(args)
                    // `mkdir` fails when the directory exists, so nothing is ever reused.
                    .arg(format!(
                        "if test -e {path}; then echo gm-exists; else git init --quiet --bare {path}; fi"
                    ))
                    .timeout(ctx.timeout())
                    .output()
                    .await?;
                if !out.ok() {
                    return Err(
                        GmError::new(gm_core::git::classify(&out.stderr).0, "the server did not create the repository")
                            .cause(&out.stderr)
                            .target(&r.name)
                            .hint("this needs an account with a normal shell; otherwise create the repository with the server's own tools"),
                    );
                }
                if out.text().contains("gm-exists") {
                    return Err(exists());
                }
            }
            _ => {
                return Err(
                    GmError::new(ErrorCode::Unsupported, "Git cannot create a repository over HTTPS")
                        .target(&r.name)
                        .hint("create it on the server's website first"),
                );
            }
        }
        Ok(repo(&r.name, Some(r.name.clone()), Visibility::Unknown))
    }

    async fn repo_info(&self, ctx: &Ctx, name: &str) -> Result<RepoInfo> {
        git_info(
            ctx,
            &GENERIC,
            &RemoteUrl::parse(name, &ctx.config.security.allowed_schemes)?,
        )
        .await
    }

    async fn visibility(&self, ctx: &Ctx, url: &RemoteUrl) -> Result<Visibility> {
        anonymous_visibility(ctx, url).await
    }

    fn repo_name(&self, url: &RemoteUrl) -> String {
        url.as_str().to_owned()
    }
}

/// A hosting service of which only the Git server is documented.
pub struct GitFlow;

const NO_API: &str = "the service documents only Git itself: no API, CLI or documentation page answered on 2026-12-31 (/docs, /api, /api/v1/version and the sitemap return 404); use the website";

static GITFLOW: Descriptor = Descriptor {
    id: "gitflow",
    name: "GitFlow Cloud",
    kind: Kind::Hosted,
    maturity: Maturity::Experimental,
    evidence: Evidence::DocsOnly,
    default_enabled: false,
    public_only: false,
    permanent: false,
    evicts: false,
    hosts: &["gitflow.cloud"],
    schemes: &[],
    homepage: "https://gitflow.cloud",
    tools: &[],
    token: Some(TokenAuth {
        env: "GM_GITFLOW_TOKEN",
        git_host: "gitflow.cloud",
        git_user: None,
        help: "the password or access token for Git over HTTPS; also pass --account <user name>",
    }),
    limits: limits("the website names 3 private repositories and 10 GiB for the free plan"),
    features: |c| match c {
        Capability::AuthStatus | Capability::Login => Feature::MOCK
            .note("the service has no way to check a token, so the first fetch or push shows whether it works"),
        Capability::Logout => Feature::MOCK.note("removes the token from this computer; revoke it on the website too"),
        Capability::Identities => Feature::MOCK.note("shows the user name that you gave during the login"),
        Capability::IdentityCreate | Capability::IdentityExport | Capability::IdentityImport => SERVER_ACCOUNT,
        Capability::RepoCreate | Capability::RepoList => Feature::impossible(NO_API),
        Capability::Lfs => Feature::MOCK.note("if the server supports it; the website does not say"),
        _ => Feature::MOCK,
    },
    notes: &[
        "On hold: on 2026-12-31 the website could not reach its own API while an account was being made, so nobody could get one. That is a problem of the connection or the server, not the end of the service.",
        "Only the landing page was available for checking.",
    ],
};

#[async_trait]
impl Provider for GitFlow {
    fn descriptor(&self) -> &'static Descriptor {
        &GITFLOW
    }

    async fn auth_status(&self, ctx: &Ctx) -> Result<AuthStatus> {
        let token = ctx.token(&GITFLOW)?;
        Ok(AuthStatus {
            authenticated: token.is_some(),
            account: token.is_some().then(|| ctx.account(GITFLOW.id)),
            managed_by: token.as_ref().map_or("gm", |(_, from)| from).into(),
            detail: Some(
                match token {
                    Some(_) => "a token is stored; the service has no way to check it",
                    None => "no token is stored",
                }
                .into(),
            ),
        })
    }

    fn check_login(&self, ctx: &Ctx, _with_token: bool) -> Result<()> {
        need_account(ctx, &GITFLOW)
    }

    async fn login(&self, ctx: &Ctx, token: Option<Secret>) -> Result<LoginOutcome> {
        self.check_login(ctx, token.is_some())?;
        let help = GITFLOW.token.map_or("", |t| t.help);
        let token = token
            .filter(|t| !t.is_empty())
            .ok_or_else(|| GmError::new(ErrorCode::Usage, "a token is required").hint(help))?;
        let account = ctx.account(GITFLOW.id);
        ctx.secrets.set(&token_key(GITFLOW.id, &account), &token)?;
        Ok(LoginOutcome::Done(AuthStatus {
            authenticated: true,
            account: Some(account),
            managed_by: "gm".into(),
            detail: Some("stored without a check, which the service does not offer".into()),
        }))
    }

    async fn identities(&self, ctx: &Ctx) -> Result<Vec<Identity>> {
        Ok(self
            .auth_status(ctx)
            .await?
            .account
            .map(|a| identity(a, None, true))
            .into_iter()
            .collect())
    }

    async fn repo_info(&self, ctx: &Ctx, name: &str) -> Result<RepoInfo> {
        check_repo_name(name)?;
        let base = ctx.endpoint(GITFLOW.id, "https://gitflow.cloud");
        let url = RemoteUrl::parse(&format!("{}/{name}.git", base.trim_end_matches('/')), &[])?;
        git_info(ctx, &GITFLOW, &url).await
    }

    async fn visibility(&self, ctx: &Ctx, url: &RemoteUrl) -> Result<Visibility> {
        let https = RemoteUrl::parse(&format!("https://gitflow.cloud/{}.git", url.path), &[])?;
        anonymous_visibility(ctx, &https).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_ssh_addresses_reach_the_shell_of_a_server() {
        let t = |s: &str| ssh_target(&RemoteUrl::parse(s, &[]).unwrap());
        let opts = |more: &[&str]| -> Vec<String> {
            ["-o", "BatchMode=yes"]
                .iter()
                .chain(more)
                .map(|s| (*s).to_owned())
                .collect()
        };
        assert_eq!(
            t("me@host:a/b.git").unwrap(),
            (opts(&["--", "me@host"]), "a/b.git".into())
        );
        assert_eq!(
            t("ssh://me@host:2222/srv/a.git").unwrap(),
            (opts(&["-p", "2222", "--", "me@host"]), "/srv/a.git".into())
        );
        assert_eq!(t("ssh://host/~/a.git").unwrap().1, "a.git");
        for bad in [
            "host:a;id",
            "host:$(id)",
            "host:a b",
            "ssh://host/a'b",
            "host:a`id`",
            "ssh://host:x/a",
        ] {
            assert!(t(bad).is_err(), "{bad}");
        }
    }
}
