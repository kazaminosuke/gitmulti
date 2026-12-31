//! Backups and purges: what was saved must be usable, and what was purged must stay away.

mod common;
use common::*;
use std::fs;
use std::path::{Path, PathBuf};

fn plan(v: &serde_json::Value) -> String {
    v["error"]["details"]["plan"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("no plan: {v:#}"))
        .to_owned()
}

fn bundles(store: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(store)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "bundle"))
        .collect();
    v.sort();
    v
}

/// Pushes a file, takes it out again and purges it. Returns its commit.
fn purge(s: &Sandbox, text: &str) -> String {
    let leaked = s.commit("customers.txt", text);
    s.gm(&["push"]).ok();
    s.git(&["reset", "-q", "--hard", "HEAD~1"]);
    s.commit("b.txt", "clean\n");
    let id = plan(&s.gm(&["push", "--purge-sensitive"]).fails(4, "confirmation_required"));
    s.gm(&["push", "--purge-sensitive", "--confirm", &id]).ok();
    leaked
}

#[test]
fn a_shallow_clone_is_no_base_for_a_backup_or_a_purge() {
    let (s, origin) = Sandbox::with_origin();
    s.commit("b.txt", "two\n");
    s.gm(&["push"]).ok();
    let before = s.refs(&origin);
    s.backup_key();
    s.git(&["clone", "-q", "--depth", "1", &format!("file://{origin}"), "shallow"]);
    let dir = s.work().join("shallow");
    s.gm_at(&dir, &["backup", "create"]).fails(1, "backup_failed");
    s.git_at(&dir, &["commit", "-q", "--amend", "-m", "other"]);
    let r = s.gm_at(&dir, &["push", "--purge-sensitive"]);
    assert_ne!(r.code, 0);
    if let Some(id) = r.json()["error"]["details"]["plan"]["id"].as_str() {
        assert_ne!(s.gm_at(&dir, &["push", "--purge-sensitive", "--confirm", id]).code, 0);
    }
    assert_eq!(s.refs(&origin), before);
}

#[test]
fn purged_content_cannot_return_in_another_commit() {
    let (s, origin) = Sandbox::with_origin();
    s.backup_key();
    let leaked = purge(&s, "customer-list-0815\n");
    let blob = s.git(&["rev-parse", &format!("{leaked}:customers.txt")]);
    let before = s.refs(&origin);

    s.git(&["cherry-pick", &leaked]);
    let v = s.gm(&["push"]).fails(5, "tainted_history");
    assert_eq!(s.refs(&origin), before);
    assert!(
        v["error"]["hint"].as_str().unwrap().contains("history release"),
        "{v:#}"
    );

    // The user can see what is blocked and allow it again with a reason.
    let v = s.gm(&["history", "purged"]).ok();
    assert_eq!(v["data"]["purged"][0]["files"][&blob], "customers.txt");
    s.gm(&["history", "release", &blob, "--reason", "x"]).fails(2, "usage");
    s.gm(&["history", "release", "0000000", "--reason", "it was a sample file"])
        .fails(14, "not_found");
    s.gm(&["push"]).fails(5, "tainted_history");
    s.gm(&["history", "release", &blob[..12], "--reason", "it was a sample file"])
        .ok();
    s.gm(&["push"]).ok();
    // The old commit itself is still blocked.
    s.gm(&["push", "origin", &format!("{leaked}:refs/heads/old")])
        .fails(5, "tainted_history");
}

/// Another program can bring the old history back to the primary, and an old backup still has it.
#[test]
fn purged_history_spreads_neither_from_the_primary_nor_from_a_backup() {
    let (s, origin) = Sandbox::with_origin();
    s.backup_key();
    let old = s.bare("old.git");
    let leaked = purge(&s, "customer-list-0815\n");
    s.git(&["push", "-q", &old, &format!("{leaked}:refs/heads/main")]);
    s.git(&["push", "-qf", "origin", &format!("{leaked}:refs/heads/main")]);
    let fresh = s.bare("fresh.git");
    s.gm(&["backup", "add", "fresh", &fresh]).ok();
    s.gm(&["sync"]).fails(5, "tainted_history");
    assert!(s.refs(&fresh).is_empty());

    // An ordinary forced push would save the old history in a rescue ref.
    let before = s.refs(&origin);
    let id = plan(&s.gm(&["push", "--force"]).fails(4, "confirmation_required"));
    s.gm(&["push", "--force", "--confirm", &id]).fails(5, "tainted_history");
    assert_eq!(s.refs(&origin), before);

    s.gm(&["backup", "add", "old", &old]).ok();
    let new = s.bare("new.git");
    s.git(&["remote", "set-url", "origin", &new]);
    s.gm(&["primary", "rebuild", "--from", "old"])
        .fails(5, "tainted_history");
    assert!(s.refs(&new).is_empty());
}

/// Nobody scanned what other programs sent to the primary or to a backup.
#[test]
fn secrets_spread_neither_from_the_primary_nor_from_a_backup() {
    let (s, _) = Sandbox::with_origin();
    s.commit("key.txt", &format!("token = {}\n", fake_token()));
    s.git(&["push", "-q", "origin", "main"]);
    let mirror = s.bare("mirror.git");
    s.gm(&["backup", "add", "mirror", &mirror]).ok();
    s.gm(&["sync"]).fails(11, "partial_failure");
    assert!(s.refs(&mirror).is_empty());

    s.git(&["push", "-q", &mirror, "main"]);
    let new = s.bare("new.git");
    s.git(&["remote", "set-url", "origin", &new]);
    s.gm(&["primary", "rebuild", "--from", "mirror"])
        .fails(5, "secrets_detected");
    assert!(s.refs(&new).is_empty());
}

#[test]
fn a_damaged_purge_record_never_lifts_the_protection() {
    let (s, origin) = Sandbox::with_origin();
    s.backup_key();
    let leaked = purge(&s, "customer-list-0815\n");
    let before = s.refs(&origin);
    let mut files = vec![];
    fn find(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in fs::read_dir(dir).unwrap().flatten() {
            if e.path().is_dir() {
                find(&e.path(), out);
            } else if e.file_name().to_string_lossy().starts_with("purged-commits") {
                out.push(e.path());
            }
        }
    }
    find(&s.path("home/.local/state"), &mut files);
    assert_eq!(files.len(), 2, "{files:?}");
    let old = format!("{leaked}:refs/heads/old");
    let push = ["push", "origin", old.as_str()];
    // One damaged copy is not enough to lose the record.
    for broken in &files {
        let good = fs::read(broken).unwrap();
        fs::write(broken, "{").unwrap();
        assert_ne!(s.gm(&push).code, 0);
        fs::write(broken, good).unwrap();
        fs::remove_file(broken).unwrap();
        s.gm(&push).fails(5, "tainted_history");
        fs::write(broken, fs::read(files.iter().find(|f| *f != broken).unwrap()).unwrap()).unwrap();
    }
    for f in &files {
        fs::write(f, "{").unwrap();
    }
    s.gm(&push).fails(2, "invalid_config");
    assert_eq!(s.refs(&origin), before);
}

#[test]
fn a_purge_says_when_its_backup_cannot_be_read() {
    let (s, _) = Sandbox::with_origin();
    s.backup_key();
    s.commit("customers.txt", "customer-list-0815\n");
    s.gm(&["push"]).ok();
    s.git(&["reset", "-q", "--hard", "HEAD~1"]);
    let v = s.gm(&["push", "--purge-sensitive"]).fails(4, "confirmation_required");
    assert_eq!(v["error"]["details"]["plan"]["backup_verifiable"], false, "{v:#}");
    let id = plan(&v);
    let v = s.gm(&["push", "--purge-sensitive", "--confirm", &id]).ok();
    let actions = v["data"]["push"]["purge_report"]["required_actions"].to_string();
    assert!(actions.contains("decrypt"), "{actions}");
}

#[test]
fn notes_and_stashes_survive_a_backup() {
    let (s, _) = Sandbox::with_origin();
    let key = s.backup_key().to_string_lossy().into_owned();
    s.git(&["notes", "add", "-m", "a note"]);
    for n in ["first", "second"] {
        fs::write(s.work().join("a.txt"), n).unwrap();
        s.git(&["stash", "push", "-q", "-m", n]);
    }
    let v = s.gm(&["backup", "create"]).ok();
    let file = v["data"]["file"].as_str().unwrap().to_owned();
    let id = v["data"]["id"].as_str().unwrap().to_owned();
    let v = s.gm(&["backup", "verify", &id, "--identity-file", &key]).ok();
    assert_eq!(v["data"]["restorable"], true);
    s.gm(&["restore", "--from-file", &file, "--to", "new", "--identity-file", &key])
        .ok();
    let new = s.work().join("new");
    assert_eq!(s.git_at(&new, &["notes", "show"]), "a note");
    let list = s.git_at(&new, &["stash", "list"]);
    assert_eq!(list.lines().count(), 2, "{list}");
    assert_eq!(s.git_at(&new, &["show", "stash@{1}:a.txt"]), "first");
}

#[test]
fn old_bundles_stay_when_only_they_have_a_commit() {
    let (s, _) = Sandbox::with_origin();
    s.gm(&["config", "set", "--global", "backup.keep_bundles", "2"]).ok();
    let good = s.commit("good.txt", "good\n");
    s.gm(&["push"]).ok();
    s.gm(&["backup", "add", "cloud", "rclone-bundle://enc/demo"]).ok();
    s.gm(&["sync"]).ok();
    // The primary is rewritten by mistake, and nobody notices for many synchronisations.
    s.git(&["reset", "-q", "--hard", "HEAD~1"]);
    s.commit("bad.txt", "0\n");
    s.git(&["push", "-qf", "origin", "main"]);
    let mut last = serde_json::Value::Null;
    for i in 1..6 {
        s.commit("bad.txt", &format!("{i}\n"));
        s.git(&["push", "-q", "origin", "main"]);
        last = s.gm(&["sync"]).ok();
    }
    let store = s.path("home/rclone/enc/demo");
    let left = bundles(&store);
    let holds = |b: &PathBuf| s.git(&["bundle", "list-heads", &b.to_string_lossy()]).contains(&good);
    assert!(left.iter().any(holds), "the good history is gone");
    // Bundles that the newer ones contain do go, and gm says so.
    assert!(left.len() < 6, "{left:?}");
    assert!(
        last["data"]["targets"][0]["warnings"].to_string().contains("deleted"),
        "{last:#}"
    );
    for b in &left {
        assert!(Path::new(&format!("{}.json", b.display())).exists());
    }
}

#[test]
fn a_lost_or_damaged_manifest_is_rebuilt() {
    let (s, _) = Sandbox::with_origin();
    s.gm(&["backup", "add", "cloud", "rclone-bundle://enc/demo"]).ok();
    s.gm(&["sync"]).ok();
    let store = s.path("home/rclone/enc/demo");
    let manifest = store.join("gm-manifest.json");
    for content in [Some(""), Some("{\"version\":1,\"bun"), None] {
        let c = s.commit("n.txt", &format!("{content:?}\n"));
        s.git(&["push", "-q", "origin", "main"]);
        match content {
            Some(t) => fs::write(&manifest, t).unwrap(),
            None => fs::remove_file(&manifest).unwrap(),
        }
        let before = bundles(&store).len();
        s.gm(&["sync"]).ok();
        let m: serde_json::Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
        assert_eq!(m["bundles"].as_array().unwrap().len(), before + 1);
        assert_eq!(m["bundles"][before]["refs"]["refs/heads/main"], c);
    }
    // Bundles of older versions have no record of their own.
    for b in bundles(&store) {
        fs::remove_file(format!("{}.json", b.display())).unwrap();
    }
    fs::remove_file(&manifest).unwrap();
    s.gm(&["restore", "--from-remote", "cloud", "--to", "copy"]).ok();
    assert_eq!(
        s.git_at(&s.work().join("copy"), &["rev-parse", "HEAD"]),
        s.git(&["rev-parse", "main"])
    );
}

#[test]
fn a_manifest_that_another_computer_overwrote_loses_nothing() {
    let (s, origin) = Sandbox::with_origin();
    s.gm(&["backup", "add", "cloud", "rclone-bundle://enc/demo"]).ok();
    s.gm(&["sync"]).ok();
    let manifest = s.path("home/rclone/enc/demo/gm-manifest.json");
    let old = fs::read(&manifest).unwrap();
    let newest = s.commit("b.txt", "two\n");
    s.git(&["push", "-q", "origin", "main"]);
    s.gm(&["sync"]).ok();
    // The other computer read the manifest before this synchronisation and writes it now.
    fs::write(&manifest, old).unwrap();
    s.gm(&["restore", "--from-remote", "cloud", "--to", "copy"]).ok();
    assert_eq!(s.git_at(&s.work().join("copy"), &["rev-parse", "HEAD"]), newest);
    assert_eq!(s.refs(&origin)["refs/heads/main"], newest);
}

/// A primary with two branches and a tag, copied to a Git mirror and to storage.
fn with_two_backups() -> (Sandbox, String, String) {
    let (s, origin) = Sandbox::with_origin();
    let mirror = s.bare("mirror.git");
    s.gm(&["backup", "add", "mirror", &mirror]).ok();
    s.gm(&["backup", "add", "cloud", "rclone-bundle://enc/demo"]).ok();
    s.git(&["checkout", "-q", "-b", "topic"]);
    s.commit("t.txt", "topic\n");
    s.git(&["tag", "-a", "v1", "-m", "release"]);
    s.git(&["checkout", "-q", "main"]);
    s.gm(&["push", "origin", "main", "topic", "v1"]).ok();
    s.gm(&["sync"]).ok();
    (s, origin, mirror)
}

#[test]
fn a_lost_primary_is_rebuilt_with_every_branch() {
    let (s, origin, _) = with_two_backups();
    let expected = s.refs(&origin);
    assert_eq!(expected.len(), 3);
    // Only the backups are left, not even a full clone.
    s.git(&["branch", "-D", "topic"]);
    s.git(&["tag", "-d", "v1"]);
    fs::remove_dir_all(&origin).unwrap();
    for (i, from) in ["cloud", "mirror"].into_iter().enumerate() {
        let new = s.bare(&format!("new{i}.git"));
        s.git(&["remote", "set-url", "origin", &new]);
        let v = s.gm(&["primary", "rebuild", "--from", from, "--dry-run"]).ok();
        assert_eq!(v["data"]["changes"].as_array().unwrap().len(), 3);
        assert!(s.refs(&new).is_empty());
        let v = s.gm(&["primary", "rebuild", "--from", from]).ok();
        assert_eq!(v["data"]["verified"], true);
        assert_eq!(s.refs(&new), expected);
        assert!(s.git(&["for-each-ref", "refs/gm/rebuild/"]).is_empty());
        // It can be repeated, and everything works as before.
        s.gm(&["primary", "rebuild", "--from", from]).ok();
        s.gm(&["sync"]).ok();
    }
}

#[test]
fn a_rebuild_never_replaces_anything() {
    let (s, origin, _) = with_two_backups();
    s.git(&["commit", "-q", "--amend", "-m", "other"]);
    s.git(&["push", "-qf", "origin", "main"]);
    let before = s.refs(&origin);
    let v = s.gm(&["primary", "rebuild", "--from", "cloud"]).fails(1, "rejected");
    assert!(v["error"]["message"].as_str().unwrap().contains("refs/heads/main"));
    assert_eq!(s.refs(&origin), before);
    let mirror = s.path("mirror.git").to_string_lossy().into_owned();
    s.git(&["remote", "set-url", "origin", &mirror]);
    s.gm(&["primary", "rebuild", "--from", "mirror"]).fails(1, "rejected");
}

#[test]
fn a_git_remote_restores_into_a_new_directory() {
    let (s, origin, mirror) = with_two_backups();
    let expected = s.refs(&origin);
    for (i, from) in [mirror.as_str(), "mirror"].into_iter().enumerate() {
        let to = format!("copy{i}");
        s.gm(&["restore", "--from-remote", from, "--to", &to]).ok();
        let copy = s.work().join(&to);
        for (name, oid) in &expected {
            assert_eq!(&s.git_at(&copy, &["rev-parse", name]), oid, "{name}");
        }
        assert_eq!(fs::read_to_string(copy.join("a.txt")).unwrap(), "one\n");
        assert!(s.git_at(&copy, &["for-each-ref", "refs/gm/"]).is_empty());
    }
    s.gm(&["restore", "--from-remote", "mirror", "--to", "copy0"])
        .fails(1, "rejected");
}

#[test]
fn a_finding_that_only_the_primary_has_can_be_accepted() {
    let (s, _) = Sandbox::with_origin();
    let mirror = s.bare("mirror.git");
    s.gm(&["backup", "add", "mirror", &mirror]).ok();
    // Somebody pushed it to the primary without gm, from another computer.
    s.git(&["checkout", "-q", "-b", "elsewhere"]);
    s.commit("sample.txt", &format!("{}\n", fake_token()));
    s.git(&["push", "-q", "origin", "elsewhere"]);
    s.git(&["checkout", "-q", "main"]);
    s.git(&["branch", "-D", "elsewhere"]);
    s.git(&["update-ref", "-d", "refs/remotes/origin/elsewhere"]);
    let v = s.gm(&["sync"]).fails(11, "partial_failure");
    let finding = v["data"]["targets"][0]["error"]["details"]["findings"][0]["fingerprint"]
        .as_str()
        .unwrap()
        .to_owned();
    s.gm(&["scan", "allow", &finding, "--reason", "a sample in the documentation"])
        .ok();
    s.gm(&["sync"]).ok();
    assert!(s.refs(&mirror).contains_key("refs/heads/elsewhere"));
}

#[test]
fn a_target_can_wait_for_an_explicit_sync() {
    let (s, _) = Sandbox::with_origin();
    let mirror = s.bare("mirror.git");
    s.gm(&["backup", "add", "mirror", &mirror, "--after-push", "false"])
        .ok();
    let c = s.commit("b.txt", "two\n");
    let v = s.gm(&["push"]).ok();
    let t = &v["data"]["sync"]["targets"][0];
    assert_eq!(t["status"], "deferred");
    assert!(t["warnings"].to_string().contains("sync mirror"));
    assert!(s.refs(&mirror).is_empty());
    assert!(s.gm(&["doctor"]).json().to_string().contains("not synchronised since"));
    // A deferred target counts as unfinished work.
    s.gm(&["sync", "--retry-failed"]).ok();
    assert_eq!(s.refs(&mirror)["refs/heads/main"], c);

    // The user's own interval also delays only what follows a push.
    s.gm(&["backup", "add", "second", &s.bare("second.git")]).ok();
    s.gm(&["sync"]).ok();
    s.gm(&[
        "config",
        "set",
        "--global",
        "providers.generic.min_sync_interval_secs",
        "3600",
    ])
    .ok();
    s.commit("c.txt", "three\n");
    let v = s.gm(&["push"]).ok();
    assert_eq!(v["data"]["sync"]["targets"][0]["status"], "deferred");
    assert_eq!(v["data"]["sync"]["targets"][1]["status"], "deferred");
    assert_eq!(s.gm(&["sync"]).ok()["data"]["targets"][1]["status"], "synced");
}

#[test]
fn a_force_push_killed_at_any_moment_loses_nothing() {
    use std::os::unix::process::CommandExt;
    use std::time::{Duration, Instant};
    let mut replaced = 0;
    let mut whole = Duration::from_millis(400);
    for step in 0..=10u32 {
        let (s, origin) = Sandbox::with_origin();
        let old = s.commit("b.txt", "two\n");
        s.gm(&["push"]).ok();
        s.git(&["reset", "-q", "--hard", "HEAD~1"]);
        let new = s.commit("c.txt", "three\n");
        let args = ["push", "--force-with-lease"];
        let id = plan(&s.gm(&args).fails(4, "confirmation_required"));
        let start = Instant::now();
        let mut child = s
            .command(env!("CARGO_BIN_EXE_gm"), &s.work())
            .args(args)
            .args(["--confirm", &id])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .process_group(0)
            .spawn()
            .unwrap();
        if step == 0 {
            // The first run shows how long it takes here.
            assert!(child.wait().unwrap().success());
            whole = start.elapsed();
        } else {
            std::thread::sleep(whole * step / 10);
            // The whole group, like a closed terminal or a power failure.
            let _ = std::process::Command::new("kill")
                .args(["-9", "--", &format!("-{}", child.id())])
                .stderr(std::process::Stdio::null())
                .status();
            child.wait().unwrap();
        }
        let refs = s.refs(&origin);
        if refs["refs/heads/main"] == new {
            replaced += 1;
            assert!(
                refs.iter().any(|(n, o)| n.contains("gm-rescue/") && *o == old),
                "step {step}: {refs:?}"
            );
            assert!(
                s.git(&["for-each-ref", "refs/gm/rescue/"]).contains(&old),
                "step {step}"
            );
        } else {
            assert_eq!(refs["refs/heads/main"], old);
        }
        // The next command works and the interrupted one is known.
        s.gm(&["history"]).ok();
        s.git(&["fsck", "--connectivity-only"]);
    }
    assert!(replaced > 0);
}

#[test]
fn two_clones_can_use_the_same_storage_at_once() {
    let (s, origin) = Sandbox::with_origin();
    s.git(&["clone", "-q", &origin, &s.path("second").to_string_lossy()]);
    let second = s.path("second");
    for dir in [s.work(), second.clone()] {
        s.gm_at(&dir, &["backup", "add", "cloud", "rclone-bundle://enc/demo"])
            .ok();
    }
    let store = s.path("home/rclone/enc/demo");
    for round in 0..4 {
        let c = s.commit("n.txt", &format!("{round}\n"));
        s.git(&["push", "-q", "origin", "main"]);
        let (a, b) = (s.work(), second.clone());
        std::thread::scope(|t| {
            let runs = [t.spawn(|| s.gm_at(&a, &["sync"])), t.spawn(|| s.gm_at(&b, &["sync"]))];
            for r in runs {
                r.join().unwrap().ok();
            }
        });
        // Whoever wrote the manifest last, every stored bundle is usable.
        let copy = format!("copy{round}");
        s.gm(&["restore", "--from-remote", "cloud", "--to", &copy]).ok();
        assert_eq!(s.git_at(&s.work().join(&copy), &["rev-parse", "HEAD"]), c);
        fs::remove_dir_all(s.work().join(copy)).unwrap();
        s.gm(&["sync"]).ok();
        let m: serde_json::Value = serde_json::from_slice(&fs::read(store.join("gm-manifest.json")).unwrap()).unwrap();
        assert!(!m["bundles"].as_array().unwrap().is_empty());
    }
}

#[test]
fn an_interrupted_synchronisation_is_written_down_and_goes_on_later() {
    use std::time::Duration;
    let (s, _) = Sandbox::with_origin();
    let (fast, slow) = (s.bare("fast.git"), s.bare("slow.git"));
    let (started, late) = (s.path("started"), s.path("late"));
    s.hook(
        &slow,
        "pre-receive",
        &format!(
            "#!/bin/sh\n[ ! -e '{0}' ] || exit 0\necho x > '{0}'\nsleep 3\necho x > '{1}'\n",
            started.display(),
            late.display()
        ),
    );
    s.gm(&["backup", "add", "fast", &fast]).ok();
    s.gm(&["backup", "add", "slow", &slow]).ok();
    let child = s
        .command(env!("CARGO_BIN_EXE_gm"), &s.work())
        .args(["--json", "sync"])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    while !started.exists() || s.refs(&fast).is_empty() {
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(500));
    let kill = std::process::Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status();
    assert!(kill.unwrap().success());
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(11));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let [a, b] = [0, 1].map(|i| &v["data"]["targets"][i]);
    assert_eq!(
        (&a["status"], &b["status"]),
        (&"synced".into(), &"failed".into()),
        "{v}"
    );
    assert_eq!(b["error"]["code"], "cancelled");
    // The transfer ended with gm.
    std::thread::sleep(Duration::from_millis(3200));
    assert!(!late.exists() && s.refs(&slow).is_empty());
    let v = s.gm(&["sync", "--retry-failed"]).ok();
    assert_eq!(v["data"]["targets"].as_array().unwrap().len(), 1);
    assert_eq!(s.refs(&slow), s.refs(&fast));
}
