//! Backup targets: isolation of failures, retries, interruption and storage bundles.

mod common;
use common::*;
use std::fs;
use std::path::Path;
use std::time::Duration;

fn status(v: &serde_json::Value, target: &str) -> String {
    let list = v["data"]["targets"]
        .as_array()
        .or_else(|| v["data"]["sync"]["targets"].as_array())
        .unwrap();
    list.iter().find(|t| t["target"] == target).unwrap()["status"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// A busy computer needs time, so only a program that hangs reaches the limit.
fn wait_for(file: &Path) {
    for _ in 0..2400 {
        if file.exists() {
            return;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    panic!("{} did not appear", file.display());
}

#[test]
fn one_broken_target_does_not_stop_the_others() {
    let (s, origin) = Sandbox::with_origin();
    let good = s.bare("good.git");
    let bad = s.path("bad.git").to_string_lossy().into_owned();
    s.gm(&["backup", "add", "bad", &bad]).ok();
    s.gm(&["backup", "add", "good", &good]).ok();
    let c = s.commit("b.txt", "two\n");
    let v = s.gm(&["push"]).fails(11, "partial_failure");
    assert_eq!(v["data"]["push"]["verified"], true);
    assert_eq!(
        (status(&v, "bad").as_str(), status(&v, "good").as_str()),
        ("failed", "synced")
    );
    assert_eq!(s.refs(&origin)["refs/heads/main"], c);
    assert_eq!(s.refs(&good)["refs/heads/main"], c);

    let v = s.gm(&["sync", "--status"]).ok();
    assert_eq!(v["data"]["targets"][0]["live"], "unreachable");
    assert_eq!(v["data"]["targets"][1]["live"], "in_sync");

    // After the repair only the failed target runs again.
    s.bare("bad.git");
    let v = s.gm(&["sync", "--retry-failed"]).ok();
    assert_eq!(v["data"]["targets"].as_array().unwrap().len(), 1);
    assert_eq!(s.refs(&bad)["refs/heads/main"], c);
    assert!(
        s.gm(&["sync", "--retry-failed"]).ok()["data"]["targets"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_rewritten_primary_never_destroys_the_copy() {
    let (s, origin) = Sandbox::with_origin();
    let mirror = s.bare("mirror.git");
    s.gm(&["backup", "add", "mirror", &mirror]).ok();
    let old = s.commit("b.txt", "two\n");
    s.git(&["branch", "extra"]);
    s.gm(&["push", "origin", "main", "extra"]).ok();
    // Someone rewrites and deletes branches on the primary without gm.
    s.git(&["reset", "-q", "--hard", "HEAD~1"]);
    s.git(&["push", "-qf", "origin", "main"]);
    s.git(&["push", "-q", "origin", ":extra"]);
    let v = s.gm(&["sync"]).ok();
    let t = &v["data"]["targets"][0];
    assert_eq!(t["extra_refs"][0], "refs/heads/extra");
    let refs = s.refs(&mirror);
    assert_eq!(refs["refs/heads/main"], s.refs(&origin)["refs/heads/main"]);
    assert_eq!(refs["refs/heads/extra"], old);
    let op = t["operation"].as_str().unwrap();
    assert_eq!(refs[&format!("refs/heads/gm-rescue/{op}/main")], old);
    // Rescue refs are not reported as differences.
    let v = s.gm(&["sync", "--status"]).ok();
    assert_eq!(v["data"]["targets"][0]["live"], "in_sync");
    assert_eq!(v["data"]["targets"][0]["extra_refs"].as_array().unwrap().len(), 1);
}

#[test]
fn a_lost_or_empty_primary_leaves_backups_untouched() {
    let (s, origin) = Sandbox::with_origin();
    let mirror = s.bare("mirror.git");
    s.gm(&["backup", "add", "mirror", &mirror]).ok();
    s.gm(&["sync"]).ok();
    let before = s.refs(&mirror);
    fs::remove_dir_all(&origin).unwrap();
    s.gm(&["sync"]).fails(14, "not_found");
    s.bare("origin.git");
    s.gm(&["sync"]).fails(1, "rejected");
    assert_eq!(s.refs(&mirror), before);
    // The copy can bring the work back.
    let v = s
        .gm(&[
            "restore",
            "--from-remote",
            "mirror",
            "--ref",
            "main",
            "--branch",
            "back",
        ])
        .ok();
    assert_eq!(v["data"]["commit"], before["refs/heads/main"]);
}

#[test]
fn a_held_lock_refuses_a_second_operation() {
    let (s, origin) = Sandbox::with_origin();
    let mirror = s.bare("mirror.git");
    s.gm(&["backup", "add", "mirror", &mirror]).ok();
    // The server waits, so the first push is still running when the second starts.
    s.hook(
        &origin,
        "pre-receive",
        "#!/bin/sh\ntouch started\nwhile [ ! -e go ]; do sleep 0.05; done\n",
    );
    s.commit("b.txt", "two\n");
    let mut first = s
        .command(env!("CARGO_BIN_EXE_gm"), &s.work())
        .args(["push", "--json"])
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    wait_for(&Path::new(&origin).join("started"));
    s.gm(&["push"]).fails(7, "locked");
    s.gm(&["sync"]).fails(7, "locked");
    fs::write(Path::new(&origin).join("go"), "").unwrap();
    assert!(first.wait().unwrap().success());
    s.gm(&["push"]).ok();
}

#[test]
fn a_killed_process_is_detected_and_the_work_can_be_repeated() {
    let (s, _) = Sandbox::with_origin();
    let mirror = s.bare("mirror.git");
    s.gm(&["backup", "add", "mirror", &mirror]).ok();
    s.hook(
        &mirror,
        "pre-receive",
        "#!/bin/sh\ntouch started\nwhile [ ! -e go ]; do sleep 0.05; done\ntouch ended\nexit 1\n",
    );
    let c = s.commit("b.txt", "two\n");
    let mut child = s
        .command(env!("CARGO_BIN_EXE_gm"), &s.work())
        .args(["push", "--json"])
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    wait_for(&Path::new(&mirror).join("started"));
    child.kill().unwrap();
    child.wait().unwrap();
    let list = s.gm(&["backup", "list"]).ok();
    assert_eq!(list["data"]["targets"][0]["state"]["status"], "running");
    fs::remove_file(Path::new(&mirror).join("hooks/pre-receive")).unwrap();
    fs::write(Path::new(&mirror).join("go"), "").unwrap();
    wait_for(&Path::new(&mirror).join("ended"));
    let v = s.gm(&["sync", "--retry-failed"]).ok();
    assert!(v["warnings"][0].as_str().unwrap().contains("interrupted"), "{v:#}");
    assert_eq!(s.refs(&mirror)["refs/heads/main"], c);
    let ops = s.gm(&["history"]).ok();
    let states: Vec<&str> = ops["data"]["operations"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|o| o["status"].as_str())
        .collect();
    assert!(states.contains(&"interrupted"));
}

#[test]
fn network_failures_are_retryable_and_leave_no_change() {
    let (s, _) = Sandbox::with_origin();
    s.gm(&["config", "set", "--global", "network.retries", "0"]).ok();
    s.git(&["remote", "add", "far", "https://127.0.0.1:9/x.git"]);
    let v = s.gm(&["push", "far", "main"]).fails(8, "network");
    assert_eq!(v["error"]["retryable"], true);
    s.gm(&["fetch", "far"]).fails(8, "network");
}

#[test]
fn bundles_on_encrypted_storage_round_trip() {
    let (s, _) = Sandbox::with_origin();
    s.gm(&["backup", "add", "cloud", "rclone-bundle://enc/projects/demo"])
        .ok();
    let first = s.commit("b.txt", "two\n");
    s.git(&["tag", "-a", "v1", "-m", "release"]);
    let tag = s.git(&["rev-parse", "v1"]);
    let v = s.gm(&["push", "origin", "main", "v1"]).ok();
    assert_eq!(status(&v, "cloud"), "synced");
    assert_eq!(status(&s.gm(&["sync"]).ok(), "cloud"), "up_to_date");
    // A rewritten history adds a bundle and keeps the old one.
    s.git(&["commit", "-q", "--amend", "-m", "rewritten"]);
    s.git(&["push", "-qf", "origin", "main"]);
    s.gm(&["sync"]).ok();
    let store = s.path("home/rclone/enc/projects/demo");
    assert_eq!(
        fs::read_dir(&store)
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "bundle"))
            .count(),
        2
    );

    s.gm(&["restore", "--from-remote", "cloud", "--to", "copy"]).ok();
    let copy = s.work().join("copy");
    assert_eq!(s.git_at(&copy, &["rev-parse", "HEAD"]), s.git(&["rev-parse", "main"]));
    assert_eq!(s.git_at(&copy, &["rev-parse", "v1"]), tag);
    assert_ne!(s.git(&["rev-parse", "main"]), first);

    // A damaged download is refused.
    for e in fs::read_dir(&store)
        .unwrap()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "bundle"))
    {
        fs::write(e.path(), "broken").unwrap();
    }
    s.gm(&["restore", "--from-remote", "cloud", "--to", "copy2"])
        .fails(1, "backup_failed");
    // An unreachable service is a retryable failure.
    fs::write(s.path("home/rclone-offline"), "").unwrap();
    s.gm(&["config", "set", "--global", "network.retries", "0"]).ok();
    s.commit("c.txt", "three\n");
    let v = s.gm(&["push"]).fails(11, "partial_failure");
    assert_eq!(v["data"]["push"]["verified"], true);
    assert!(
        v["error"]["message"]
            .as_str()
            .unwrap()
            .contains("push to origin succeeded")
    );
    assert_eq!(v["data"]["sync"]["targets"][0]["error"]["code"], "network");
    // The next push has nothing new for the primary, but it repeats what failed.
    fs::remove_file(s.path("home/rclone-offline")).unwrap();
    let v = s.gm(&["push"]).ok();
    assert_eq!(v["data"]["push"]["up_to_date"], true);
    assert_eq!(status(&v, "cloud"), "synced");
}

#[test]
fn storage_without_encryption_does_not_count_as_private() {
    let (s, _) = Sandbox::with_origin();
    s.gm(&["backup", "add", "plain", "rclone-bundle://plain/demo"])
        .fails(12, "visibility_policy");
    s.gm(&["backup", "add", "none", "rclone-bundle://nosuch/demo"])
        .fails(14, "not_found");
}

#[test]
fn nothing_private_goes_to_a_public_target() {
    let (s, _) = Sandbox::with_origin();
    let public = s.bare("public.git");
    s.gm(&["backup", "add", "pub", &public, "--visibility", "public"])
        .fails(12, "visibility_policy");
    s.gm(&[
        "backup",
        "add",
        "pub",
        &public,
        "--visibility",
        "public",
        "--allow-public",
    ])
    .ok();
    s.gm(&["config", "set", "primary_visibility", "public"]).ok();
    s.gm(&["sync"]).ok();
    // A public-only network is refused without looking at any declaration.
    s.gm(&["config", "set", "primary_visibility", "private"]).ok();
    s.gm(&["provider", "enable", "gitopia"]).ok();
    s.gm(&["push", "gitopia://alice/demo", "main"])
        .fails(13, "dependency_missing");
    s.gm(&["backup", "add", "n", "gitopia://alice/demo"])
        .fails(12, "visibility_policy");
}

#[test]
fn every_enabled_target_follows_a_push_in_parallel() {
    let (s, _) = Sandbox::with_origin();
    let mut all = vec![];
    for n in 0..3 {
        let bare = s.bare(&format!("m{n}.git"));
        s.gm(&["backup", "add", &format!("m{n}"), &bare]).ok();
        // Each copy waits until all of them have started.
        s.hook(
            &bare,
            "pre-receive",
            "#!/bin/sh\ntouch ../started-$(basename \"$PWD\")\nn=0\n\
             while [ \"$(ls ../started-* | wc -l)\" -lt 3 ]; do n=$((n+1)); [ $n -gt 400 ] && exit 1; sleep 0.05; done\n",
        );
        all.push(bare);
    }
    let c = s.commit("b.txt", "two\n");
    let v = s.gm(&["push"]).ok();
    for (n, bare) in all.iter().enumerate() {
        assert_eq!(status(&v, &format!("m{n}")), "synced");
        assert_eq!(s.refs(bare)["refs/heads/main"], c);
    }
    // Without a difference nothing is sent: the hooks would record it.
    for n in 0..3 {
        fs::remove_file(s.path(&format!("started-m{n}.git"))).unwrap();
    }
    let v = s.gm(&["push"]).ok();
    assert_eq!(status(&v, "m0"), "up_to_date");
    assert!(!s.path("started-m0.git").exists());
}

#[test]
fn no_provider_leaves_out_the_synchronisation_after_a_push() {
    let (s, _) = Sandbox::with_origin();
    let v = s.gm(&["provider", "list"]).ok();
    for p in v["data"]["providers"].as_array().unwrap() {
        assert_eq!(p["pacing"]["after_push"], true, "{}", p["id"]);
        assert_eq!(p["pacing"]["min_interval_secs"], 0, "{}", p["id"]);
    }
}

#[test]
fn a_service_that_overwrites_another_copy_is_refused() {
    let (s, _) = Sandbox::with_origin();
    s.gm(&["provider", "enable", "gerrithub"]).ok();
    s.git(&["remote", "set-url", "origin", "git@github.com:Own/Demo.git"]);
    let gerrit = "https://review.gerrithub.io/a/own/demo";
    let v = s.gm(&["backup", "add", "review", gerrit]).fails(1, "rejected");
    assert!(v["error"]["cause"].as_str().unwrap().contains("the primary"), "{v:#}");
    // The other way round: GerritHub already updates the GitHub repository.
    s.git(&["remote", "set-url", "origin", gerrit]);
    s.gm(&["backup", "add", "hub", "https://github.com/own/demo"])
        .fails(1, "rejected");
    // A new primary must not write to the only copy that is left either.
    s.git(&["remote", "set-url", "origin", "https://example.invalid/own/demo"]);
    s.gm(&["backup", "add", "hub", "https://github.com/own/demo", "--allow-public"])
        .ok();
    s.git(&["remote", "set-url", "origin", gerrit]);
    let v = s
        .gm(&["primary", "rebuild", "--from", "hub", "--dry-run"])
        .fails(1, "rejected");
    assert!(
        v["error"]["cause"].as_str().unwrap().contains("the backup hub"),
        "{v:#}"
    );
}
