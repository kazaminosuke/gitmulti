//! Tokens from environment variables, without passing the variables on.
//!
//! gm removes `GM_*_TOKEN` from the environment of every program it starts, because Git hands
//! its environment to hooks. The credential helper is a grandchild of gm, so it asks the first
//! gm process through a socket that only the user can reach.

use crate::error::Result;
use crate::secretstore::Secret;
use std::ffi::OsStr;

/// Address of the socket and the providers it knows: `<path>|<id>,<id>`.
pub const ENV: &str = "GM_TOKEN_RELAY";

/// Whether a variable must not reach child processes.
pub fn hidden(name: &OsStr) -> bool {
    // Without sockets the helper can only read the variable itself.
    cfg!(unix)
        && name
            .to_str()
            .is_some_and(|n| n.starts_with("GM_") && n.ends_with("_TOKEN"))
}

/// Whether the parent process has a token for this provider.
pub fn offers(provider: &str) -> bool {
    std::env::var(ENV)
        .ok()
        .and_then(|v| v.rsplit_once('|').map(|(_, ids)| ids.split(',').any(|i| i == provider)))
        .unwrap_or(false)
}

#[derive(Debug)]
pub struct Relay {
    address: String,
    /// Deleted together with the socket.
    _dir: tempfile::TempDir,
}

impl Relay {
    pub fn address(&self) -> String {
        self.address.clone()
    }

    /// Answers until the process ends. Needs a running tokio runtime.
    #[cfg(unix)]
    pub fn serve(tokens: Vec<(String, Secret)>) -> Result<Option<Self>> {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        if tokens.is_empty() {
            return Ok(None);
        }
        // A socket path has a small limit, so it does not go below the state directory.
        let places = std::env::var_os("XDG_RUNTIME_DIR")
            .map(std::path::PathBuf::from)
            .into_iter()
            .chain([std::env::temp_dir(), "/tmp".into()])
            .filter(|d| d.is_absolute());
        let mut bound = Err(std::io::Error::from(std::io::ErrorKind::NotFound));
        for base in places {
            // Only the user can enter a directory that tempfile creates.
            bound = tempfile::Builder::new().prefix("gm-").tempdir_in(base).and_then(|dir| {
                let path = dir.path().join("s");
                Ok((tokio::net::UnixListener::bind(&path)?, path, dir))
            });
            if bound.is_ok() {
                break;
            }
        }
        let (listener, path, dir) = bound?;
        let ids: Vec<&str> = tokens.iter().map(|(id, _)| id.as_str()).collect();
        let address = format!("{}|{}", path.display(), ids.join(","));
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut line = String::new();
                if BufReader::new(&mut stream).read_line(&mut line).await.is_ok()
                    && let Some((_, token)) = tokens.iter().find(|(id, _)| id == line.trim())
                {
                    let _ = stream.write_all(token.expose().as_bytes()).await;
                }
            }
        });
        Ok(Some(Self { address, _dir: dir }))
    }
    #[cfg(not(unix))]
    pub fn serve(_: Vec<(String, Secret)>) -> Result<Option<Self>> {
        Ok(None)
    }
}

/// Asks the gm process that started the current chain of programs.
#[cfg(unix)]
pub fn ask(provider: &str) -> Option<Secret> {
    use std::io::{Read, Write};
    if !offers(provider) {
        return None;
    }
    let value = std::env::var(ENV).ok()?;
    let mut stream = std::os::unix::net::UnixStream::connect(value.rsplit_once('|')?.0).ok()?;
    let limit = Some(std::time::Duration::from_secs(5));
    stream.set_read_timeout(limit).ok()?;
    stream.set_write_timeout(limit).ok()?;
    writeln!(stream, "{provider}").ok()?;
    let mut token = String::new();
    stream.take(64 << 10).read_to_string(&mut token).ok()?;
    (!token.trim().is_empty()).then(|| Secret::new(token))
}
#[cfg(not(unix))]
pub fn ask(_: &str) -> Option<Secret> {
    None
}
