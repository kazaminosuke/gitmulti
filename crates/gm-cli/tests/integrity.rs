//! What gm scans, plans and reports must be exactly what reaches the remote, whatever the
//! user's Git settings, file names or a lost connection do.

mod common;
use common::*;
use std::fs;
use std::path::Path;

fn write_object(s: &Sandbox, content: &str) -> String {
    fs::write(s.path("object"), content).unwrap();
    s.git(&["hash-object", "-w", &s.path("object").to_string_lossy()])
}

/// Imitates the default path rules of the real scanners, which skip these files.
fn scanner_with_path_rules(s: &Sandbox) {
    if std::env::var_os("GM_TEST_REAL_TOOLS").is_some() {
        return;
    }
    // Only the scanner knows this kind of token; gm's own rules do not.
    let all = fs::read_to_string(s.path("bin/gitleaks"))
        .unwrap()
        .replace("'ghp_[0-9A-Za-z]{36}'", "'ghp_[0-9A-Za-z]{36}|shpat_[0-9a-f]{32}'");
    s.tool("gitleaks-all", &all);
    s.tool(
        "gitleaks",
        r#"#!/bin/sh
for a in "$@"; do dir=$a; done
[ "$1" = version ] || find "$dir" -type f \( -name 'package-lock.json' -o -name 'go.sum' -o -name '*.png' -o -name '*.svg' -o -name '*.pdf' \) -delete
exec gitleaks-all "$@"
"#,
    );
}

#[test]
fn replaced_objects_are_scanned_as_they_are_sent() {
    let (s, origin) = Sandbox::with_origin();
    let before = s.refs(&origin);
    s.commit("t.txt", &format!("{}\n", fake_token()));
    let secret = s.git(&["rev-parse", "HEAD:t.txt"]);
    s.git(&["replace", &secret, &write_object(&s, "harmless\n")]);
    s.gm(&["push"]).fails(5, "secrets_detected");
    assert_eq!(s.refs(&origin), before);
}

#[test]
fn a_graft_does_not_turn_a_rewrite_into_a_fast_forward() {
    let (s, origin) = Sandbox::with_origin();
    let old = s.commit("b.txt", "two\n");
    s.gm(&["push"]).ok();
    s.git(&["reset", "-q", "--hard", "HEAD~1"]);
    let new = s.commit("c.txt", "three\n");
    s.git(&["replace", "--graft", &new, &old]);
    s.gm(&["push"]).fails(1, "rejected");
    s.gm(&["push", "--force-with-lease"]).fails(4, "confirmation_required");
    assert_eq!(s.refs(&origin)["refs/heads/main"], old);
}

#[test]
fn settings_that_send_more_refs_are_ignored() {
    let (s, origin) = Sandbox::with_origin();
    let mirror = s.bare("mirror.git");
    s.gm(&["backup", "add", "mirror", &mirror]).ok();
    s.git(&["config", "push.followTags", "true"]);
    s.git(&["config", "push.recurseSubmodules", "on-demand"]);
    s.commit("b.txt", "two\n");
    s.git(&["tag", "-a", "local-only", "-m", &format!("note {}", fake_token())]);
    // For the user's own push the setting counts, so the tag is part of the plan and is scanned.
    s.gm(&["push"]).fails(5, "secrets_detected");
    // A synchronisation copies the primary and nothing else.
    s.git(&["push", "-q", "--no-follow-tags", "origin", "main"]);
    s.gm(&["sync"]).ok();
    for bare in [&origin, &mirror] {
        assert_eq!(s.refs(bare).keys().collect::<Vec<_>>(), ["refs/heads/main"], "{bare}");
    }
    s.git(&["tag", "-d", "local-only"]);
    s.commit("c.txt", "three\n");
    s.git(&["tag", "-a", "v1", "-m", "release"]);
    let v = s.gm(&["push"]).ok();
    assert_eq!(v["data"]["push"]["plan"]["changes"].as_array().unwrap().len(), 2);
    assert!(s.refs(&origin).contains_key("refs/tags/v1"));
}

#[test]
fn no_file_name_hides_a_secret_from_the_scanner() {
    let (s, origin) = Sandbox::with_origin();
    scanner_with_path_rules(&s);
    let before = s.refs(&origin);
    for name in ["package-lock.json", "go.sum", "logo.png", "a/icon.svg", "paper.pdf"] {
        s.commit(
            name,
            &format!("x\nshopify = \"shpat_{}\"\n", "3f9c2b7e1a5d8064".repeat(2)),
        );
        let v = s.gm(&["push"]).fails(5, "secrets_detected");
        let f = &v["error"]["details"]["findings"][0];
        assert_eq!((f["path"].as_str(), f["line"].as_u64()), (Some(name), Some(2)));
        s.git(&["reset", "-q", "--hard", "HEAD~1"]);
    }
    assert_eq!(s.refs(&origin), before);
}

#[test]
fn secrets_in_names_and_utf16_text_are_found() {
    let (s, origin) = Sandbox::with_origin();
    let before = s.refs(&origin);
    let kinds = |s: &Sandbox, args: &[&str]| {
        s.gm(args).fails(5, "secrets_detected")["error"]["details"]["findings"].to_string()
    };

    s.commit(&format!("dir/{}.txt", fake_token()), "x\n");
    assert!(kinds(&s, &["push"]).contains("\"file_name\""));
    s.git(&["reset", "-q", "--hard", "HEAD~1"]);

    let branch = format!("fix/{}", fake_token());
    s.git(&["branch", &branch]);
    assert!(kinds(&s, &["push", "origin", &branch]).contains("\"ref_name\""));

    let text = format!("\u{feff}key = {}\r\n", fake_token());
    let bytes: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
    fs::write(s.work().join("windows.txt"), bytes).unwrap();
    s.git(&["add", "-A"]);
    s.git(&["commit", "-qm", "utf-16"]);
    s.gm(&["push"]).fails(5, "secrets_detected");
    assert_eq!(s.refs(&origin), before);
}

#[test]
fn data_that_nobody_can_read_is_never_sent_silently() {
    let (s, origin) = Sandbox::with_origin();
    let before = s.refs(&origin);
    s.commit("data.zip", "PK\u{3}\u{4}rest");
    s.commit("keys/a.age", "age-encryption.org/v1\n-> X25519 abc\n");
    let v = s.gm(&["push"]).fails(6, "uninspectable");
    let list = v["error"]["details"]["uninspectable"].as_array().unwrap();
    assert_eq!(list.len(), 2, "{v:#}");
    let find = |p: &str| list.iter().find(|u| u["path"] == p).unwrap();
    assert_eq!(find("data.zip")["reason"], "damaged");
    assert_eq!(find("keys/a.age")["reason"], "encrypted");
    assert_eq!(s.refs(&origin), before);

    // One file by its fingerprint, the other by its place.
    let id = find("data.zip")["fingerprint"].as_str().unwrap();
    s.gm(&["scan", "allow", id, "--reason", "test data, not an archive"])
        .ok();
    s.gm(&["push"]).fails(6, "uninspectable");
    s.gm(&["config", "set", "uninspectable_paths", "keys/*.age"]).ok();
    let v = s.gm(&["push"]).ok();
    assert!(v["warnings"].to_string().contains("could not be checked"), "{v:#}");
    // A new version of the first file needs a new decision.
    s.commit("data.zip", "PK\u{3}\u{4}other");
    s.gm(&["push"]).fails(6, "uninspectable");
    s.gm(&["config", "set", "--global", "security.uninspectable", "warn"])
        .ok();
    assert!(
        s.gm(&["push"]).ok()["warnings"]
            .to_string()
            .contains("could not be checked")
    );
}

/// A tar archive in a gzip file, as a release script would add it.
fn tar_gz(file: &str, content: &[u8]) -> Vec<u8> {
    let mut b = tar::Builder::new(flate2::write::GzEncoder::new(vec![], flate2::Compression::default()));
    let mut h = tar::Header::new_gnu();
    h.set_size(content.len() as u64);
    b.append_data(&mut h, file, content).unwrap();
    b.into_inner().unwrap().finish().unwrap()
}

#[test]
fn secrets_inside_archives_stop_the_push() {
    let (s, origin) = Sandbox::with_origin();
    let before = s.refs(&origin);
    let token = fake_token();
    // The name says nothing about the format, and the archive lies in another one.
    let inner = tar_gz("etc/app.conf", format!("a = 1\ntoken = {token}\n").as_bytes());
    fs::write(s.work().join("photo.jpg"), tar_gz("inner", &inner)).unwrap();
    s.commit("note.txt", "x\n");
    let r = s.gm(&["push"]);
    assert!(!r.stdout.contains(&token) && !r.stderr.contains(&token));
    let v = r.fails(5, "secrets_detected");
    let f = &v["error"]["details"]["findings"][0];
    assert_eq!(f["path"], "photo.jpg!inner!etc/app.conf");
    assert_eq!(f["line"], 2);
    assert_eq!(s.refs(&origin), before);
    s.assert_not_stored(&token);
    // Clean archives are no obstacle.
    s.git(&["reset", "-q", "--hard", "HEAD~1"]);
    fs::write(s.work().join("ok.bin"), tar_gz("readme", b"nothing here\n")).unwrap();
    s.commit("note.txt", "x\n");
    let v = s.gm(&["push"]).ok();
    assert_eq!(v["data"]["push"]["scan"]["compressed_files"], 1);
}

#[test]
fn an_archive_bomb_is_refused_quickly() {
    let (s, _) = Sandbox::with_origin();
    s.gm(&["config", "set", "--global", "security.max_unpacked_bytes", "1000000"])
        .ok();
    fs::write(s.work().join("bomb"), tar_gz("zeros", &vec![0; 30_000_000])).unwrap();
    s.commit("note.txt", "x\n");
    let v = s.gm(&["push"]).fails(6, "uninspectable");
    assert_eq!(v["error"]["details"]["uninspectable"][0]["reason"], "too_large");
}

#[test]
fn the_files_behind_lfs_pointers_are_scanned_and_copied() {
    let (s, origin) = Sandbox::with_origin();
    let mirror = s.bare("mirror.git");
    s.gm(&["backup", "add", "mirror", &mirror]).ok();
    s.gm(&["backup", "add", "cloud", "rclone-bundle://enc/demo"]).ok();
    let oid = s.commit_lfs("model.bin", b"large file\n");
    // The repository names its own LFS server. A copy must not go there.
    s.git(&["config", "-f", ".lfsconfig", "lfs.url", &format!("file://{origin}")]);
    let c = s.commit("b.txt", "two\n");
    let v = s.gm(&["push"]).ok();
    assert_eq!(v["data"]["push"]["scan"]["lfs_files"][0]["oid"], oid.as_str(), "{v:#}");
    for bare in [&origin, &mirror] {
        assert_eq!(s.refs(bare)["refs/heads/main"], c);
        assert_eq!(fs::read(Sandbox::lfs_path(bare, &oid)).unwrap(), b"large file\n");
    }
    // Both kinds of backup bring the file back.
    for (from, to) in [("mirror", "copy1"), ("cloud", "copy2")] {
        let v = s.gm(&["restore", "--from-remote", from, "--to", to]).ok();
        assert_eq!(v["data"]["lfs_files"], 1, "{v:#}");
        let git = s.work().join(to).join(".git");
        let stored = Sandbox::lfs_path(&git.to_string_lossy(), &oid);
        assert_eq!(fs::read(stored).unwrap(), b"large file\n");
    }

    // The pointer says nothing about the secret behind it.
    let token = fake_token();
    s.commit_lfs("dump.bin", format!("x\ntoken = {token}\n").as_bytes());
    let v = s.gm(&["push"]).fails(5, "secrets_detected");
    let f = &v["error"]["details"]["findings"][0];
    assert_eq!(
        (f["object_type"].as_str(), f["path"].as_str(), f["line"].as_u64()),
        (Some("lfs_file"), Some("dump.bin"), Some(2))
    );
    assert_eq!(s.refs(&origin)["refs/heads/main"], c);
}

#[test]
fn a_missing_or_altered_lfs_file_stops_the_push() {
    let (s, origin) = Sandbox::with_origin();
    let oid = s.commit_lfs("model.bin", b"large file\n");
    let git = s.work().join(".git");
    let local = Sandbox::lfs_path(&git.to_string_lossy(), &oid);
    fs::write(&local, "something else\n").unwrap();
    let v = s.gm(&["push"]).fails(6, "uninspectable");
    assert_eq!(v["error"]["details"]["uninspectable"][0]["reason"], "damaged");
    fs::remove_file(&local).unwrap();
    let v = s.gm(&["push"]).fails(6, "uninspectable");
    assert_eq!(v["error"]["details"]["uninspectable"][0]["reason"], "missing");
    // The primary has it, so gm gets it from there.
    let far = Sandbox::lfs_path(&origin, &oid);
    fs::create_dir_all(far.parent().unwrap()).unwrap();
    fs::write(&far, "large file\n").unwrap();
    s.gm(&["push"]).ok();
    assert!(local.exists());
}

#[test]
fn hooks_and_git_do_not_see_tokens() {
    let (mut s, _) = Sandbox::with_origin();
    let seen = s.path("seen");
    let hook = s.work().join(".git/hooks/pre-push");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(&hook, format!("#!/bin/sh\nenv > '{}'\n", seen.display())).unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    s.env.push(("GM_GITGUD_TOKEN".into(), "abcdefgh12345678".into()));
    s.commit("b.txt", "two\n");
    s.gm(&["push"]).ok();
    let env = fs::read_to_string(seen).unwrap();
    assert!(env.contains("PATH="));
    assert!(!env.contains("abcdefgh12345678"), "{env}");
}

#[test]
fn the_plan_names_the_place_that_git_really_uses() {
    let (s, origin) = Sandbox::with_origin();
    let other = s.bare("other.git");
    let before = s.refs(&origin);
    s.git(&["config", &format!("url.{other}.pushInsteadOf"), &origin]);
    let c = s.commit("b.txt", "two\n");
    let v = s.gm(&["push"]).ok();
    assert_eq!(v["data"]["push"]["plan"]["url"], other);
    assert_eq!(v["data"]["push"]["verified"], true);
    assert_eq!(s.refs(&other)["refs/heads/main"], c);
    assert_eq!(s.refs(&origin), before);

    // The same for a backup target, which gm knows only by its URL.
    let (mirror, elsewhere) = (s.bare("mirror.git"), s.bare("elsewhere.git"));
    s.gm(&["backup", "add", "mirror", &mirror]).ok();
    s.git(&["config", &format!("url.{elsewhere}.pushInsteadOf"), &mirror]);
    s.git(&["push", "-q", &origin, "main"]);
    s.gm(&["sync"]).ok();
    assert!(s.refs(&mirror).is_empty());
    assert!(s.refs(&elsewhere).contains_key("refs/heads/main"));
}

#[test]
fn a_symbolic_link_cannot_redirect_the_settings() {
    let s = Sandbox::new();
    s.git(&["init", "-q"]);
    let outside = s.path("outside");
    fs::create_dir(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, s.work().join(".git/gm")).unwrap();
    let mirror = s.bare("mirror.git");
    let r = s.gm(&["backup", "add", "mirror", &mirror]);
    assert_ne!(r.code, 0);
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
}

#[test]
fn reading_a_repository_does_not_change_its_configuration() {
    let s = Sandbox::new();
    s.git(&["init", "-q"]);
    let config = s.work().join(".git/config");
    let before = fs::read(&config).unwrap();
    s.gm(&["history"]).ok();
    s.gm(&["backup", "list"]).ok();
    assert_eq!(fs::read(&config).unwrap(), before);
}

#[test]
fn notes_can_be_updated() {
    let (s, origin) = Sandbox::with_origin();
    s.git(&["notes", "add", "-m", "first"]);
    s.gm(&["push", "origin", "refs/notes/commits"]).ok();
    s.git(&["notes", "append", "-m", "second"]);
    let v = s.gm(&["push", "origin", "refs/notes/commits"]).ok();
    assert_eq!(v["data"]["push"]["verified"], true);
    assert_eq!(
        s.refs(&origin)["refs/notes/commits"],
        s.git(&["rev-parse", "refs/notes/commits"])
    );
}

#[test]
fn a_lost_answer_does_not_become_a_false_failure() {
    let (s, origin) = Sandbox::with_origin();
    // The refs are already written when this hook ends the connection.
    s.hook(&origin, "post-receive", "#!/bin/sh\nkill -9 $PPID\n");
    let c = s.commit("b.txt", "two\n");
    let r = s.gm(&["push"]);
    let v = r.json();
    assert_eq!(s.refs(&origin)["refs/heads/main"], c);
    let state = s.gm(&["history"]).ok()["data"]["operations"][0]["status"].clone();
    assert_eq!(state, "succeeded", "{v:#}");
    assert_eq!(r.code, 0, "{v:#}");
}

#[test]
fn clone_and_fetch_never_run_a_program_from_an_argument() {
    let (s, origin) = Sandbox::with_origin();
    let mark = s.path("ran");
    let run = format!("touch {}; git-upload-pack", mark.display());
    let joined = format!("-u{run}");
    let long = format!("--upload-pack={run}");
    let short = format!("--upload-p={run}");
    let ssh = format!("core.sshCommand={run}");
    for args in [
        vec!["clone", &joined, &origin, "x"],
        vec!["clone", &short, &origin, "x"],
        vec!["clone", &origin, "x", &long],
        vec!["clone", "-c", &ssh, "ssh://example.invalid/x", "x"],
        vec!["clone", "-c", "protocol.ext.allow=always", &origin, "x"],
        vec!["fetch", &long, "origin"],
        vec!["fetch", &short, "origin"],
        vec!["pull", "ext::sh -c x"],
        vec!["fetch", "http://example.invalid/x"],
    ] {
        let r = s.gm(&args);
        assert!(matches!(r.code, 2 | 9), "{args:?}: {} {}", r.code, r.stdout);
    }
    assert!(!mark.exists());
    // The usual options still work.
    s.gm(&[
        "clone",
        "--depth",
        "1",
        "-b",
        "main",
        "-c",
        "core.autocrlf=input",
        &origin,
        "copy",
    ])
    .ok();
    s.gm(&["fetch", "--prune", "origin"]).ok();
    s.gm(&["fetch", &origin, "main"]).ok();
}

#[test]
fn ssh_addresses_with_a_user_name_are_not_credentials() {
    let (s, _) = Sandbox::with_origin();
    s.gm(&[
        "backup",
        "add",
        "ssh",
        "ssh://git@example.invalid:29418/me/project",
        "--visibility",
        "private",
    ])
    .ok();
    let v = s.gm(&["backup", "list"]).ok();
    assert!(v.to_string().contains("ssh://git@example.invalid:29418/me/project"));
    s.gm(&["backup", "add", "bad", "ssh://git:hunter22@example.invalid/x"])
        .fails(2, "invalid_url");
}

#[test]
fn every_helper_name_that_git_accepts_is_checked() {
    let (s, _) = Sandbox::with_origin();
    for url in ["foo+bar::x", "a.b::x", "foo-bar::x", "ext::sh -c id"] {
        s.gm(&["backup", "add", "x", url]).fails(2, "invalid_url");
    }
}

#[test]
fn a_mismatched_confirmation_says_so() {
    let (s, _) = Sandbox::with_origin();
    s.git(&["commit", "-q", "--amend", "-m", "other"]);
    let v = s
        .gm(&["push", "--force-with-lease", "--confirm", "plan-0000"])
        .fails(4, "confirmation_required");
    assert_eq!(v["error"]["details"]["stale_confirmation"], true, "{v:#}");
}

#[test]
fn messages_name_the_program_that_was_started() {
    let s = Sandbox::new();
    let run = |exe: &str| -> Run {
        s.command(exe, Path::new(&s.work()))
            .args(["--json", "push"])
            .output()
            .unwrap()
            .into()
    };
    s.git(&["init", "-q"]);
    let long = run(env!("CARGO_BIN_EXE_gmulti"));
    assert!(!long.stdout.contains("`gm "), "{}", long.stdout);
}
