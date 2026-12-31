//! Pushes: plan, confirmation, rescue refs, leases, limits and purging.

mod common;
use common::*;
use std::fs;
use std::path::Path;

fn plan(v: &serde_json::Value) -> String {
    v["error"]["details"]["plan"]["id"]
        .as_str()
        .expect("plan id")
        .to_owned()
}

#[test]
fn plain_push_sets_upstream_and_reports_json() {
    let (s, origin) = Sandbox::with_origin();
    assert_eq!(s.git(&["rev-parse", "--abbrev-ref", "main@{upstream}"]), "origin/main");
    let c = s.commit("b.txt", "two\n");
    let v = s.gm(&["push"]).ok();
    assert_eq!(
        (v["schema"].as_str(), v["command"].as_str()),
        (Some("gm/v1"), Some("push"))
    );
    let p = &v["data"]["push"];
    assert_eq!(p["verified"], true);
    assert_eq!(p["plan"]["destructive"], false);
    assert_eq!(p["plan"]["changes"][0]["new"], c);
    assert_eq!(s.refs(&origin)["refs/heads/main"], c);
    assert_eq!(s.gm(&["push"]).ok()["data"]["push"]["up_to_date"], true);
}

#[test]
fn dry_run_changes_nothing() {
    let (s, origin) = Sandbox::with_origin();
    let before = s.refs(&origin);
    s.commit("b.txt", "two\n");
    let v = s.gm(&["push", "--dry-run"]).ok();
    assert_eq!(v["data"]["push"]["dry_run"], true);
    assert_eq!(s.refs(&origin), before);
    assert_eq!(
        s.gm(&["history"]).ok()["data"]["operations"].as_array().unwrap().len(),
        1
    );
}

#[test]
fn non_fast_forward_is_refused_without_force() {
    let (s, origin) = Sandbox::with_origin();
    let before = s.refs(&origin);
    s.git(&["commit", "-q", "--amend", "-m", "other"]);
    s.gm(&["push"]).fails(1, "rejected");
    assert_eq!(s.refs(&origin), before);
}

/// Git's own advice is a `git push`, which would go around the scan.
#[test]
fn a_push_without_a_destination_advises_gm_and_not_git() {
    let (s, _) = Sandbox::with_origin();
    let hint = |args: &[&str]| {
        let v = s.gm(args).fails(1, "git_failed");
        v["error"]["hint"].as_str().unwrap_or("").to_owned()
    };
    s.git(&["checkout", "-q", "-b", "new"]);
    assert!(hint(&["push"]).contains("`gm push -u <remote> <branch>`"));
    s.git(&["branch", "-q", "--set-upstream-to", "origin/main"]);
    assert!(hint(&["push"]).contains("`gm push <remote> HEAD:"));
    s.git(&["checkout", "-q", "--detach"]);
    assert!(hint(&["push"]).contains("`gm push <remote> HEAD:"));
    assert!(hint(&["push", "origin", "nothing"]).contains("no local branch"));
}

#[test]
fn force_push_needs_confirmation_even_without_a_terminal_and_keeps_the_old_commits() {
    let (s, origin) = Sandbox::with_origin();
    let old = s.commit("b.txt", "two\n");
    s.gm(&["push"]).ok();
    s.git(&["reset", "-q", "--hard", "HEAD~1"]);
    let new = s.commit("c.txt", "three\n");

    for args in [
        vec!["push", "--force"],
        vec!["push", "--force", "--non-interactive"],
        vec!["push", "--force", "--confirm", "0000000000000000"],
    ] {
        s.gm(&args).fails(4, "confirmation_required");
    }
    assert_eq!(s.refs(&origin)["refs/heads/main"], old);

    let id = plan(&s.gm(&["push", "--force-with-lease"]).fails(4, "confirmation_required"));
    let v = s.gm(&["push", "--force-with-lease", "--confirm", &id]).ok();
    let op = v["data"]["push"]["operation"]["id"].as_str().unwrap().to_owned();
    let refs = s.refs(&origin);
    assert_eq!(refs["refs/heads/main"], new);
    assert_eq!(refs[&format!("refs/heads/gm-rescue/{op}/main")], old);
    assert_eq!(s.git(&["rev-parse", &format!("refs/gm/rescue/{op}/heads/main")]), old);

    // Recovery goes to a new local branch and leaves the remote alone.
    let v = s.gm(&["restore", "--op", &op]).ok();
    let branch = v["data"]["branch"].as_str().unwrap();
    assert_eq!(s.git(&["rev-parse", branch]), old);
    assert_eq!(s.git(&["rev-parse", "main"]), new);
    assert_eq!(s.refs(&origin), refs);
    // An existing branch is never overwritten.
    s.git(&["branch", "taken", "main"]);
    s.gm(&["restore", "--op", &op, "--branch", "taken"])
        .fails(1, "rejected");
    assert_eq!(s.git(&["rev-parse", "taken"]), new);
}

#[test]
fn confirmation_expires_when_the_remote_moves() {
    let (s, origin) = Sandbox::with_origin();
    s.git(&["commit", "-q", "--amend", "-m", "rewritten"]);
    let id = plan(&s.gm(&["push", "--force"]).fails(4, "confirmation_required"));
    let other = s.path("other");
    s.git_at(s.root(), &["clone", "-q", &origin, &other.to_string_lossy()]);
    s.git_at(&other, &["commit", "-q", "--allow-empty", "-m", "someone else"]);
    s.git_at(&other, &["push", "-q", "origin", "main"]);
    let theirs = s.refs(&origin);
    s.gm(&["push", "--force", "--confirm", &id])
        .fails(4, "confirmation_required");
    assert_eq!(s.refs(&origin), theirs);
    // The bare lease compares with the last fetched state, as in Git.
    s.gm(&["push", "--force-with-lease"]).fails(7, "remote_changed");
}

/// The plan and the confirmation are about one commit. Git must not replace a newer one.
#[test]
fn a_commit_that_arrives_during_a_forced_push_is_not_replaced() {
    use std::os::unix::fs::PermissionsExt;
    let (s, origin) = Sandbox::with_origin();
    let theirs = s.commit("theirs.txt", "two\n");
    s.git(&["push", "-q", &origin, "main:refs/heads/theirs"]);
    s.git(&["reset", "-q", "--hard", "HEAD~1"]);
    s.git(&["commit", "-q", "--amend", "-m", "other"]);
    let id = plan(&s.gm(&["push", "--force"]).fails(4, "confirmation_required"));
    // Runs when gm has saved the old commits and has not replaced them yet.
    let hook = Path::new(&origin).join("hooks/post-receive");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(
        &hook,
        format!("#!/bin/sh\nexec git update-ref refs/heads/main {theirs}\n"),
    )
    .unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    s.gm(&["push", "--force", "--confirm", &id]).fails(7, "remote_changed");
    assert_eq!(s.refs(&origin)["refs/heads/main"], theirs);
}

#[test]
fn deleted_branches_and_tags_can_be_restored() {
    let (s, origin) = Sandbox::with_origin();
    s.git(&["checkout", "-q", "-b", "topic/x"]);
    let c = s.commit("t.txt", "topic\n");
    s.git(&["tag", "v1"]);
    s.gm(&["push", "origin", "topic/x", "v1"]).ok();
    s.git(&["checkout", "-q", "main"]);
    s.git(&["branch", "-qD", "topic/x"]);
    s.git(&["tag", "-d", "v1"]);
    let id = plan(
        &s.gm(&["push", "origin", "--delete", "topic/x", "v1"])
            .fails(4, "confirmation_required"),
    );
    let v = s
        .gm(&["push", "origin", "--delete", "topic/x", "v1", "--confirm", &id])
        .ok();
    let op = v["data"]["push"]["operation"]["id"].as_str().unwrap().to_owned();
    let refs = s.refs(&origin);
    assert!(!refs.contains_key("refs/heads/topic/x") && !refs.contains_key("refs/tags/v1"));
    assert_eq!(refs[&format!("refs/heads/gm-rescue/{op}/topic/x")], c);
    assert_eq!(refs[&format!("refs/tags/gm-rescue/{op}/v1")], c);
    s.gm(&["restore", "--op", &op]).fails(2, "usage");
    s.gm(&["restore", "--op", &op, "--ref", "topic/x", "--branch", "back"])
        .ok();
    assert_eq!(s.git(&["rev-parse", "back"]), c);
}

#[test]
fn commits_missing_locally_are_fetched_before_they_are_replaced() {
    let (s, origin) = Sandbox::with_origin();
    let other = s.path("other");
    s.git_at(s.root(), &["clone", "-q", &origin, &other.to_string_lossy()]);
    s.git_at(&other, &["commit", "-q", "--allow-empty", "-m", "unknown here"]);
    s.git_at(&other, &["push", "-q", "origin", "main"]);
    let unknown = s.refs(&origin)["refs/heads/main"].clone();
    s.git(&["commit", "-q", "--amend", "-m", "mine"]);
    let id = plan(&s.gm(&["push", "--force"]).fails(4, "confirmation_required"));
    let v = s.gm(&["push", "--force", "--confirm", &id]).ok();
    let op = v["data"]["push"]["operation"]["id"].as_str().unwrap();
    assert_eq!(
        s.git(&["rev-parse", &format!("refs/gm/rescue/{op}/heads/main")]),
        unknown
    );
}

#[test]
fn nothing_is_replaced_when_the_rescue_ref_cannot_be_created() {
    let (s, origin) = Sandbox::with_origin();
    s.hook(
        &origin,
        "update",
        "#!/bin/sh\ncase \"$1\" in refs/heads/gm-rescue/*) exit 1;; esac\n",
    );
    let before = s.refs(&origin);
    s.git(&["commit", "-q", "--amend", "-m", "rewritten"]);
    let id = plan(&s.gm(&["push", "--force"]).fails(4, "confirmation_required"));
    let v = s.gm(&["push", "--force", "--confirm", &id]).fails(1, "rescue_failed");
    assert_eq!(s.refs(&origin), before);
    let op = v["error"]["details"]["operation"].as_str().unwrap();
    assert_eq!(s.gm(&["history", "show", op]).ok()["data"]["status"], "failed");
    // The user can decide to keep the commits only locally; that is a different plan.
    s.gm(&["push", "--force", "--rescue", "local", "--confirm", &id])
        .fails(4, "confirmation_required");
    let id = plan(
        &s.gm(&["push", "--force", "--rescue", "local"])
            .fails(4, "confirmation_required"),
    );
    s.gm(&["push", "--force", "--rescue", "local", "--confirm", &id]).ok();
    assert!(s.refs(&origin).keys().all(|k| !k.contains("gm-rescue")));
}

#[test]
fn a_server_that_refuses_one_ref_is_a_partial_failure() {
    let (s, origin) = Sandbox::with_origin();
    s.hook(&origin, "update", "#!/bin/sh\n[ \"$1\" != refs/heads/locked ]\n");
    s.git(&["branch", "locked"]);
    s.git(&["branch", "open"]);
    let v = s.gm(&["push", "origin", "open", "locked"]).fails(11, "partial_failure");
    assert_eq!(v["error"]["details"]["updated"][0], "refs/heads/open");
    assert_eq!(v["error"]["details"]["refused"][0]["name"], "refs/heads/locked");
    let ops = s.gm(&["history"]).ok();
    assert_eq!(ops["data"]["operations"][0]["status"], "partial");
}

#[test]
fn large_pushes_are_split_without_rewriting_commits() {
    let (s, origin) = Sandbox::with_origin();
    s.gm(&[
        "config",
        "set",
        "--global",
        "providers.generic.max_push_bytes",
        "100000",
    ])
    .ok();
    let mut seed = 1u64;
    for i in 0..6 {
        // Incompressible content of about 30 kB for each commit.
        let data: String = (0..40_000)
            .map(|_| {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                char::from(33 + ((seed >> 40) % 90) as u8)
            })
            .collect();
        s.commit(&format!("big{i}.txt"), &data);
    }
    let v = s.gm(&["push"]).ok();
    assert!(v["data"]["push"]["parts"].as_u64().unwrap() > 1, "{v:#}");
    assert_eq!(s.refs(&origin)["refs/heads/main"], s.git(&["rev-parse", "HEAD"]));

    // One commit that is too large on its own cannot be split.
    s.gm(&["config", "set", "--global", "providers.generic.max_push_bytes", "20000"])
        .ok();
    let before = s.refs(&origin);
    let data: String = (0..60_000u32)
        .map(|i| char::from(33 + (i.wrapping_mul(2654435761) >> 20) as u8 % 90))
        .collect();
    fs::write(
        s.work().join("huge.bin"),
        data.chars().rev().collect::<String>() + &before["refs/heads/main"],
    )
    .unwrap();
    s.git(&["add", "-A"]);
    s.git(&["commit", "-qm", "huge"]);
    s.gm(&["config", "set", "--global", "providers.generic.max_push_bytes", "300"])
        .ok();
    s.gm(&["push"]).fails(10, "limit_exceeded");
    assert_eq!(s.refs(&origin), before);
}

#[test]
fn oversized_objects_are_refused_before_the_transfer() {
    let (s, origin) = Sandbox::with_origin();
    s.gm(&[
        "config",
        "set",
        "--global",
        "providers.generic.max_object_bytes",
        "1000",
    ])
    .ok();
    let before = s.refs(&origin);
    s.commit("big.txt", &"x".repeat(2000));
    s.commit("big.txt", "small again");
    let v = s.gm(&["push"]).fails(10, "limit_exceeded");
    assert!(v["error"]["message"].as_str().unwrap().contains("big.txt"));
    assert_eq!(s.refs(&origin), before);
}

#[test]
fn purge_makes_an_encrypted_backup_and_blocks_the_old_history() {
    let (s, origin) = Sandbox::with_origin();
    let mirror = s.bare("mirror.git");
    s.gm(&["backup", "add", "mirror", &mirror]).ok();
    // History that a scanner did not know about at the time.
    let marker = "customer-list-0815";
    let leaked = s.commit("customers.txt", marker);
    s.gm(&["push"]).ok();
    assert_eq!(s.refs(&mirror)["refs/heads/main"], leaked);
    s.git(&["branch", "old-copy"]);
    s.git(&["reset", "-q", "--hard", "HEAD~1"]);
    let clean = s.commit("b.txt", "clean\n");
    let before = s.refs(&origin);

    // Without a key there is no backup, so nothing happens.
    let id = plan(&s.gm(&["push", "--purge-sensitive"]).fails(4, "confirmation_required"));
    s.gm(&["push", "--purge-sensitive", "--confirm", &id])
        .fails(1, "backup_failed");
    assert_eq!(s.refs(&origin), before);

    let key = s.backup_key();
    let v = s.gm(&["push", "--purge-sensitive", "--confirm", &id]).ok();
    let report = &v["data"]["push"]["purge_report"];
    assert_eq!(report["removed_commits"], 1);
    assert_eq!(report["local_refs"][0], "refs/gm/primary/heads/main");
    assert_eq!(report["other_targets"][0]["contains_removed_commits"], true);
    assert!(report["required_actions"][0].as_str().unwrap().contains("Revoke"));
    assert!(v["data"]["sync"].is_null());
    let refs = s.refs(&origin);
    assert_eq!(refs["refs/heads/main"], clean);
    assert_eq!(refs.len(), 1, "no rescue ref may exist: {refs:?}");
    assert_eq!(s.refs(&mirror)["refs/heads/main"], leaked);

    // The backup is encrypted, private, and really contains the old commit.
    let backup = report["encrypted_backup"].as_str().unwrap();
    s.assert_not_stored(marker);
    s.gm(&["backup", "verify", backup]).fails(3, "keyring_unavailable");
    s.gm(&["backup", "verify", backup, "--identity-file", &key.to_string_lossy()])
        .ok();

    // The old history cannot come back by accident.
    s.gm(&["push", "origin", "old-copy"]).fails(5, "tainted_history");
    s.gm(&["push", &mirror, "old-copy"]).fails(5, "tainted_history");
    let v = s.gm(&["sync"]).fails(11, "partial_failure");
    assert_eq!(v["data"]["targets"][0]["error"]["code"], "tainted_history");
    assert_eq!(s.refs(&mirror).len(), 1);

    // The backup target is cleaned the same way.
    let id = plan(
        &s.gm(&["push", "mirror", "--purge-sensitive", "main"])
            .fails(4, "confirmation_required"),
    );
    s.gm(&["push", "mirror", "--purge-sensitive", "main", "--confirm", &id])
        .ok();
    assert_eq!(s.refs(&mirror)["refs/heads/main"], clean);
    s.gm(&["sync"]).ok();
}

#[test]
fn a_backup_restores_after_the_clone_is_gone() {
    let (s, _) = Sandbox::with_origin();
    let key = s.backup_key();
    let head = s.commit("b.txt", "two\n");
    s.git(&["tag", "v1"]);
    let v = s.gm(&["backup", "create", "--reason", "test"]).ok();
    let file = v["data"]["file"].as_str().unwrap().to_owned();
    assert_eq!(v["data"]["verified"], "written");
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    fs::remove_dir_all(s.work()).unwrap();
    fs::create_dir(s.work()).unwrap();
    let key = key.to_string_lossy().into_owned();
    s.gm(&["restore", "--from-file", &file, "--to", "new", "--identity-file", &key])
        .ok();
    let new = s.work().join("new");
    assert_eq!(s.git_at(&new, &["rev-parse", "HEAD"]), head);
    assert_eq!(s.git_at(&new, &["rev-parse", "v1"]), head);
    assert_eq!(fs::read_to_string(new.join("b.txt")).unwrap(), "two\n");
    // Existing data is never overwritten.
    s.gm(&["restore", "--from-file", &file, "--to", "new", "--identity-file", &key])
        .fails(1, "rejected");

    // A damaged file is detected.
    let mut data = fs::read(&file).unwrap();
    let n = data.len() / 2;
    data[n] ^= 1;
    fs::write(&file, data).unwrap();
    s.gm(&["restore", "--from-file", &file, "--to", "new2", "--identity-file", &key])
        .fails(1, "backup_failed");
}

#[test]
fn purging_a_deleted_branch_does_not_block_shared_history() {
    let (s, origin) = Sandbox::with_origin();
    s.backup_key();
    s.gm(&["backup", "add", "cloud", "rclone-bundle://enc/demo"]).ok();
    s.git(&["checkout", "-q", "-b", "leak"]);
    s.commit("p.txt", "personal data");
    s.gm(&["push", "origin", "leak"]).ok();
    s.git(&["checkout", "-q", "main"]);
    let args = ["push", "origin", "--purge-sensitive", "--delete", "leak"];
    let id = plan(&s.gm(&args).fails(4, "confirmation_required"));
    let v = s.gm(&[&args[..], &["--confirm", &id]].concat()).ok();
    let report = &v["data"]["push"]["purge_report"];
    assert_eq!(report["removed_commits"], 1);
    assert_eq!(report["remaining_remote_refs"].as_array().unwrap().len(), 0);
    assert!(report["required_actions"].to_string().contains("Older bundles"));
    s.commit("b.txt", "two\n");
    let v = s.gm(&["push"]).ok();
    assert!(
        v["warnings"].to_string().contains("older bundles still contain"),
        "{v:#}"
    );
    // The branch in the bundles is up to date, so this only removes the older ones.
    let v = s.gm(&["push", "cloud", "--purge-sensitive", "main"]).ok();
    assert!(v["warnings"].to_string().contains("deleted 1 older bundle"), "{v:#}");
    s.gm(&["push", "origin", "leak"]).fails(5, "tainted_history");
    assert!(!s.refs(&origin).contains_key("refs/heads/leak"));
}
