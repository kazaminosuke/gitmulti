//! Child processes. Arguments are always passed as a vector, never through a shell.

use crate::error::{ErrorCode, GmError, Result};
use crate::redact::redact;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

#[derive(Debug, Clone)]
pub struct Cmd {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub cwd: Option<PathBuf>,
    pub env: Vec<(OsString, OsString)>,
    pub env_remove: Vec<OsString>,
    pub stdin: Option<Vec<u8>>,
    pub timeout: Duration,
    /// Upper bound on captured output, so a broken tool cannot exhaust memory.
    pub max_output: usize,
    /// Reads standard output and throws it away.
    pub discard: bool,
    /// The program writes its answer to standard error, so that goes before standard output.
    pub join: bool,
}

#[derive(Debug, Clone)]
pub struct Output {
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    /// Already redacted.
    pub stderr: String,
}

impl Output {
    pub fn ok(&self) -> bool {
        self.code == Some(0)
    }
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }
}

impl Cmd {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: vec![],
            cwd: None,
            env: vec![],
            env_remove: vec![],
            stdin: None,
            timeout: Duration::from_secs(120),
            max_output: 256 << 20,
            discard: false,
            join: false,
        }
    }
    pub fn arg(mut self, a: impl AsRef<OsStr>) -> Self {
        self.args.push(a.as_ref().to_owned());
        self
    }
    pub fn args<I: IntoIterator<Item = S>, S: AsRef<OsStr>>(mut self, a: I) -> Self {
        self.args.extend(a.into_iter().map(|s| s.as_ref().to_owned()));
        self
    }
    pub fn cwd(mut self, p: impl Into<PathBuf>) -> Self {
        self.cwd = Some(p.into());
        self
    }
    pub fn env(mut self, k: impl AsRef<OsStr>, v: impl AsRef<OsStr>) -> Self {
        self.env.push((k.as_ref().to_owned(), v.as_ref().to_owned()));
        self
    }
    pub fn env_remove(mut self, k: impl AsRef<OsStr>) -> Self {
        self.env_remove.push(k.as_ref().to_owned());
        self
    }
    pub fn stdin(mut self, data: impl Into<Vec<u8>>) -> Self {
        self.stdin = Some(data.into());
        self
    }
    pub fn timeout(mut self, t: Duration) -> Self {
        self.timeout = t;
        self
    }

    pub fn max_output(mut self, bytes: usize) -> Self {
        self.max_output = bytes;
        self
    }

    pub fn stdout_to_null(mut self) -> Self {
        self.discard = true;
        self
    }

    /// Puts the unchanged standard error in front of the standard output. For programs that write
    /// their answer there; `stderr` stays redacted.
    pub fn join_stderr(mut self) -> Self {
        self.join = true;
        self
    }

    /// The same command in the window of a terminal program, which gets `before` and then the
    /// whole command line as separate arguments.
    pub fn inside(mut self, terminal: impl Into<PathBuf>, before: &[&str]) -> Self {
        let command = std::iter::once(self.program.into_os_string()).chain(self.args);
        self.args = before.iter().map(OsString::from).chain(command).collect();
        self.program = terminal.into();
        self
    }

    /// Redacted command line for messages and logs.
    pub fn display(&self) -> String {
        let mut parts = vec![
            self.program
                .file_name()
                .unwrap_or(self.program.as_os_str())
                .to_string_lossy()
                .into_owned(),
        ];
        parts.extend(self.args.iter().map(|a| a.to_string_lossy().into_owned()));
        redact(&parts.join(" "))
    }

    pub fn command(&self) -> Command {
        let mut c = Command::new(&self.program);
        // Hooks and helpers inherit the environment and may print it. Git gets a token only
        // through the credential helper.
        for (k, _) in std::env::vars_os() {
            if crate::relay::hidden(&k) {
                c.env_remove(k);
            }
        }
        c.args(&self.args);
        if let Some(d) = &self.cwd {
            c.current_dir(d);
        }
        for k in &self.env_remove {
            c.env_remove(k);
        }
        c.envs(self.env.iter().map(|(k, v)| (k, v)));
        c.kill_on_drop(true);
        c
    }

    fn spawn_error(&self, e: std::io::Error) -> GmError {
        let name = self.program.display().to_string();
        // The system reports a missing working directory in the same way.
        if let Some(dir) = self.cwd.as_ref().filter(|d| !d.is_dir()) {
            return GmError::new(ErrorCode::NotFound, format!("there is no directory {}", dir.display()));
        }
        if e.kind() == std::io::ErrorKind::NotFound {
            GmError::new(ErrorCode::DependencyMissing, format!("{name} was not found"))
                .hint("run `gm doctor` to see what is installed and how to install it")
        } else {
            GmError::new(ErrorCode::Internal, format!("cannot start {name}")).cause(e)
        }
    }

    /// Runs the command and captures its output. A non-zero exit is not an error here.
    pub async fn output(self) -> Result<Output> {
        tracing::debug!(command = %self.display(), "run");
        let mut c = self.command();
        c.stdin(if self.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
        let mut child = c.spawn().map_err(|e| self.spawn_error(e))?;
        // Git's own children, such as ssh, would otherwise go on with a transfer that ran out of
        // time or that somebody stopped.
        let mut tree = Tree(child.id());
        let mut stdin = child.stdin.take();
        let mut stdout = child.stdout.take().expect("piped");
        let mut stderr = child.stderr.take().expect("piped");
        let limit = self.max_output as u64;
        let input = self.stdin.clone();
        let work = async {
            let feed = async {
                if let (Some(mut pipe), Some(data)) = (stdin.take(), input) {
                    // A child may exit before reading everything; its exit code tells why.
                    let _ = pipe.write_all(&data).await;
                    let _ = pipe.shutdown().await;
                }
            };
            let (mut out, mut errs) = (Vec::new(), Vec::new());
            let contents = async {
                if self.discard {
                    tokio::io::copy(&mut stdout, &mut tokio::io::sink()).await
                } else {
                    let mut limited = (&mut stdout).take(limit + 1);
                    limited.read_to_end(&mut out).await.map(|n| n as u64)
                }
            };
            let messages = async {
                (&mut stderr).take(4 << 20).read_to_end(&mut errs).await?;
                // The rest is dropped, but it must be read, or the child would wait forever.
                tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await
            };
            let ((), a, b) = tokio::join!(feed, contents, messages);
            a?;
            b?;
            if out.len() as u64 > limit {
                return Err(GmError::new(
                    ErrorCode::ExternalToolFailed,
                    format!("{} produced too much output", self.display()),
                ));
            }
            let status = child.wait().await?;
            // What the program left running on purpose, such as a credential cache, may stay.
            tree.0 = None;
            Ok::<_, GmError>((status.code(), out, errs))
        };
        match tokio::time::timeout(self.timeout, work).await {
            Ok(result) => {
                let (code, mut stdout, errs) = result?;
                if self.join {
                    stdout = [errs.as_slice(), &stdout].concat();
                }
                let stderr = redact(String::from_utf8_lossy(&errs).trim());
                tracing::debug!(command = %self.display(), ?code, "done");
                Ok(Output { code, stdout, stderr })
            }
            Err(_) => Err(GmError::new(
                ErrorCode::Timeout,
                format!("{} did not finish in {}s", self.display(), self.timeout.as_secs()),
            )
            .hint("raise network.timeout_secs, or check the service and the connection")),
        }
    }

    /// Runs with the terminal attached. Used for editors and official login flows.
    pub async fn interactive(self) -> Result<i32> {
        tracing::debug!(command = %self.display(), "run interactively");
        let mut child = self.command().spawn().map_err(|e| self.spawn_error(e))?;
        // The terminal also sends Ctrl-C to the child, which decides what it means. An editor
        // that `git commit` started would otherwise lose its terminal.
        let status = loop {
            tokio::select! {
                status = child.wait() => break status?,
                _ = tokio::signal::ctrl_c() => {}
            }
        };
        Ok(status.code().unwrap_or(128))
    }
}

/// Ends the process and its children when the future that waits for them is dropped.
struct Tree(Option<u32>);

impl Drop for Tree {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            kill_tree(pid);
        }
    }
}

/// Ends a process and everything it started, parents first.
#[cfg(unix)]
fn kill_tree(root: u32) {
    use rustix::process::{Pid, Signal, kill_process};
    let parents = process_parents();
    let mut all = vec![root];
    let mut i = 0;
    while i < all.len() {
        let parent = all[i];
        all.extend(parents.iter().filter(|(_, p)| *p == parent).map(|(c, _)| *c));
        i += 1;
    }
    for pid in all {
        if let Some(pid) = i32::try_from(pid).ok().and_then(Pid::from_raw) {
            let _ = kill_process(pid, Signal::KILL);
        }
    }
}
#[cfg(not(unix))]
fn kill_tree(_: u32) {}

/// `(process, parent)` for every process that is visible.
#[cfg(unix)]
fn process_parents() -> Vec<(u32, u32)> {
    let Ok(out) = std::process::Command::new("ps")
        .args(["-A", "-o", "pid=,ppid="])
        .output()
    else {
        return vec![];
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let mut n = l.split_whitespace().map(|n| n.parse().ok());
            Some((n.next()??, n.next()??))
        })
        .collect()
}

/// Finds an executable on PATH. Skips relative PATH entries, which would let a
/// repository supply its own "git".
pub fn which(name: &str) -> Option<PathBuf> {
    if name.is_empty() || name.contains(['/', '\\']) {
        return None;
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .filter(|d| d.is_absolute())
        .flat_map(|d| candidates(&d, name))
        .find(|p| is_executable(p))
}

fn candidates(dir: &Path, name: &str) -> Vec<PathBuf> {
    if cfg!(windows) {
        ["exe", "cmd", "bat"]
            .iter()
            .map(|e| dir.join(format!("{name}.{e}")))
            .collect()
    } else {
        vec![dir.join(name)]
    }
}

fn is_executable(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        p.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    p.is_file()
}

pub fn require(name: &str, install: &str) -> Result<PathBuf> {
    which(name).ok_or_else(|| {
        GmError::new(ErrorCode::DependencyMissing, format!("`{name}` is not installed"))
            .hint(format!("install it: {install}"))
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn arguments_are_not_interpreted_by_a_shell() {
        let dir = tempfile::tempdir().unwrap();
        let evil = "$(touch pwned); `touch pwned` | touch pwned";
        let out = Cmd::new("printf")
            .arg("%s")
            .arg(evil)
            .cwd(dir.path())
            .output()
            .await
            .unwrap();
        assert_eq!(out.text(), evil);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn timeout_and_missing_program_have_codes() {
        let slow = Cmd::new("sleep").arg("5").timeout(Duration::from_millis(50));
        assert_eq!(slow.output().await.unwrap_err().code, ErrorCode::Timeout);
        let missing = Cmd::new("/nonexistent/tool").output().await.unwrap_err();
        assert_eq!(missing.code, ErrorCode::DependencyMissing);
    }

    #[tokio::test]
    async fn a_timeout_also_ends_grandchildren() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("late");
        let script = format!("(sleep 1; echo x > '{}') & wait", file.display());
        let slow = Cmd::new("sh").args(["-c", &script]).timeout(Duration::from_millis(200));
        assert_eq!(slow.output().await.unwrap_err().code, ErrorCode::Timeout);
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert!(!file.exists());
    }

    #[tokio::test]
    async fn a_dropped_command_also_ends_grandchildren() {
        let dir = tempfile::tempdir().unwrap();
        let (started, late) = (dir.path().join("started"), dir.path().join("late"));
        let script = format!(
            "(echo x > '{}'; sleep 1; echo x > '{}') & wait",
            started.display(),
            late.display()
        );
        let running = tokio::spawn(Cmd::new("sh").args(["-c", &script]).output());
        while !started.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        running.abort();
        assert!(running.await.unwrap_err().is_cancelled());
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert!(!late.exists());
    }

    #[tokio::test]
    async fn very_long_messages_do_not_block() {
        let out = Cmd::new("sh")
            .args(["-c", "head -c 6000000 /dev/zero | tr '\\0' x >&2; echo done"])
            .timeout(Duration::from_secs(20))
            .output()
            .await
            .unwrap();
        assert_eq!(out.text().trim(), "done");
    }

    #[tokio::test]
    async fn stderr_is_redacted() {
        let out = Cmd::new("sh")
            .args(["-c", "echo https://u:topsecret@h/x >&2; exit 3"])
            .output()
            .await
            .unwrap();
        assert_eq!(out.code, Some(3));
        assert!(!out.stderr.contains("topsecret"));
    }
}
