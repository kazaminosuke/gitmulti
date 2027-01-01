//! JSON over HTTPS for hosting APIs.

use crate::error::{ErrorCode, GmError, Result};
use crate::secretstore::Secret;
use reqwest::{Method, StatusCode, header};
use serde_json::Value;
use std::time::Duration;

const MAX_BODY: usize = 16 << 20;
const MAX_WAIT: u64 = 10;

/// What to do when the service cannot be reached. Such a failure says nothing about the account.
pub const OUT_OF_REACH: &str =
    "the connection or the server has a problem, not your account; try again later or from another network";

/// Whether a message of Git or of an official tool says that no service answered: the network, a
/// proxy, or the server behind one. Such a message often comes together with a complaint about the
/// login, which is only a consequence.
pub fn out_of_reach(message: &str) -> bool {
    let s = message.to_ascii_lowercase();
    let status = |before: &str| {
        s.match_indices(before).any(|(i, m)| {
            let rest = s[i + m.len()..].trim_start_matches([':', ' ', '=']);
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            digits == 3 && rest.starts_with('5')
        })
    };
    [
        "could not resolve host",
        "could not resolve proxy",
        "name or service not known",
        "temporary failure in name resolution",
        "dns error",
        "connection refused",
        "connection timed out",
        "network is unreachable",
        "no route to host",
        "failed to connect",
        "couldn't connect",
        "error sending request",
        "bad gateway",
        "service unavailable",
        "gateway time",
        "from proxy after connect",
        // The words of `sf`.
        "transport_failure",
        "transport failed",
        "edge_rejected",
        "transient_infrastructure_failure",
    ]
    .iter()
    .any(|w| s.contains(w))
        || ["returned error", "http", "status", "status code", "error code"]
            .iter()
            .any(|w| status(w))
}

/// Tokens go to this address, so it must be HTTPS. Loopback HTTP exists for tests.
pub fn validate_endpoint(endpoint: &str) -> Result<url::Url> {
    let bad = |m: &str| GmError::new(ErrorCode::InvalidConfig, m).target(endpoint);
    let u = url::Url::parse(endpoint).map_err(|_| bad("the endpoint is not a valid URL"))?;
    if !u.username().is_empty() || u.password().is_some() {
        return Err(bad("an endpoint cannot contain credentials"));
    }
    let loopback = match u.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        _ => false,
    };
    if u.scheme() == "https" || (u.scheme() == "http" && loopback) {
        Ok(u)
    } else {
        Err(bad("an endpoint must use https://"))
    }
}

/// Percent-encodes one path segment, including slashes.
pub fn segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[derive(Debug, Clone)]
pub enum Auth {
    None,
    Bearer(Secret),
}

pub struct Api {
    client: reqwest::Client,
    base: String,
    auth: Auth,
    /// Keeps the waiting time that the service asks for.
    pub cooldown: Option<crate::cooldown::Cooldown>,
}

#[derive(Debug, Clone)]
pub struct Reply {
    pub body: Value,
    pub total: Option<u64>,
}

impl Api {
    pub fn new(base: &str, auth: Auth) -> Result<Self> {
        let base = validate_endpoint(base)?.as_str().trim_end_matches('/').to_owned();
        let client = reqwest::Client::builder()
            .user_agent(concat!("gmulti/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(60))
            // A redirect could carry the request to another host.
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| GmError::new(ErrorCode::Internal, "cannot create the HTTP client").cause(e))?;
        Ok(Self {
            client,
            base,
            auth,
            cooldown: None,
        })
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    pub async fn get(&self, path: &str) -> Result<Reply> {
        self.send(Method::GET, path, None).await
    }
    pub async fn post(&self, path: &str, body: Value) -> Result<Reply> {
        self.send(Method::POST, path, Some(body)).await
    }

    pub async fn send(&self, method: Method, path: &str, body: Option<Value>) -> Result<Reply> {
        if let Some(c) = &self.cooldown {
            c.check()?;
        }
        let mut attempt = 0;
        loop {
            attempt += 1;
            let result = self.once(method.clone(), path, body.as_ref()).await;
            // Only reads are repeated: a lost reply to a write may still have taken effect.
            let Err((error, wait)) = result else {
                return result.map_err(|(e, _)| e);
            };
            let wait = wait.unwrap_or(1 << attempt);
            if method != Method::GET || !error.retryable || attempt >= 3 || wait > MAX_WAIT {
                if let Some(c) = &self.cooldown {
                    c.note(&error);
                }
                return Err(error);
            }
            tracing::warn!(%error, wait, "retrying");
            tokio::time::sleep(Duration::from_secs(wait)).await;
        }
    }

    /// One question without a second attempt. Every answer counts, also a refusal.
    pub async fn ask(&self, path: &str, accept: &str) -> Result<(u16, Vec<u8>)> {
        let network = |e: reqwest::Error| {
            GmError::new(ErrorCode::Network, "the service did not answer")
                .cause(e.without_url())
                .target(&self.base)
        };
        let url = format!("{}{path}", self.base);
        let request = self.client.get(url).header(header::ACCEPT, accept);
        let mut response = request.send().await.map_err(network)?;
        let mut body = vec![];
        while let Some(chunk) = response.chunk().await.map_err(network)? {
            body.extend_from_slice(&chunk);
            if body.len() > MAX_BODY {
                break;
            }
        }
        Ok((response.status().as_u16(), body))
    }

    /// Streams a file to disk. Follows one redirect, without credentials.
    pub async fn download(&self, path: &str, to: &std::path::Path) -> Result<()> {
        use std::io::Write;
        let url = format!("{}{path}", self.base);
        let network = |e: reqwest::Error| {
            GmError::new(
                if e.is_timeout() {
                    ErrorCode::Timeout
                } else {
                    ErrorCode::Network
                },
                "the download failed",
            )
            .cause(e.without_url())
        };
        let long = Duration::from_secs(3600);
        let mut response = self.client.get(&url).timeout(long).send().await.map_err(network)?;
        if response.status().is_redirection() {
            let location = response
                .headers()
                .get(header::LOCATION)
                .and_then(|l| l.to_str().ok())
                .unwrap_or("");
            let next = response
                .url()
                .join(location)
                .map_err(|_| GmError::new(ErrorCode::ExternalToolFailed, "invalid redirect"))?;
            validate_endpoint(next.as_str())?;
            response = self.client.get(next).timeout(long).send().await.map_err(network)?;
        }
        if !response.status().is_success() {
            return Err(GmError::new(
                ErrorCode::ExternalToolFailed,
                format!("the service answered {}", response.status().as_u16()),
            )
            .target(url));
        }
        let mut file = crate::fsutil::create_private(to)?;
        while let Some(chunk) = response.chunk().await.map_err(network)? {
            file.write_all(&chunk)?;
        }
        file.sync_all()?;
        Ok(())
    }

    async fn once(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> std::result::Result<Reply, (GmError, Option<u64>)> {
        let url = format!("{}{path}", self.base);
        let mut request = self
            .client
            .request(method, &url)
            .header(header::ACCEPT, "application/json");
        request = match &self.auth {
            Auth::None => request,
            Auth::Bearer(t) => request.bearer_auth(t.expose()),
        };
        if let Some(body) = body {
            request = request.json(body);
        }
        let network = |e: reqwest::Error| {
            let code = if e.is_timeout() {
                ErrorCode::Timeout
            } else {
                ErrorCode::Network
            };
            (
                GmError::new(code, "the service could not be reached")
                    .cause(e.without_url())
                    .target(&url)
                    .hint(OUT_OF_REACH),
                None,
            )
        };
        let mut response = request.send().await.map_err(network)?;
        let status = response.status();
        let headers = response.headers().clone();
        let number = |name: &str| -> Option<u64> { headers.get(name)?.to_str().ok()?.trim().parse().ok() };

        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(network)? {
            if bytes.len() + chunk.len() > MAX_BODY {
                return Err((
                    GmError::new(ErrorCode::ExternalToolFailed, "the reply is too large").target(&url),
                    None,
                ));
            }
            bytes.extend_from_slice(&chunk);
        }
        let text = String::from_utf8_lossy(&bytes);
        let json: Option<Value> = serde_json::from_str(&text).ok();

        if status.is_success() {
            if text.trim().is_empty() {
                return Ok(Reply {
                    body: Value::Null,
                    total: None,
                });
            }
            let Some(body) = json else {
                return Err((
                    GmError::new(ErrorCode::ExternalToolFailed, "the service did not answer with JSON")
                        .target(&url)
                        .hint("the service may show a login or bot-check page, or its API has changed"),
                    None,
                ));
            };
            return Ok(Reply {
                body,
                total: number("x-total"),
            });
        }

        let message = json.as_ref().and_then(api_message);
        // A service answers its own refusals with JSON. This page came from the network in front of it.
        let at_the_edge = status == StatusCode::FORBIDDEN && json.is_none() && headers.contains_key("cf-ray");
        let limited = status == StatusCode::TOO_MANY_REQUESTS
            || (status == StatusCode::FORBIDDEN
                && ["x-ratelimit-remaining", "ratelimit-remaining"]
                    .iter()
                    .any(|h| number(h) == Some(0)));
        let (code, hint) = if limited {
            (ErrorCode::RateLimited, "wait for the limit to reset, then retry")
        } else {
            match status.as_u16() {
                401 => (
                    ErrorCode::AuthFailed,
                    "the token is missing, expired or revoked; run `gm auth login <provider>`",
                ),
                403 if at_the_edge => (
                    ErrorCode::Network,
                    "the network in front of the service refused the request before the service saw it, which says nothing about your account; try again later or from another network",
                ),
                407 | 511 => (
                    ErrorCode::Network,
                    "a proxy or the login page of this network stands in between",
                ),
                403 => (
                    ErrorCode::AuthFailed,
                    "the account or token lacks permission for this operation",
                ),
                404 => (
                    ErrorCode::NotFound,
                    "check the name; private repositories also look missing without permission",
                ),
                409 | 422 | 400 => (ErrorCode::Rejected, "the service refused the request"),
                413 => (
                    ErrorCode::LimitExceeded,
                    "the request is larger than the service accepts",
                ),
                300..=399 => (
                    ErrorCode::ExternalToolFailed,
                    "the API moved; check the configured endpoint",
                ),
                500..=599 => (ErrorCode::Network, OUT_OF_REACH),
                _ => (ErrorCode::ExternalToolFailed, "unexpected answer from the service"),
            }
        };
        let mut error = GmError::new(code, format!("the service answered {}", status.as_u16()))
            .target(&url)
            .hint(hint);
        if let Some(m) = message {
            error = error.cause(m);
        }
        // GitHub, GitLab and others name the time of the reset instead of a duration.
        let reset = || {
            ["x-ratelimit-reset", "ratelimit-reset"]
                .iter()
                .find_map(|h| number(h))
                .map(|t| t.saturating_sub(u64::try_from(jiff::Timestamp::now().as_second()).unwrap_or(0)))
                .filter(|_| limited)
        };
        let wait = number("retry-after").or_else(reset);
        if let Some(w) = wait {
            error = error.details(serde_json::json!({ "retry_after_secs": w }));
        }
        Err((error, wait))
    }
}

/// Sends JSON to a program on this computer that listens on a socket in a private directory.
/// Nothing of it can leave the computer, and no other user can read it.
#[cfg(unix)]
pub async fn ask_program(socket: &std::path::Path, path: &str, body: &Value, limit: Duration) -> Result<(u16, Value)> {
    let failed = |e: reqwest::Error| {
        let code = if e.is_timeout() {
            ErrorCode::Timeout
        } else {
            ErrorCode::ExternalToolFailed
        };
        GmError::new(code, "a program on this computer did not answer").cause(e.without_url())
    };
    let client = reqwest::Client::builder()
        .unix_socket(socket)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(limit)
        .build()
        .map_err(failed)?;
    let answer = client
        .post(format!("http://localhost/{path}"))
        .json(body)
        .send()
        .await
        .map_err(failed)?;
    let status = answer.status().as_u16();
    Ok((status, answer.json().await.map_err(failed)?))
}

fn api_message(body: &Value) -> Option<String> {
    ["message", "error", "error_description", "reason"]
        .iter()
        .find_map(|k| match body.get(k)? {
            Value::String(s) => Some(s.chars().take(300).collect()),
            Value::Object(o) => o.get("message")?.as_str().map(|s| s.chars().take(300).collect()),
            other => Some(other.to_string().chars().take(300).collect()),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_service_that_nobody_reached_is_recognised() {
        for text in [
            "fatal: unable to access 'https://x/': The requested URL returned error: 502",
            "fatal: unable to access 'https://x/': Could not resolve host: x",
            "error code: 522",
            "HTTP 503 from https://x",
            "authentication failed: error sending request for url (https://x)",
            "Error [TRANSPORT_FAILURE]: Forge API transport failed: fetch failed",
            "Received HTTP code 407 from proxy after CONNECT",
        ] {
            assert!(out_of_reach(text), "{text}");
        }
        for text in [
            "The requested URL returned error: 401",
            "The requested URL returned error: 403",
            "HTTP 404",
            "status 5",
            "error code: 5000",
            "Authentication failed for 'https://x/'",
        ] {
            assert!(!out_of_reach(text), "{text}");
        }
    }

    #[test]
    fn tokens_only_go_to_https_or_loopback() {
        validate_endpoint("https://example.com/api").unwrap();
        validate_endpoint("http://127.0.0.1:8080").unwrap();
        for bad in [
            "http://example.com",
            "http://localhost.evil.com",
            "ftp://x",
            "https://u:p@x/",
            "nope",
        ] {
            assert!(validate_endpoint(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn segments_cannot_escape_the_path() {
        assert_eq!(segment("../a/b?c#d"), "..%2Fa%2Fb%3Fc%23d");
    }
}
