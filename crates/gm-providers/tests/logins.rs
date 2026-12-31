//! Logins with a token. A store in memory stands in for the credential store of the computer.

use gm_core::config::GlobalConfig;
use gm_core::ctx::Ctx;
use gm_core::error::ErrorCode;
use gm_core::paths::Paths;
use gm_core::provider::LoginOutcome;
use gm_core::secretstore::{MemoryStore, Secret, token_key};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;

/// Names the account of whoever sends the token "good-token-123".
fn service() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for s in listener.incoming() {
            let mut s = s.unwrap();
            let (mut head, mut b) = (vec![], [0; 1]);
            while !head.ends_with(b"\r\n\r\n") && s.read(&mut b).unwrap_or(0) == 1 {
                head.push(b[0]);
            }
            let head = String::from_utf8_lossy(&head).into_owned();
            // The second one is "alice:good-token-123".
            let good = ["Bearer good-token-123", "Basic YWxpY2U6Z29vZC10b2tlbi0xMjM="];
            let (code, body) = if good.iter().any(|g| head.contains(g)) {
                ("200 OK", r#"{"username":"alice"}"#)
            } else {
                ("401 Unauthorized", "{}")
            };
            let _ = write!(
                s,
                "HTTP/1.1 {code}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    url
}

#[tokio::test]
async fn a_token_is_checked_and_then_stored() {
    let url = service();
    let mut seen = 0;
    for p in &gm_providers::registry().0 {
        let d = p.descriptor();
        // `gh` keeps the login of GitHub itself.
        if d.token.is_none() || d.id == "github" {
            continue;
        }
        seen += 1;
        let dir = tempfile::tempdir().unwrap();
        let mut config = GlobalConfig::default();
        let own = config.providers.entry(d.id.into()).or_default();
        own.endpoint = Some(url.clone());
        own.account = Some("alice".into());
        let ctx = Ctx::with_config(Paths::under(dir.path()), config, Arc::new(MemoryStore::default()));
        let stored = || {
            let s = ctx.secrets.get(&token_key(d.id, "alice")).unwrap();
            s.map(|s| s.expose().to_owned())
        };

        assert!(!p.auth_status(&ctx).await.unwrap().authenticated, "{}", d.id);
        let e = p.login(&ctx, None).await.err().unwrap();
        assert_eq!(e.code, ErrorCode::Usage, "{}", d.id);
        let done = p.login(&ctx, Some(Secret::new("good-token-123"))).await.unwrap();
        let LoginOutcome::Done(status) = done else {
            panic!("{} wants a person", d.id)
        };
        assert_eq!(status.account.as_deref(), Some("alice"), "{}", d.id);
        assert_eq!(stored().as_deref(), Some("good-token-123"), "{}", d.id);
        assert!(p.auth_status(&ctx).await.unwrap().authenticated, "{}", d.id);
        let ids = p.identities(&ctx).await.unwrap();
        assert_eq!((ids.len(), ids[0].id.as_str()), (1, "alice"), "{}", d.id);
        // GitFlow has nothing that could check a token.
        if d.id != "gitflow" {
            let e = p.login(&ctx, Some(Secret::new("typing-error-1"))).await.err().unwrap();
            assert_eq!(e.code.exit_code(), 3, "{}", d.id);
            assert!(!format!("{e:?}").contains("typing-error-1"));
            assert_eq!(stored().as_deref(), Some("good-token-123"), "{} lost its token", d.id);
        }
    }
    assert_eq!(seen, 7);
}
