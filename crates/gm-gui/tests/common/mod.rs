//! Drives the real window without a screen. Each test runs in a process of its own, whose home,
//! programs and settings are made for it, so nothing reaches real accounts or repositories.
#![allow(dead_code)]

use anti_webui::core::Ui;
use anti_webui::core::access::{AccessAction, AccessNode, AccessTree, perform, snapshot};
use anti_webui::core::event::{DragAction, ImeUpdate, Modifiers, WindowEvent};
use anti_webui::core::geometry::{PointF, Scale, SizeI};
use anti_webui::prelude::*;
use gm_core::paths::Paths;
use gm_core::secretstore::{MemoryStore, SecretStore};
use gm_gui::app::{App, Place};
use gm_gui::backend::Backend;
use gm_gui::prefs::Language;
use std::cell::Cell;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const ROOT: &str = "GM_GUI_TEST_ROOT";
/// The substitute for rclone that the tests of the command line use. It needs Python.
const RCLONE: &str = include_str!("../../../gm-cli/tests/common/rclone.py");
/// The substitute for rad. It opens a real key with the real `ssh-add`.
const RAD: &str = include_str!("../../../gm-cli/tests/common/rad.sh");

/// The only programs of the system that a test can start.
const PROGRAMS: &[&str] = &[
    "basename", "cat", "chmod", "cp", "cut", "dirname", "echo", "env", "git", "grep", "ls", "mkdir", "mv", "paste",
    "rm", "sed", "sh", "sleep", "sort", "stat", "touch", "tr", "true",
];

const GITLEAKS: &str = r#"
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

/// Runs `body` in the isolated process. `name` is the full name of the test.
#[track_caller]
pub fn isolated(name: &str, body: impl FnOnce(Gui)) {
    if std::env::var_os(ROOT).is_some() {
        return body(Gui::new());
    }
    let dir = tempfile::Builder::new()
        .prefix("gui-")
        .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
        .unwrap();
    let root = dir.path();
    for d in ["home/.config", "bin", "work"] {
        fs::create_dir_all(root.join(d)).unwrap();
    }
    let run = root.join("run");
    fs::create_dir(&run).unwrap();
    fs::set_permissions(&run, fs::Permissions::from_mode(0o700)).unwrap();
    for p in PROGRAMS {
        symlink(Path::new("/usr/bin").join(p), root.join("bin").join(p)).unwrap();
    }
    fs::write(
        root.join("home/.gitconfig"),
        "[user]\n\tname = Test\n\temail = test@example.invalid\n[init]\n\tdefaultBranch = main\n",
    )
    .unwrap();
    let home = |p: &str| root.join("home").join(p);
    let mut test = Command::new(std::env::current_exe().unwrap());
    let out = test
        .args(["--exact", name, "--nocapture"])
        .current_dir(root.join("work"))
        .env_clear()
        .env(ROOT, root)
        .env("PATH", root.join("bin"))
        .env("HOME", root.join("home"))
        .env("XDG_CONFIG_HOME", home(".config"))
        .env("XDG_STATE_HOME", home(".local/state"))
        .env("XDG_DATA_HOME", home(".local/share"))
        .env("XDG_CACHE_HOME", home(".cache"))
        .env("XDG_RUNTIME_DIR", &run)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CEILING_DIRECTORIES", root)
        .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
        .env("http_proxy", "http://127.0.0.1:9")
        .env("https_proxy", "http://127.0.0.1:9")
        .env("ALL_PROXY", "http://127.0.0.1:9")
        .env("no_proxy", "127.0.0.1,localhost")
        .env("LANG", "C.UTF-8")
        .envs(
            ["GM_GUI_PICTURES", "GM_GUI_ONLY"]
                .iter()
                .filter_map(|k| Some((k, std::env::var_os(k)?))),
        )
        .output()
        .unwrap();
    // An SSH agent outlives the window on purpose. The path of the test is in its command line.
    let _ = Command::new("pkill")
        .arg("-f")
        .arg(format!("ssh-agent -a {}", run.display()))
        .status();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && text.contains("1 passed"),
        "{text}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

pub struct Gui {
    pub root: PathBuf,
    pub ui: Option<Ui>,
    pub app: Rc<Cell<Option<App>>>,
    pub secrets: Arc<MemoryStore>,
    pub size: (i32, i32),
}

impl Gui {
    fn new() -> Self {
        let g = Self {
            root: std::env::var_os(ROOT).unwrap().into(),
            ui: None,
            app: Rc::default(),
            secrets: Arc::default(),
            size: (1200, 900),
        };
        g.tool("gitleaks", GITLEAKS);
        g
    }

    /// The view of the window. Settings and programs have to exist before.
    pub fn view(&self) -> impl FnOnce() -> Div + 'static {
        let backend = Backend::new(
            Paths::from_env().unwrap(),
            self.secrets.clone() as Arc<dyn SecretStore>,
            gm_providers::registry(),
            None,
        )
        .unwrap();
        let backend: &'static Backend = Box::leak(Box::new(backend));
        let place = self.app.clone();
        move || {
            let app = App::new(backend);
            app.remember(|p| p.language = Language::En);
            place.set(Some(app));
            app.begin();
            gm_gui::ui::root(app)
        }
    }

    pub fn open(&mut self) {
        let mut ui = Ui::new(self.view());
        ui.handle_event(WindowEvent::Resized {
            size: SizeI::new(self.size.0, self.size.1),
            scale: Scale::ONE,
        });
        ui.handle_event(WindowEvent::Focused(true));
        ui.update();
        self.ui = Some(ui);
        self.settle();
    }

    pub fn app(&self) -> App {
        self.app.get().expect("an open window")
    }

    fn ui(&mut self) -> &mut Ui {
        self.ui.as_mut().expect("an open window")
    }

    /// Shows what has changed until now.
    pub fn frame(&mut self) {
        let ui = self.ui();
        // Longer than every animation, so that a dialog that closes is gone.
        let now = Instant::now();
        for step in [0, 200, 1000, 3000] {
            let now = now + Duration::from_millis(step);
            ui.animate(now);
            ui.update();
            ui.paint(now);
        }
    }

    /// Waits until nothing runs any more.
    pub fn settle(&mut self) {
        let app = self.app();
        settle(self.ui(), app);
    }

    pub fn go(&mut self, place: Place) {
        self.app().go(place);
        self.settle();
    }

    pub fn tree(&self) -> AccessTree {
        snapshot()
    }

    /// Everything that can be read on the screen.
    pub fn words(&self) -> String {
        let tree = self.tree();
        tree.nodes
            .iter()
            .flat_map(|n| [n.label.clone(), n.description.clone(), n.value_text.clone()])
            .flatten()
            .collect::<Vec<_>>()
            .join("\n")
            .replace('\u{200b}', "")
    }

    #[track_caller]
    pub fn sees(&self, text: &str) {
        assert!(self.words().contains(text), "{text:?} is not in:\n{}", self.words());
    }
    #[track_caller]
    pub fn sees_not(&self, text: &str) {
        assert!(!self.words().contains(text), "{text:?} is in:\n{}", self.words());
    }

    pub fn all(&self, role: Role, label: &str) -> Vec<AccessNode> {
        let tree = self.tree();
        tree.nodes
            .iter()
            .filter(|n| n.role == role && n.label.as_deref() == Some(label))
            .cloned()
            .collect()
    }

    #[track_caller]
    pub fn node(&self, role: Role, label: &str) -> AccessNode {
        let mut all = self.all(role, label);
        assert!(!all.is_empty(), "no {role:?} {label:?} in:\n{}", self.words());
        // A dialog comes last in the document and lies above the rest.
        all.pop().unwrap()
    }

    /// Presses something without waiting for what follows.
    #[track_caller]
    pub fn touch(&mut self, role: Role, label: &str) {
        let n = self.node(role, label);
        assert!(!n.disabled, "{label:?} is switched off");
        assert!(perform(n.id, AccessAction::Click));
        self.ui().update();
        self.ui().update();
    }

    #[track_caller]
    pub fn press(&mut self, label: &str) {
        self.touch(Role::Button, label);
        self.settle();
    }

    /// Types as an input method does, which is how Japanese gets into a field.
    #[track_caller]
    pub fn write(&mut self, label: &str, text: &str) {
        let n = self.node(Role::TextInput, label);
        assert!(perform(n.id, AccessAction::Focus));
        self.ui().update();
        self.ui().handle_event(WindowEvent::Ime(ImeUpdate {
            commit: Some(text.into()),
            ..Default::default()
        }));
        self.frame();
    }

    pub fn path(&self, p: &str) -> PathBuf {
        self.root.join(p)
    }

    pub fn tool(&self, name: &str, script: &str) {
        self.program(name, &format!("#!/bin/sh\n{script}\n"));
    }

    pub fn settings(&self, toml: &str) {
        let dir = Paths::from_env().unwrap();
        let file = dir.global_config();
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, format!("version = 1\n{toml}")).unwrap();
    }

    #[track_caller]
    pub fn git(&self, dir: &str, args: &[&str]) -> String {
        let out = Command::new("git")
            .current_dir(self.path(dir))
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim_end().into()
    }

    pub fn commit(&self, file: &str, content: &str) -> String {
        fs::write(self.path("work").join(file), content).unwrap();
        self.git("work", &["add", "-A"]);
        self.git("work", &["commit", "-qm", "change"]);
        self.git("work", &["rev-parse", "HEAD"])
    }

    /// A repository with one commit at `origin.git`, and an empty `far.git`.
    pub fn repository(&self) -> String {
        for bare in ["origin.git", "far.git"] {
            self.git(".", &["init", "-q", "--bare", bare]);
        }
        self.git("work", &["init", "-q"]);
        let origin = self.path("origin.git");
        self.git("work", &["remote", "add", "origin", origin.to_str().unwrap()]);
        let oid = self.commit("a.txt", "one\n");
        self.git("work", &["push", "-q", "-u", "origin", "main"]);
        oid
    }
}

/// Lets everything that runs finish, and shows it. The clock of the animations runs ahead.
pub fn settle(ui: &mut Ui, app: App) {
    for _ in 0..4 {
        let late = ui.wait_for_images(Duration::from_secs(40));
        let busy = app
            .jobs
            .with_untracked(|j| j.iter().map(|j| j.label.clone()).collect::<Vec<_>>());
        assert!(!late || busy.is_empty(), "still running: {busy:?}");
        // Longer than every animation, so that a dialog that closes is gone.
        let now = Instant::now();
        for step in [0, 200, 1000, 3000] {
            let now = now + Duration::from_millis(step);
            ui.animate(now);
            ui.update();
            ui.paint(now);
        }
    }
}

impl Gui {
    pub fn rclone(&self) {
        symlink("/usr/bin/python3", self.path("bin/python3")).unwrap();
        self.program("rclone", RCLONE);
    }

    /// A key that `open-sesame` opens, a node that is stopped, and no SSH agent.
    pub fn radicle(&self) {
        for p in ["ssh-add", "ssh-agent", "ssh-keygen"] {
            symlink(Path::new("/usr/bin").join(p), self.path("bin").join(p)).unwrap();
        }
        self.program("rad", RAD);
        self.tool("git-remote-rad", "echo git-remote-rad 1.12.0");
        fs::create_dir_all(self.path("home/.radicle/keys")).unwrap();
        let made = Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "open-sesame", "-C", "", "-f"])
            .arg(self.path("home/.radicle/keys/radicle"))
            .status()
            .unwrap();
        assert!(made.success());
    }

    fn program(&self, name: &str, text: &str) {
        let p = self.path("bin").join(name);
        fs::write(&p, text).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Presses a button of a dialog or page whose work waits for something outside.
    #[track_caller]
    pub fn press_until(&mut self, label: &str, text: &str) {
        self.touch(Role::Button, label);
        let begin = Instant::now();
        while !self.words().contains(text) {
            assert!(
                begin.elapsed().as_secs() < 30,
                "{text:?} did not come:\n{}",
                self.words()
            );
            self.ui().wait_for_images(Duration::from_millis(50));
            self.frame();
        }
    }

    /// Drops files of another program on the middle of the window.
    pub fn drop_files(&mut self, paths: &[PathBuf]) {
        let position = PointF::new(self.size.0 as f32 / 2.0, self.size.1 as f32 / 2.0);
        let modifiers = Modifiers::default();
        let uris: String = paths.iter().map(|p| format!("file://{}\r\n", p.display())).collect();
        for event in [
            WindowEvent::DragEntered {
                position,
                mimes: vec!["text/uri-list".into()],
                modifiers,
            },
            WindowEvent::DragMoved { position, modifiers },
            WindowEvent::DragDropped {
                position,
                action: DragAction::Copy,
            },
            WindowEvent::DropData {
                mime: "text/uri-list".into(),
                bytes: uris.into_bytes(),
            },
        ] {
            self.ui().handle_event(event);
            self.ui().update();
        }
        self.settle();
    }

    /// Somebody looked at another window, and comes back.
    pub fn refocus(&mut self) {
        for on in [false, true] {
            self.ui().handle_event(WindowEvent::Focused(on));
            self.ui().update();
        }
        self.settle();
    }

    pub fn resize(&mut self, w: i32, h: i32) {
        self.size = (w, h);
        self.ui().handle_event(WindowEvent::Resized {
            size: SizeI::new(w, h),
            scale: Scale::ONE,
        });
        self.settle();
    }
}

/// Something to see on every page.
pub fn demo(g: &Gui) {
    g.rclone();
    g.radicle();
    g.settings(
        "[providers.radicle]\nenabled = true\n[providers.rclone]\nenabled = true\n[providers.github]\nenabled = true\n",
    );
    g.repository();
    let conf = r#"{"drive":{"type":"drive","token":"x"},"drive-crypt":{"type":"crypt","remote":"drive:gitmulti","password":"x"},
      "usb":{"type":"local"},"work-onedrive":{"type":"onedrive"}}"#;
    fs::create_dir_all(g.path("home/.config/rclone")).unwrap();
    fs::write(g.path("home/.config/rclone/rclone.conf"), conf).unwrap();
    let far = g.path("far.git").display().to_string();
    let gm = g.path("work/.git/gm");
    fs::create_dir_all(&gm).unwrap();
    fs::write(
        gm.join("config.toml"),
        format!(
            "version = 1\n[[backups]]\nname = \"far\"\nprovider = \"git\"\nurl = \"{far}\"\n[[backups]]\nname = \"drive\"\nprovider = \"rclone\"\nurl = \"rclone-bundle://drive-crypt/work\"\n"
        ),
    )
    .unwrap();
    let paths = Paths::from_env().unwrap();
    for name in [
        "home/develop/website",
        "home/develop/設計ノート",
        "home/develop/a-repository-with-a-rather-long-name",
    ] {
        fs::create_dir_all(g.path(name)).unwrap();
        g.git(name, &["init", "-q"]);
        gm_core::known::add(&paths, &[g.path(name)]).unwrap();
    }
    gm_core::known::add(&paths, &[g.path("work")]).unwrap();
    fs::write(
        paths.config.join("gui.toml"),
        format!("version = 1\ncurrent = \"{}\"\n", g.path("work").display()),
    )
    .unwrap();
}

/// A service on this computer that writes down what it was asked.
pub fn service(answer: impl Fn(&str) -> (u16, String) + Send + 'static) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let log = Arc::new(Mutex::new(vec![]));
    let asked = log.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let (mut data, mut buf) = (vec![], [0; 4096]);
            while !data.windows(4).any(|w| w == b"\r\n\r\n") {
                match stream.read(&mut buf) {
                    Ok(n) if n > 0 => data.extend_from_slice(&buf[..n]),
                    _ => break,
                }
            }
            let text = String::from_utf8_lossy(&data).into_owned();
            let line = text.lines().next().unwrap_or("").replace(" HTTP/1.1", "");
            asked.lock().unwrap().push(text);
            let (status, body) = answer(&line);
            let _ = write!(
                stream,
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (url, log)
}
