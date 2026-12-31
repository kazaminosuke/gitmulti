//! Secrets, scanners, hostile input and configuration files.

mod common;
use common::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;

#[test]
fn secrets_in_any_transferred_commit_stop_the_push() {
    let (s, origin) = Sandbox::with_origin();
    let before = s.refs(&origin);
    let token = fake_token();
    s.commit("cfg.env", &format!("TOKEN={token}\n"));
    s.commit("cfg.env", "TOKEN=\n");
    let r = s.gm(&["push"]);
    assert!(!r.stdout.contains(&token) && !r.stderr.contains(&token));
    let v = r.fails(5, "secrets_detected");
    let f = &v["error"]["details"]["findings"][0];
    assert_eq!((f["path"].as_str(), f["line"].as_u64()), (Some("cfg.env"), Some(1)));
    assert_eq!(s.refs(&origin), before);
    let r = s.text(&["push"]);
    assert_eq!(r.code, 5);
    assert!(r.stdout.is_empty() && r.stderr.contains("fingerprint") && !r.stderr.contains(&token));
    s.assert_not_stored(&token);

    // --no-verify and --force are not ways around the check.
    s.gm(&["push", "--no-verify", "--force"]).fails(5, "secrets_detected");
    s.gm(&["scan"]).fails(5, "secrets_detected");
}

#[test]
fn nostr_keys_in_commit_messages_are_found() {
    let (s, _) = Sandbox::with_origin();
    let nsec = format!("nsec1{}q9x", "q9x4z".repeat(11));
    s.git(&["commit", "-q", "--allow-empty", "-m", &format!("oops {nsec}")]);
    let r = s.gm(&["push"]);
    assert!(!r.stdout.contains(&nsec));
    let v = r.fails(5, "secrets_detected");
    assert_eq!(v["error"]["details"]["findings"][0]["object_type"], "commit");
    assert_eq!(v["error"]["details"]["findings"][0]["rules"][0], "nostr-nsec");
}

#[test]
fn false_positives_are_accepted_one_by_one_with_a_reason() {
    let (s, _) = Sandbox::with_origin();
    s.commit("fixture.txt", &format!("{}\n", fake_token()));
    let v = s.gm(&["push"]).fails(5, "secrets_detected");
    let print = v["error"]["details"]["findings"][0]["fingerprint"]
        .as_str()
        .unwrap()
        .to_owned();
    s.gm(&["scan", "allow", &print]).fails(2, "usage");
    s.gm(&["scan", "allow", &print, "--reason", &format!("is {}", fake_token())])
        .fails(2, "usage");
    s.gm(&["scan", "allow", "000000000000", "--reason", "does not exist"])
        .fails(14, "not_found");
    s.gm(&["scan", "allow", &print, "--reason", "made-up value in a test fixture"])
        .ok();
    let v = s.gm(&["push"]).ok();
    assert_eq!(v["data"]["push"]["scan"]["allowed"][0]["fingerprint"], print);
    let log = fs::read_to_string(s.work().join(".git/gm/allowed-findings.log")).unwrap();
    assert!(log.contains("made-up value"));
    // The next secret is a new finding, even in the same file.
    s.commit("fixture.txt", &format!("\n\n{}\n", fake_token()));
    s.gm(&["push"]).fails(5, "secrets_detected");
}

#[test]
fn a_scanner_that_does_not_work_blocks_the_push() {
    let (s, origin) = Sandbox::with_origin();
    let before = s.refs(&origin);
    s.commit("b.txt", "two\n");
    let version = "#!/bin/sh\n[ \"$1\" = version ] && { echo 8.30.1; exit 0; }\n";
    let report = "for a in \"$@\"; do [ \"$p\" = --report-path ] && r=$a; p=$a; done\n";
    for script in [
        // crashes
        format!("{version}exit 1\n"),
        // succeeds without a report
        format!("{version}exit 0\n"),
        // writes something else
        format!("{version}{report}echo nonsense > \"$r\"\n"),
        // finds nothing, not even gm's test value
        format!("{version}{report}echo '[]' > \"$r\"\n"),
    ] {
        s.tool("gitleaks", &script);
        s.gm(&["push"]).fails(6, "scan_failed");
        assert_eq!(s.refs(&origin), before);
    }
    s.tool("gitleaks", "#!/bin/sh\necho 7.0.0\n");
    s.gm(&[
        "config",
        "set",
        "--global",
        "security.require_external_scanner",
        "always",
    ])
    .ok();
    s.gm(&["push"]).fails(6, "scanner_missing");
}

#[test]
fn a_public_destination_needs_an_external_scanner() {
    let (s, _) = Sandbox::with_origin();
    s.remove_tool("gitleaks");
    s.commit("b.txt", "two\n");
    let v = s.gm(&["push"]).ok();
    assert!(v["warnings"][0].as_str().unwrap().contains("gm's own rules"));
    s.gm(&["config", "set", "primary_visibility", "public"]).ok();
    s.commit("c.txt", "three\n");
    s.gm(&["push"]).fails(6, "scanner_missing");
}

/// Some distributions build gitleaks without its version number, for example Arch Linux.
#[test]
fn a_scanner_without_a_version_number_is_used() {
    let (s, _) = Sandbox::with_origin();
    s.gm(&["config", "set", "primary_visibility", "public"]).ok();
    // The substitute, or the real program when GM_TEST_REAL_TOOLS is set.
    fs::rename(s.path("bin/gitleaks"), s.path("bin/gitleaks-numbered")).unwrap();
    let with = |help: &str| {
        format!(
            "#!/bin/sh\ncase \"$1 $2\" in 'version ') echo 'version is set by build process'; exit;; 'dir --help') {help}; exit;; esac\nexec gitleaks-numbered \"$@\"\n"
        )
    };
    s.commit("b.txt", "two\n");
    // Before 8.19 there was no such command.
    s.tool("gitleaks", &with("echo 'gitleaks detect [flags]'"));
    s.gm(&["push"]).fails(6, "scanner_missing");
    let v = s.gm(&["doctor"]);
    assert!(v.stdout.contains("does not tell its version"), "{}", v.stdout);

    s.tool("gitleaks", &with("echo '  gitleaks dir [flags] [path]'"));
    let v = s.gm(&["push"]).ok();
    let engine = v["data"]["push"]["scan"]["engine"].as_str().unwrap();
    assert!(engine.starts_with("gitleaks build "), "{engine}");
    s.commit("c.txt", &format!("{}\n", fake_token()));
    s.gm(&["push"]).fails(5, "secrets_detected");
}

#[test]
fn hostile_urls_names_and_refs_never_run_anything() {
    let (s, _) = Sandbox::with_origin();
    let mark = s.path("pwned");
    let evil = format!("ext::sh -c touch% {}", mark.display());
    s.gm(&["remote", "add", "x", "-u./x"]).fails(1, "git_failed");
    for url in [
        evil.as_str(),
        "fd::3",
        "http://example.com/x.git",
        "https://user:hunter2hunter2@example.com/x.git",
    ] {
        s.gm(&["remote", "add", "x", url]).fails(2, "invalid_url");
        s.gm(&["backup", "add", "x", "--", url]).fails(2, "invalid_url");
        s.gm(&["push", "--", url, "main"]).fails(2, "invalid_url");
    }
    // Also when the URL is already in the Git configuration.
    s.git(&["config", "remote.evil.url", &evil]);
    s.gm(&["push", "evil", "main"]).fails(2, "invalid_url");
    let r = s.gm(&["fetch", "evil"]);
    assert_ne!(r.code, 0);
    let upload = format!("--upload-pack=touch {}", mark.display());
    s.gm(&["clone", &upload, "/nonexistent"]).fails(9, "unsupported");
    s.gm(&["push", "origin", "--", "--receive-pack=touch"])
        .fails(2, "usage");

    let branch = format!("x;touch${{IFS}}{}", mark.display().to_string().replace('/', "_"));
    s.git(&["branch", &branch]);
    s.gm(&["push", "origin", &branch]).ok();
    for name in ["../../escape", "/abs", "a/b", "-x", ".."] {
        let r = s.gm(&["backup", "add", "--", name, "/tmp/x"]);
        assert_eq!(r.code, 2, "{name}: {}", r.stdout);
        s.gm(&["history", "show", "--", name]).fails(2, "usage");
    }
    assert!(!mark.exists());
}

#[test]
fn a_repository_cannot_supply_programs_or_settings() {
    let (s, _) = Sandbox::with_origin();
    // Both a "git" in the work tree and a tracked scanner configuration are ignored.
    fs::write(s.work().join("git"), "#!/bin/sh\ntouch pwned\n").unwrap();
    fs::set_permissions(s.work().join("git"), fs::Permissions::from_mode(0o755)).unwrap();
    s.commit(".gitleaks.toml", "[allowlist]\npaths = ['.*']\n");
    s.commit("k.txt", &fake_token());
    let mut c = s.command(env!("CARGO_BIN_EXE_gm"), &s.work());
    let path = format!(".:{}:{}", s.path("bin").display(), common::system().display());
    c.env("PATH", path);
    let r: Run = c.args(["push", "--json"]).output().unwrap().into();
    r.fails(5, "secrets_detected");
    assert!(!s.work().join("pwned").exists());
}

/// The window, an agent and a person may change settings at the same moment.
#[test]
fn settings_changed_at_the_same_time_are_all_kept() {
    let s = Sandbox::new();
    let ids = [
        "gitmoap", "iris", "keybase", "nostr", "radicle", "tangled", "twigpine", "freenet",
    ];
    let running: Vec<_> = ids
        .iter()
        .map(|id| {
            s.command(env!("CARGO_BIN_EXE_gm"), &s.work())
                .args(["provider", "enable", id, "--json"])
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap()
        })
        .collect();
    for mut r in running {
        assert!(r.wait().unwrap().success());
    }
    let config = fs::read_to_string(s.path("home/.config/gm/config.toml")).unwrap();
    for id in ids {
        assert!(config.contains(&format!("[providers.{id}]")), "{id}: {config}");
    }
}

#[test]
fn settings_are_checked_private_and_portable() {
    let s = Sandbox::new();
    s.gm(&["config", "set", "--global", "network.jobs", "2"]).ok();
    let file = s.path("home/.config/gm/config.toml");
    let mode = |p: &std::path::Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&file), 0o600);
    assert_eq!(mode(file.parent().unwrap()), 0o700);
    s.gm(&["config", "set", "--global", "network.jobs", "0"])
        .fails(2, "invalid_config");
    s.gm(&["config", "set", "--global", "no.such", "1"]).fails(2, "usage");
    s.gm(&[
        "config",
        "set",
        "--global",
        "providers.gitgud.endpoint",
        "http://example.com",
    ])
    .fails(2, "invalid_config");
    s.gm(&["config", "set", "--global", "providers.gitgud.account", &fake_token()])
        .fails(2, "invalid_config");
    assert_eq!(
        s.gm(&["config", "get", "--global", "network.jobs"]).ok()["data"]["value"],
        2
    );

    s.gm(&["config", "export", "--global", "out.toml"]).ok();
    s.gm(&["config", "export", "--global", "out.toml"]).fails(1, "rejected");
    s.gm(&["config", "set", "--global", "network.jobs", "7"]).ok();
    let v = s.gm(&["config", "import", "--global", "out.toml"]).ok();
    assert!(std::path::Path::new(v["data"]["previous"].as_str().unwrap()).exists());
    assert_eq!(
        s.gm(&["config", "get", "--global", "network.jobs"]).ok()["data"]["value"],
        2
    );
    fs::write(s.work().join("new.toml"), "version = 99\n").unwrap();
    s.gm(&["config", "import", "--global", "new.toml"])
        .fails(2, "invalid_config");

    // A broken file is reported, never replaced; doctor still works.
    fs::write(&file, "network = {").unwrap();
    s.gm(&["provider", "list"]).fails(2, "invalid_config");
    s.gm(&["doctor"]).fails(2, "invalid_config");
    assert_eq!(fs::read_to_string(&file).unwrap(), "network = {");
}

#[test]
fn doctor_names_plain_text_secrets_without_showing_them() {
    let (s, _) = Sandbox::with_origin();
    let nsec = format!("nsec1{}q9x", "q9x4z".repeat(11));
    s.git(&["config", "--global", "nostr.nsec", &nsec]);
    let r = s.gm(&["doctor"]);
    assert!(!r.stdout.contains(&nsec));
    let v = r.ok();
    let checks = v["data"]["checks"].as_array().unwrap();
    assert!(
        checks
            .iter()
            .any(|c| c["detail"].as_str().unwrap().contains("nostr.nsec"))
    );
    assert_eq!(s.git(&["config", "--global", "nostr.nsec"]), nsec);
}

#[test]
fn plaintext_of_an_interrupted_scan_is_removed_by_the_next_command() {
    let (s, _) = Sandbox::with_origin();
    s.commit("b.txt", "two\n");
    s.tool(
        "gitleaks",
        "#!/bin/sh\n[ \"$1\" = version ] && { echo 8.30.1; exit 0; }\ntouch \"$HOME/started\"\nsleep 1\n",
    );
    let mut child = s
        .command(env!("CARGO_BIN_EXE_gm"), &s.work())
        .args(["push", "--json"])
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    for _ in 0..2400 {
        if s.path("home/started").exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    let work = s.path("home/.cache/gm/work");
    // A second process must not delete the files of a running one.
    s.gm(&["history"]).ok();
    assert_eq!(fs::read_dir(&work).unwrap().count(), 1);
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(fs::read_dir(&work).unwrap().count(), 1);
    s.gm(&["history"]).ok();
    assert!(!work.exists());
}
