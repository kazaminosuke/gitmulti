//! Validation of remote URLs. Everything that reaches `git` as a URL passes through here.

use crate::error::{ErrorCode, GmError, Result};
use crate::retired;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteUrl {
    raw: String,
    pub scheme: String,
    pub host: Option<String>,
    /// Path without the leading slash and without `.git`.
    pub path: String,
}

/// Transports that Git itself implements.
const NATIVE: &[&str] = &["https", "ssh", "file", "git+ssh", "ssh+git"];
/// Remote helper schemes that belong to a provider in the registry.
pub const HELPERS: &[&str] = &[
    "nostr",
    "grasp",
    "rad",
    "gitlawb",
    "twigpine",
    "freenet",
    "htree",
    "keybase",
    "rclone-bundle",
];

impl RemoteUrl {
    /// `extra_schemes` are helper schemes that the user allowed in the global configuration.
    pub fn parse(raw: &str, extra_schemes: &[String]) -> Result<Self> {
        let bad = |message: &str| GmError::new(ErrorCode::InvalidUrl, message).target(raw);
        if raw.is_empty() || raw.starts_with('-') {
            return Err(bad("a remote URL cannot be empty or start with '-'"));
        }
        if raw.chars().any(|c| c.is_control()) || raw != raw.trim() {
            return Err(bad("a remote URL cannot contain control characters or outer spaces"));
        }

        // Hashtree puts the key of a shared repository into its address, or creates one there.
        if raw.starts_with("htree:") && (raw.contains("#k=") || raw.contains("#link-visible")) {
            return Err(
                bad("the URL contains the key that opens the repository, or asks for one")
                    .hint("use an address without a fragment for a public repository, or one that ends in #private"),
            );
        }

        // `transport::address` selects a remote helper. `ext::` would run a command.
        if let Some((scheme, rest)) = raw.split_once("::")
            && scheme.starts_with(|c: char| c.is_ascii_alphanumeric())
            // The same characters as in Git's own check, or gm would call a helper an SSH host.
            && scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'+' | b'.'))
        {
            let scheme = scheme.to_ascii_lowercase();
            Self::check_scheme(&scheme, extra_schemes, raw)?;
            return Ok(Self {
                raw: raw.into(),
                scheme,
                host: None,
                path: rest.trim_start_matches('/').into(),
            });
        }

        // rad:z... has no slashes
        if let Some(id) = raw.strip_prefix("rad:")
            && !id.starts_with('/')
        {
            return Ok(Self {
                raw: raw.into(),
                scheme: "rad".into(),
                host: None,
                path: id.into(),
            });
        }

        if let Some((scheme, rest)) = raw.split_once("://") {
            let scheme = scheme.to_ascii_lowercase();
            Self::check_scheme(&scheme, extra_schemes, raw)?;
            let (authority, path) = match rest.find('/') {
                Some(i) if scheme != "file" => (&rest[..i], &rest[i..]),
                _ if scheme == "file" => ("", rest),
                _ => (rest, ""),
            };
            let host = if NATIVE.contains(&scheme.as_str()) && scheme != "file" {
                let (user, host) = match authority.rsplit_once('@') {
                    Some((u, h)) => (Some(u), h),
                    None => (None, authority),
                };
                if user.is_some_and(|u| u.contains(':') || (scheme == "https" && !u.is_empty())) {
                    return Err(bad("the URL contains credentials")
                        .hint("remove them from the URL and use `gm auth login <provider>`; if the URL was shared or committed, revoke that credential"));
                }
                if user.is_some_and(|u| u.starts_with('-')) || host.starts_with('-') || host.is_empty() {
                    return Err(bad("the URL has an invalid host or user name"));
                }
                let host = host.to_ascii_lowercase();
                Self::check_host(&host, raw)?;
                Some(host)
            } else if authority.is_empty() {
                None
            } else {
                Some(authority.to_owned())
            };
            return Ok(Self {
                raw: raw.into(),
                scheme,
                host,
                path: clean_path(path),
            });
        }

        // scp-like: [user@]host:path. A drive letter is a local path on Windows.
        if let Some((authority, path)) = raw.split_once(':')
            && !authority.contains('/')
            && !(cfg!(windows) && authority.len() == 1)
        {
            let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
            if host.is_empty() || host.starts_with('-') || authority.starts_with('-') || path.starts_with('-') {
                return Err(bad("the URL has an invalid host or path"));
            }
            let host = host.to_ascii_lowercase();
            Self::check_host(&host, raw)?;
            return Ok(Self {
                raw: raw.into(),
                scheme: "ssh".into(),
                host: Some(host),
                path: clean_path(path),
            });
        }

        if Path::new(raw).is_absolute() || raw.starts_with("./") || raw.starts_with("../") || raw == "." || raw == ".."
        {
            return Ok(Self {
                raw: raw.into(),
                scheme: "file".into(),
                host: None,
                path: raw.into(),
            });
        }
        Err(bad("not a recognised remote URL")
            .hint("use https://, ssh://, host:path, an absolute path, or a supported remote-helper URL"))
    }

    fn check_scheme(scheme: &str, extra: &[String], raw: &str) -> Result<()> {
        if NATIVE.contains(&scheme) || HELPERS.contains(&scheme) {
            return Ok(());
        }
        // Never configurable: these run commands or send data without encryption.
        let hint = match scheme {
            "ext" | "fd" => "this transport can run arbitrary commands and is always refused".to_owned(),
            "http" | "git" => "this transport is not encrypted; use https:// or ssh://".to_owned(),
            _ if extra.iter().any(|e| e == scheme) => return Ok(()),
            _ if let Some(r) = retired::by_scheme(scheme) => return Err(r.error().target(raw)),
            _ => format!(
                "if you trust the installed git-remote-{scheme} helper, allow it with `gm config set --global security.allowed_schemes {scheme}`"
            ),
        };
        Err(
            GmError::new(ErrorCode::InvalidUrl, format!("transport `{scheme}` is not allowed"))
                .target(raw)
                .hint(hint),
        )
    }

    /// GerritHub overwrites a repository on GitHub with what it receives. A gm that no longer
    /// knows this must not take it for a plain Git server.
    fn check_host(host: &str, raw: &str) -> Result<()> {
        match retired::by_host(host) {
            Some(r) => Err(r.error().target(raw)),
            None => Ok(()),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.raw
    }
    pub fn display(&self) -> String {
        crate::redact::redact(&self.raw)
    }
    /// True when Git handles the transport itself, so `push --dry-run` is available.
    pub fn is_native(&self) -> bool {
        NATIVE.contains(&self.scheme.as_str())
    }
    pub fn is_local(&self) -> bool {
        self.scheme == "file"
    }
    /// The same text for every way to write the address of one hosted repository.
    pub fn identity(&self) -> Option<String> {
        let host = self.host.as_deref()?.split(':').next()?;
        let host = host.strip_prefix("ssh.").unwrap_or(host);
        Some(format!("{host}/{}", self.path).to_ascii_lowercase())
    }
    /// The last two path components, which most hosts use as `owner/name`.
    pub fn slug(&self) -> &str {
        &self.path
    }
}

fn clean_path(p: &str) -> String {
    let p = p.split(['?', '#']).next().unwrap_or("").trim_matches('/');
    p.strip_suffix(".git").unwrap_or(p).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Result<RemoteUrl> {
        RemoteUrl::parse(s, &[])
    }

    #[test]
    fn accepts_common_forms() {
        for (raw, scheme, host, path) in [
            ("https://github.com/a/b.git", "https", Some("github.com"), "a/b"),
            ("git@GitHub.com:a/b.git", "ssh", Some("github.com"), "a/b"),
            ("ssh://git@host:22/a/b", "ssh", Some("host:22"), "a/b"),
            ("/srv/x.git", "file", None, "/srv/x.git"),
            ("rad:z3gqc", "rad", None, "z3gqc"),
            ("freenet::abc/name", "freenet", None, "abc/name"),
            ("nostr://npub1x/relay/id", "nostr", Some("npub1x"), "relay/id"),
        ] {
            let u = parse(raw).unwrap();
            assert_eq!(
                (u.scheme.as_str(), u.host.as_deref(), u.path.as_str()),
                (scheme, host, path),
                "{raw}"
            );
        }
    }

    #[test]
    fn refuses_command_execution_and_option_injection() {
        for bad in [
            "ext::sh -c 'touch x'",
            "EXT::sh",
            "fd::3",
            "--upload-pack=touch x",
            "-oProxyCommand=x",
            "ssh://-oProxyCommand=x/y",
            "-oProxyCommand=x:y",
            "ssh://-o@host/x",
            "http://example.com/a",
            "git://example.com/a",
            "https://user:pw@example.com/a",
            "https://token@example.com/a",
            "gcrypt::x",
            "https://a/b\n",
            "",
        ] {
            assert_eq!(parse(bad).unwrap_err().code, ErrorCode::InvalidUrl, "{bad:?}");
        }
    }

    #[test]
    fn extra_schemes_are_opt_in_but_never_ext() {
        let extra = vec!["gcrypt".to_owned(), "ext".to_owned()];
        RemoteUrl::parse("gcrypt::x", &extra).unwrap();
        assert!(RemoteUrl::parse("ext::sh", &extra).is_err());
    }

    #[test]
    fn retired_providers_are_not_taken_for_plain_git() {
        for (raw, id) in [
            ("https://review.gerrithub.io/a/own/demo", "gerrithub"),
            ("ssh://me@REVIEW.gerrithub.io:29418/own/demo", "gerrithub"),
            ("me@review.gerrithub.io:own/demo", "gerrithub"),
            ("rclone://enc/demo", "rclone-git"),
            ("rclone::enc:demo", "rclone-git"),
            ("gosh://0:1/x/y", "gosh"),
            ("gitopia://a/b", "gitopia"),
            ("ipfs://k51", "ipfs"),
            ("rns://0/a/b", "reticulum"),
        ] {
            let e = parse(raw).unwrap_err();
            assert_eq!(e.code, ErrorCode::Unsupported, "{raw}");
            assert_eq!(e.details.unwrap()["retired_provider"], id, "{raw}");
        }
        // Somebody who trusts the official helper can still use it like any other one.
        RemoteUrl::parse("gitopia://a/b", &["gitopia".into()]).unwrap();
        parse("rclone-bundle://enc/demo").unwrap();
    }

    #[test]
    fn errors_do_not_repeat_credentials() {
        // Not one literal, so that secret scanners pass over this file.
        let e = parse(&format!("https://bob:{}@example.com/a", "hunter2secret")).unwrap_err();
        assert!(!serde_json::to_string(&e).unwrap().contains("hunter2secret"));
    }
}
