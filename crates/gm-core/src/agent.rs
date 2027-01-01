//! The SSH agent that the command, the window and their tools share.
//!
//! A terminal often has an agent of its own, which a program from a launcher never hears of. gm
//! therefore looks where agents usually are, and uses one that exists. Only if there is none, and a
//! key has to be unlocked, it starts one in a fixed place. So there is never more than one from gm.

use crate::error::{ErrorCode, GmError, Result};
use crate::exec::{Cmd, require};
use crate::fsutil::{Lock, private_dir, write_atomic};
use crate::paths::Paths;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const ENV: &str = "SSH_AUTH_SOCK";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// Named by the environment of this program.
    Environment,
    /// Found where an agent usually is, or where the command saw one before.
    Found,
    /// Started by gm.
    Own,
}

#[derive(Debug, Clone)]
pub struct Agent {
    pub socket: PathBuf,
    pub origin: Origin,
    /// The public keys that it can use, in the binary form of SSH.
    pub keys: Vec<Vec<u8>>,
}

impl Agent {
    /// Whether it has the key of a `.pub` file.
    pub fn has(&self, public: &str) -> bool {
        use base64::Engine as _;
        let blob = public
            .split_whitespace()
            .nth(1)
            .and_then(|b| base64::engine::general_purpose::STANDARD.decode(b).ok());
        blob.is_some_and(|b| self.keys.contains(&b))
    }
}

/// Asks an agent for its public keys. `None`: nobody answers there.
#[cfg(unix)]
fn ask(socket: &Path) -> Option<Vec<Vec<u8>>> {
    use std::io::{Read, Write};
    let mut s = std::os::unix::net::UnixStream::connect(socket).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    s.set_write_timeout(Some(Duration::from_secs(2))).ok()?;
    // SSH_AGENTC_REQUEST_IDENTITIES, in draft-ietf-sshm-ssh-agent.
    s.write_all(&[0, 0, 0, 1, 11]).ok()?;
    let mut len = [0; 4];
    s.read_exact(&mut len).ok()?;
    let len = u32::from_be_bytes(len);
    if len > 1 << 20 {
        return None;
    }
    let mut answer = vec![0; len as usize];
    s.read_exact(&mut answer).ok()?;
    parse_keys(&answer)
}
#[cfg(not(unix))]
fn ask(_: &Path) -> Option<Vec<Vec<u8>>> {
    None
}

/// Reads SSH_AGENT_IDENTITIES_ANSWER.
fn parse_keys(answer: &[u8]) -> Option<Vec<Vec<u8>>> {
    fn text<'a>(rest: &mut &'a [u8]) -> Option<&'a [u8]> {
        let (len, more) = rest.split_first_chunk::<4>()?;
        let len = u32::from_be_bytes(*len) as usize;
        let found = more.get(..len)?;
        *rest = &more[len..];
        Some(found)
    }
    let (12, rest) = answer.split_first().map(|(k, r)| (*k, r))? else {
        return None;
    };
    let (count, mut rest) = rest.split_first_chunk::<4>()?;
    let mut keys = vec![];
    for _ in 0..u32::from_be_bytes(*count) {
        keys.push(text(&mut rest)?.to_vec());
        text(&mut rest)?;
    }
    Some(keys)
}

/// Whether the socket belongs to this user. Anyone could put one into a shared directory.
#[cfg(unix)]
fn is_ours(socket: &Path) -> bool {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    let me = rustix::process::getuid().as_raw();
    let owned = |p: &Path| p.symlink_metadata().is_ok_and(|m| m.uid() == me);
    socket.symlink_metadata().is_ok_and(|m| m.file_type().is_socket())
        && owned(socket)
        && socket.parent().is_some_and(owned)
}
#[cfg(not(unix))]
fn is_ours(_: &Path) -> bool {
    false
}

fn absolute(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute())
}

/// The socket of the agent that gm starts.
fn own_socket(paths: &Paths) -> PathBuf {
    match absolute("XDG_RUNTIME_DIR") {
        Some(run) => run.join("gmulti").join("ssh-agent"),
        None => paths.state.join("agent").join("ssh-agent"),
    }
}

/// Where the command last saw an agent that the environment named.
fn record(paths: &Paths) -> PathBuf {
    paths.state.join("ssh-agent")
}

/// Sockets in a directory, newest first.
fn sockets_in(dir: &Path) -> Vec<PathBuf> {
    let mut all: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    all.sort_by(|a, b| b.cmp(a));
    all.into_iter().map(|(_, p)| p).take(16).collect()
}

fn usual_places(paths: &Paths) -> Vec<PathBuf> {
    let mut all = vec![];
    if let Ok(seen) = std::fs::read_to_string(record(paths)) {
        all.push(PathBuf::from(seen));
    }
    if let Some(run) = absolute("XDG_RUNTIME_DIR") {
        // The units of OpenSSH in Arch Linux and Debian, and the agents of GNOME.
        for name in ["ssh-agent.socket", "openssh_agent", "gcr/ssh", "keyring/ssh"] {
            all.push(run.join(name));
        }
    }
    if let Some(home) = std::env::home_dir().filter(|h| h.is_absolute()) {
        // `ssh-agent` without `-a` since OpenSSH 10.1.
        all.extend(sockets_in(&home.join(".ssh").join("agent")));
    }
    all
}

/// The agent to use, or `None` when no agent runs.
pub fn find(paths: &Paths) -> Option<Agent> {
    if let Some(socket) = absolute(ENV)
        && let Some(keys) = ask(&socket)
    {
        let origin = if socket == own_socket(paths) {
            Origin::Own
        } else {
            Origin::Environment
        };
        // The window has no such variable, but then finds the same agent.
        let text = socket.to_string_lossy();
        if origin == Origin::Environment && std::fs::read_to_string(record(paths)).ok().as_deref() != Some(&*text) {
            let _ = write_atomic(&record(paths), text.as_bytes());
        }
        return Some(Agent { socket, origin, keys });
    }
    let mut empty = None;
    let places = usual_places(paths).into_iter().map(|p| (p, Origin::Found));
    for (socket, origin) in places.chain([(own_socket(paths), Origin::Own)]) {
        if !is_ours(&socket) {
            continue;
        }
        let Some(keys) = ask(&socket) else { continue };
        let found = Agent { socket, origin, keys };
        // One with keys is the one that somebody uses.
        if !found.keys.is_empty() {
            return Some(found);
        }
        empty.get_or_insert(found);
    }
    empty
}

/// The agent to unlock a key in. Starts one if there is none.
pub async fn ensure(paths: &Paths) -> Result<Agent> {
    if let Some(a) = find(paths) {
        return Ok(a);
    }
    let program = require("ssh-agent", "pacman -S openssh (or your system's package manager)")?;
    let socket = own_socket(paths);
    let dir = socket.parent().expect("the socket is in a directory");
    private_dir(dir)?;
    let _lock = Lock::wait(&dir.join("start.lock"), "the SSH agent")?;
    // Another gm may have been faster.
    if let Some(a) = find(paths) {
        return Ok(a);
    }
    if is_ours(&socket) {
        // Nobody answered there, and `ssh-agent` does not replace what a dead one left.
        std::fs::remove_file(&socket)?;
    }
    let out = Cmd::new(program)
        .arg("-a")
        .arg(&socket)
        .env_remove(ENV)
        .timeout(Duration::from_secs(10))
        .output()
        .await?;
    match ask(&socket) {
        Some(keys) => Ok(Agent {
            socket,
            origin: Origin::Own,
            keys,
        }),
        None => Err(GmError::new(ErrorCode::ExternalToolFailed, "`ssh-agent` did not start").cause(out.stderr)),
    }
}

/// The same agent with the keys that it has now.
pub fn refresh(agent: Agent) -> Agent {
    Agent {
        keys: ask(&agent.socket).unwrap_or_default(),
        ..agent
    }
}

/// The variable that the other programs need, when they would not find the agent themselves.
pub fn variable(agent: &Agent) -> Option<(String, String)> {
    (agent.origin != Origin::Environment).then(|| (ENV.into(), agent.socket.to_string_lossy().into_owned()))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn keys_are_read_from_the_answer() {
        let mut a = vec![12, 0, 0, 0, 2];
        for (key, name) in [(&b"one"[..], &b"first"[..]), (b"two", b"")] {
            for part in [key, name] {
                a.extend(u32::try_from(part.len()).unwrap().to_be_bytes());
                a.extend(part);
            }
        }
        assert_eq!(parse_keys(&a).unwrap(), [b"one".to_vec(), b"two".to_vec()]);
        assert_eq!(parse_keys(&[12, 0, 0, 0, 0]).unwrap(), Vec::<Vec<u8>>::new());
        // A failure, a cut answer and an impossible length.
        for bad in [&[5][..], &a[..a.len() - 2], &[12, 0, 0, 0, 1, 255, 255, 255, 255], &[]] {
            assert_eq!(parse_keys(bad), None);
        }
    }

    #[test]
    fn a_public_key_is_recognised() {
        let agent = Agent {
            socket: "/x".into(),
            origin: Origin::Own,
            keys: vec![b"one".to_vec()],
        };
        assert!(agent.has("ssh-ed25519 b25l comment"));
        assert!(!agent.has("ssh-ed25519 dHdv"));
        assert!(!agent.has(""));
    }

    #[test]
    fn a_socket_of_somebody_else_or_a_file_is_not_used() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("file");
        std::fs::write(&file, "").unwrap();
        assert!(!is_ours(&file));
        assert!(!is_ours(&dir.path().join("missing")));
        let socket = dir.path().join("s");
        let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        assert!(is_ours(&socket));
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&socket, &link).unwrap();
        assert!(!is_ours(&link));
    }
}
