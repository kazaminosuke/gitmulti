//! An isolated home, fake external tools and local bare repositories.
//! Nothing here can reach the user's configuration, credentials or network services.
#![allow(dead_code)]

pub mod world;

use serde_json::Value;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};

pub struct Run {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl Run {
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.stdout)
            .unwrap_or_else(|e| panic!("not one JSON document ({e}): {}\n{}", self.stdout, self.stderr))
    }
    #[track_caller]
    pub fn ok(self) -> Value {
        let v = self.json();
        assert_eq!(self.code, 0, "{v:#}\n{}", self.stderr);
        assert_eq!(v["ok"], true);
        v
    }
    /// Checks the exit code and the stable error code together.
    #[track_caller]
    pub fn fails(self, exit: i32, code: &str) -> Value {
        let v = self.json();
        assert_eq!(
            (self.code, v["error"]["code"].as_str()),
            (exit, Some(code)),
            "{v:#}\n{}",
            self.stderr
        );
        assert_eq!(v["ok"], false);
        v
    }
}

pub struct Sandbox {
    pub dir: tempfile::TempDir,
    pub env: Vec<(String, String)>,
}

impl From<Output> for Run {
    fn from(o: Output) -> Self {
        Self {
            code: o.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
        }
    }
}

/// Imitates the gitleaks 8 options and report that gm uses.
const FAKE_GITLEAKS: &str = r#"#!/bin/sh
if [ "$1" = version ]; then echo 8.30.1; exit 0; fi
code=1
for a in "$@"; do
  case "$a" in --exit-code=*) code=${a#*=};; esac
  [ "$prev" = --report-path ] && report=$a
  prev=$a; dir=$a
done
found=$(grep -rnoE 'ghp_[0-9A-Za-z]{36}' "$dir" | sed -E 's/^(.*):([0-9]+):.*$/{"RuleID":"github-pat","File":"\1","StartLine":\2,"Secret":"REDACTED"}/' | paste -sd, -)
echo "[$found]" > "$report"
[ -z "$found" ] || exit "$code"
"#;

/// Imitates the rclone commands that gm uses, on a local directory.
pub const FAKE_RCLONE: &str = r#"#!/bin/sh
root=$HOME/rclone
path() { echo "$root/$(echo "$1" | sed 's/:/\//')"; }
[ -e "$HOME/rclone-offline" ] && { echo 'Failed: dial tcp: lookup storage.invalid: no such host' >&2; exit 1; }
case "$1" in
  version) echo 'rclone v1.76.1';;
  listremotes) echo '[{"name":"enc","type":"crypt"},{"name":"plain","type":"s3"}]';;
  cat) f=$(path "$2"); [ -e "$f" ] || { echo 'directory not found' >&2; exit 3; }; cat "$f";;
  rcat) f=$(path "$2"); mkdir -p "$(dirname "$f")"; cat > "$f";;
  copyto) [ "$2" = --immutable ] && shift; a=$2; b=$3
    case "$a" in /*) ;; *) a=$(path "$a");; esac
    case "$b" in /*) ;; *) b=$(path "$b"); mkdir -p "$(dirname "$b")";; esac
    cp "$a" "$b";;
  deletefile) rm "$(path "$2")";;
  lsjson) d=$(path "$4"); [ -d "$d" ] || { echo 'directory not found' >&2; exit 3; }
    sep='['; for f in "$d"/*; do [ -f "$f" ] || continue
      printf '%s{"Name":"%s","Size":%s}' "$sep" "$(basename "$f")" "$(stat -c %s "$f")"; sep=,
    done; [ "$sep" = , ] || printf '['; echo ']';;
  *) echo "unexpected: $*" >&2; exit 9;;
esac
"#;

/// Imitates how the real rclone sets up storage.
pub const FAKE_RCLONE_SETUP: &str = include_str!("rclone.py");

/// Imitates the git-lfs commands that gm uses, for directories instead of servers.
const FAKE_GIT_LFS: &str = r#"#!/bin/sh
store=$(git rev-parse --path-format=absolute --git-common-dir)/lfs/objects
url=$(git config --get lfs.url) || {
  r=$(git config --get remote.lfsdefault || echo origin); url=$(git config --get "remote.$r.url"); }
far=${url#file://}/lfs/objects
at() { echo "$(echo "$1" | cut -c1-2)/$(echo "$1" | cut -c3-4)/$1"; }
put() { mkdir -p "$(dirname "$2")" && cp "$1" "$2"; }
case "$1" in
  push) while read -r oid; do p=$(at "$oid"); [ -e "$store/$p" ] && put "$store/$p" "$far/$p" || exit 2; done;;
  smudge) p=$(at "$(sed -n 's/^oid sha256://p')")
    [ -e "$store/$p" ] || { [ -e "$far/$p" ] && put "$far/$p" "$store/$p"; } || exit 2
    cat "$store/$p";;
  checkout) ;;
  *) echo "unexpected: $*" >&2; exit 9;;
esac
"#;

/// Ends the SSH agents that gm started in a sandbox.
pub struct NoAgentLeft(String);

impl Drop for NoAgentLeft {
    fn drop(&mut self) {
        // The path of the sandbox is in their command line, and in no other process.
        let _ = Command::new("pkill").args(["-f", &self.0]).status();
    }
}

impl Sandbox {
    /// A runtime directory, as a session has one. gm starts an SSH agent there when it needs one.
    pub fn with_session(&mut self) -> NoAgentLeft {
        let run = self.path("run");
        fs::create_dir(&run).unwrap();
        fs::set_permissions(&run, fs::Permissions::from_mode(0o700)).unwrap();
        self.env
            .push(("XDG_RUNTIME_DIR".into(), run.to_string_lossy().into_owned()));
        NoAgentLeft(format!("ssh-agent -a {}", run.display()))
    }

    /// Puts git-lfs on the PATH and commits a file as `git lfs track` would do it.
    pub fn commit_lfs(&self, file: &str, content: &[u8]) -> String {
        use sha2::Digest;
        self.tool("git-lfs", FAKE_GIT_LFS);
        let oid = hex::encode(sha2::Sha256::digest(content));
        let p = self
            .work()
            .join(".git/lfs/objects")
            .join(&oid[..2])
            .join(&oid[2..4])
            .join(&oid);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, content).unwrap();
        fs::write(self.work().join(".gitattributes"), "*.bin filter=lfs -text\n").unwrap();
        self.commit(
            file,
            &format!(
                "version https://git-lfs.github.com/spec/v1\noid sha256:{oid}\nsize {}\n",
                content.len()
            ),
        );
        oid
    }
    /// A file of the LFS store of a bare repository.
    pub fn lfs_path(bare: &str, oid: &str) -> PathBuf {
        Path::new(bare)
            .join("lfs/objects")
            .join(&oid[..2])
            .join(&oid[2..4])
            .join(oid)
    }

    pub fn new() -> Self {
        let dir = tempfile::Builder::new()
            .prefix("gm-")
            .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
            .unwrap();
        let root = dir.path();
        for d in ["home", "bin", "work"] {
            fs::create_dir(root.join(d)).unwrap();
        }
        fs::write(
            root.join("home/.gitconfig"),
            "[user]\n\tname = Test\n\temail = test@example.invalid\n[init]\n\tdefaultBranch = main\n",
        )
        .unwrap();
        let s = Self { dir, env: vec![] };
        s.tool("gitleaks", FAKE_GITLEAKS);
        s.tool("rclone", FAKE_RCLONE);
        // The real gh must never run in a test.
        s.tool("gh", "#!/bin/sh\necho '{\"hosts\":{}}'\n");
        s
    }

    pub fn root(&self) -> &Path {
        self.dir.path()
    }
    pub fn path(&self, p: &str) -> PathBuf {
        self.root().join(p)
    }
    pub fn work(&self) -> PathBuf {
        self.path("work")
    }

    pub fn tool(&self, name: &str, script: &str) {
        // Real tools can replace the fakes for the two that support it.
        if let Ok(real) = std::env::var("GM_TEST_REAL_TOOLS")
            && [FAKE_GITLEAKS, FAKE_GIT_LFS].contains(&script)
            && Path::new(&real).join(name).exists()
        {
            let _ = std::os::unix::fs::symlink(Path::new(&real).join(name), self.path("bin").join(name));
            return;
        }
        let p = self.path("bin").join(name);
        let _ = fs::remove_file(&p);
        fs::write(&p, script).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    }
    pub fn remove_tool(&self, name: &str) {
        fs::remove_file(self.path("bin").join(name)).unwrap();
    }

    pub fn command(&self, program: &str, cwd: &Path) -> Command {
        let mut c = Command::new(program);
        c.env_clear()
            .env("PATH", format!("{}:{}", self.path("bin").display(), system().display()))
            .env("HOME", self.path("home"))
            .env("XDG_CONFIG_HOME", self.path("home/.config"))
            .env("XDG_STATE_HOME", self.path("home/.local/state"))
            .env("XDG_DATA_HOME", self.path("home/.local/share"))
            .env("XDG_CACHE_HOME", self.path("home/.cache"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            // The sandbox lies inside gm's own repository, which must not be found.
            .env("GIT_CEILING_DIRECTORIES", self.root())
            // Without a session bus there is no way to the real credential store.
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
            // Nothing listens there, so an address of a real service leads nowhere.
            .env("http_proxy", "http://127.0.0.1:9")
            .env("https_proxy", "http://127.0.0.1:9")
            .env("ALL_PROXY", "http://127.0.0.1:9")
            .env("no_proxy", "127.0.0.1,localhost")
            .env("LANG", "C.UTF-8")
            .current_dir(cwd)
            .stdin(Stdio::null());
        for (k, v) in &self.env {
            c.env(k, v);
        }
        c
    }

    pub fn gm_at(&self, cwd: &Path, args: &[&str]) -> Run {
        self.command(env!("CARGO_BIN_EXE_gm"), cwd)
            .arg("--json")
            .args(args)
            .output()
            .unwrap()
            .into()
    }
    pub fn gm(&self, args: &[&str]) -> Run {
        self.gm_at(&self.work(), args)
    }
    pub fn text(&self, args: &[&str]) -> Run {
        self.command(env!("CARGO_BIN_EXE_gm"), &self.work())
            .args(args)
            .output()
            .unwrap()
            .into()
    }
    pub fn gm_stdin(&self, args: &[&str], input: &str) -> Run {
        let mut child = self
            .command(env!("CARGO_BIN_EXE_gm"), &self.work())
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
        child.wait_with_output().unwrap().into()
    }

    #[track_caller]
    pub fn git_at(&self, cwd: &Path, args: &[&str]) -> String {
        let r: Run = self.command("git", cwd).args(args).output().unwrap().into();
        assert_eq!(r.code, 0, "git {args:?}: {}", r.stderr);
        r.stdout.trim_end().to_owned()
    }
    #[track_caller]
    pub fn git(&self, args: &[&str]) -> String {
        self.git_at(&self.work(), args)
    }

    pub fn head(&self) -> String {
        self.git(&["rev-parse", "HEAD"])
    }

    pub fn commit(&self, file: &str, content: &str) -> String {
        let p = self.work().join(file);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, content).unwrap();
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", &format!("change {file}")]);
        self.git(&["rev-parse", "HEAD"])
    }

    pub fn bare(&self, name: &str) -> String {
        let p = self.path(name);
        self.git_at(self.root(), &["init", "-q", "--bare", &p.to_string_lossy()]);
        p.to_string_lossy().into_owned()
    }
    /// Refs of a bare repository as `name -> commit`.
    pub fn refs(&self, bare: &str) -> std::collections::BTreeMap<String, String> {
        self.git_at(Path::new(bare), &["for-each-ref", "--format=%(refname) %(objectname)"])
            .lines()
            .map(|l| l.split_once(' ').map(|(a, b)| (a.to_owned(), b.to_owned())).unwrap())
            .collect()
    }

    /// A work repository with one pushed commit and the primary remote `origin`.
    pub fn with_origin() -> (Self, String) {
        let s = Self::new();
        let origin = s.bare("origin.git");
        s.git(&["init", "-q"]);
        s.git(&["remote", "add", "origin", &origin]);
        s.commit("a.txt", "one\n");
        s.gm(&["push", "-u", "origin", "main"]).ok();
        (s, origin)
    }

    pub fn hook(&self, bare: &str, name: &str, script: &str) {
        let p = Path::new(bare).join("hooks").join(name);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, script).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Configures a backup key whose private half lies in a file. Returns the file.
    pub fn backup_key(&self) -> PathBuf {
        use age::secrecy::ExposeSecret;
        let id = age::pq::Identity::generate();
        let file = self.path("home/key.txt");
        fs::write(&file, id.to_string().expose_secret()).unwrap();
        self.gm(&[
            "config",
            "set",
            "--global",
            "backup.recipients",
            &id.to_public().to_string(),
        ])
        .ok();
        file
    }

    /// Fails if the text is in any file that gm wrote outside the work tree and Git objects.
    pub fn assert_not_stored(&self, needle: &str) {
        fn walk(dir: &Path, needle: &[u8]) {
            for e in fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, needle);
                } else if let Ok(data) = fs::read(&p) {
                    assert!(
                        !data.windows(needle.len()).any(|w| w == needle),
                        "found the secret in {}",
                        p.display()
                    );
                }
            }
        }
        for d in [".config", ".local", ".cache"] {
            let p = self.path("home").join(d);
            if p.exists() {
                walk(&p, needle.as_bytes());
            }
        }
        let own = self.work().join(".git/gm");
        if own.exists() {
            walk(&own, needle.as_bytes());
        }
    }
}

/// Never a real token: assembled here so that scanners do not flag this file.
/// Programs that would act for the real user. Some start a service that stays after the test.
pub const OFFICIAL: &[&str] = &[
    "betterleaks",
    "freenet",
    "freenet-git",
    "gh",
    "git-remote-freenet",
    "git-remote-htree",
    "git-remote-keybase",
    "git-remote-nostr",
    "git-remote-rad",
    "git-remote-twigpine",
    "gitleaks",
    "htree",
    "keybase",
    "ngit",
    "rad",
    "radicle-node",
    "rclone",
    "sf",
    "tangled",
    "twigpine",
];

/// `/usr/bin` without them. Tests of other programs and of the next run share the directory.
pub fn system() -> &'static Path {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let changed = fs::metadata("/usr/bin").unwrap().modified().unwrap();
        let stamp = changed.duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let base = Path::new(env!("CARGO_TARGET_TMPDIR"));
        let dir = base.join(format!("usr-bin-{stamp}-{}", OFFICIAL.len()));
        if !dir.exists() {
            let new = tempfile::Builder::new()
                .prefix("usr-bin-new-")
                .tempdir_in(base)
                .unwrap();
            for f in fs::read_dir("/usr/bin").unwrap().flatten() {
                if !OFFICIAL.iter().any(|o| f.file_name() == *o) {
                    std::os::unix::fs::symlink(f.path(), new.path().join(f.file_name())).unwrap();
                }
            }
            // Another test program may have been faster, and its directory is as good.
            let new = new.keep();
            if fs::rename(&new, &dir).is_err() {
                fs::remove_dir_all(&new).unwrap();
            }
        }
        dir
    })
}

pub fn fake_token() -> String {
    format!("ghp_{}", "aB3dE5fG7hI9jK1mN3pQ5rS7tU9vW1xY3zA5")
}

/// A tiny HTTP server that answers from a table and records requests.
pub struct Mock {
    pub url: String,
    pub requests: Arc<Mutex<Vec<String>>>,
}

pub type Answer = (u16, &'static str, Vec<u8>);

impl Mock {
    pub fn new(answer: impl Fn(&str, usize) -> Answer + Send + 'static) -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(vec![]));
        let log = requests.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut data = vec![];
                let mut buf = [0; 4096];
                loop {
                    let n = stream.read(&mut buf).unwrap_or(0);
                    data.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&data);
                    let done = text.split_once("\r\n\r\n").is_some_and(|(h, b)| {
                        let len = h
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .and_then(|v| v.trim().parse::<usize>().ok())
                            })
                            .unwrap_or(0);
                        b.len() >= len
                    });
                    if n == 0 || done {
                        break;
                    }
                }
                let text = String::from_utf8_lossy(&data).into_owned();
                let line = text
                    .lines()
                    .next()
                    .unwrap_or("")
                    .trim_end_matches(" HTTP/1.1")
                    .to_owned();
                let count = {
                    let mut l = log.lock().unwrap();
                    l.push(text);
                    l.len()
                };
                let (status, headers, body) = answer(&line, count);
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n",
                    body.len()
                );
                let _ = stream.write_all(&body);
            }
        });
        Self { url, requests }
    }
}
