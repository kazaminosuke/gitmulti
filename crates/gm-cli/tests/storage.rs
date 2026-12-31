//! Storage without a Git server works like any other remote.

mod common;
use common::*;
use std::fs;

fn stored(s: &Sandbox, dir: &str) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(s.path("home/rclone/enc").join(dir))
        .unwrap()
        .map(|f| f.unwrap().file_name().into_string().unwrap())
        .collect();
    v.sort();
    v
}

fn confirm(s: &Sandbox, args: &[&str]) -> serde_json::Value {
    let v = s.gm(args).fails(4, "confirmation_required");
    let id = v["error"]["details"]["plan"]["id"].as_str().unwrap().to_owned();
    let mut full = args.to_vec();
    full.extend(["--confirm", &id]);
    s.gm(&full).ok()
}

/// Every step for one format: push, clone, fetch, replace, delete, tags, restore.
fn full_cycle(s: &Sandbox, url: &str) {
    s.gm(&["remote", "add", "store", url]).ok();
    let first = s.head();
    s.git(&["tag", "-a", "v1", "-m", "one"]);
    let tag = s.git(&["rev-parse", "v1"]);
    s.gm(&["push", "store", "main", "v1"]).ok();
    let v = s.gm(&["push", "store", "main", "v1"]).ok();
    assert_eq!(v["data"]["push"]["up_to_date"], true);

    // Clone and fetch give the same commits, and the remote keeps its real address.
    s.gm(&["clone", url, "copy"]).ok();
    let copy = s.work().join("copy");
    let copy = copy.to_str().unwrap();
    assert_eq!(
        s.git(&["-C", copy, "rev-parse", "HEAD", "v1"]),
        format!("{first}\n{tag}")
    );
    assert_eq!(s.git(&["-C", copy, "config", "remote.origin.url"]), url);
    let second = s.commit("b.txt", "two\n");
    s.gm(&["push", "store", "main", "main:topic"]).ok();
    s.gm(&["-C", copy, "fetch"]).ok();
    assert_eq!(
        s.git(&["-C", copy, "rev-parse", "origin/main", "origin/topic"]),
        format!("{second}\n{second}")
    );
    s.gm(&["-C", copy, "pull"]).ok();
    assert_eq!(s.git(&["-C", copy, "rev-parse", "HEAD"]), second);

    // Replaced and deleted commits stay in rescue refs.
    s.git(&["reset", "-q", "--hard", "HEAD~1"]);
    let other = s.commit("c.txt", "three\n");
    s.gm(&["push", "store", "main"]).fails(1, "rejected");
    let v = confirm(s, &["push", "store", "main", "--force"]);
    let rescue = v["data"]["push"]["operation"]["rescues"][0]["remote_ref"]
        .as_str()
        .unwrap()
        .to_owned();
    confirm(s, &["push", "store", "--delete", "topic"]);
    let v = s.gm(&["restore", "--from-remote", url, "--to", "all"]).ok();
    let refs = &v["data"]["refs"];
    assert_eq!(refs["refs/heads/main"], other.as_str(), "{v:#}");
    assert_eq!(refs[&rescue], second.as_str());
    assert_eq!(refs["refs/tags/v1"], tag.as_str());
    assert!(refs.get("refs/heads/topic").is_none());
    let v = s
        .gm(&["restore", "--from-remote", url, "--ref", "main", "--branch", "back"])
        .ok();
    assert_eq!(v["data"]["commit"], other.as_str());
}

#[test]
fn bundles_are_a_complete_remote() {
    full_cycle(&Sandbox::with_origin().0, "rclone-bundle://enc/cycle");
}

/// Purged history must not leave its large files behind.
#[test]
fn a_purge_also_deletes_the_lfs_files_of_the_purged_history() {
    let (s, _) = Sandbox::with_origin();
    let url = "rclone-bundle://enc/demo";
    s.backup_key();
    let kept = s.commit_lfs("model.bin", b"harmless\n");
    s.gm(&["push", url, "main"]).ok();
    let bad = s.commit_lfs("dump.bin", b"launch code\n");
    s.gm(&["push", url, "main"]).ok();
    s.git(&["reset", "-q", "--hard", "HEAD~1"]);
    s.commit("clean.txt", "fine\n");
    let stored = || stored(&s, "demo/lfs");
    assert!(stored().contains(&kept) && stored().contains(&bad), "{:?}", stored());
    confirm(&s, &["push", url, "main", "--purge-sensitive"]);
    assert!(stored().contains(&kept), "a file that is still in use was lost");
    assert!(!stored().contains(&bad), "{bad} is still there");
    s.gm(&["clone", url, "copy"]).ok();
    let git = s.work().join("copy/.git");
    let file = Sandbox::lfs_path(git.to_str().unwrap(), &kept);
    assert_eq!(fs::read(file).unwrap(), b"harmless\n");
}

#[test]
fn an_upload_that_fails_leaves_the_storage_as_it_was() {
    let (s, _) = Sandbox::with_origin();
    let url = "rclone-bundle://enc/demo";
    s.gm(&["push", url, "main"]).ok();
    let before = stored(&s, "demo");
    assert_eq!(before.len(), 3, "{before:?}");
    s.commit("b.txt", "two\n");
    // Uploads "work", but the storage cuts them off.
    s.tool(
        "rclone",
        &FAKE_RCLONE.replace(r#"cp "$a" "$b""#, r#"head -c 100 "$a" > "$b.cut"; mv "$b.cut" "$b""#),
    );
    let v = s.gm(&["push", url, "main"]).fails(1, "backup_failed");
    assert_eq!(
        v["error"]["details"]["operation"].as_str().map(|o| o.is_empty()),
        Some(false)
    );
    assert_eq!(stored(&s, "demo"), before);
    s.tool("rclone", FAKE_RCLONE);
    s.gm(&["push", url, "main"]).ok();
    let after = stored(&s, "demo");
    assert!(after.len() > before.len(), "{after:?}");
}

/// Storage has no lease, so gm looks again directly before it uploads.
#[test]
fn an_upload_of_another_computer_is_not_overwritten() {
    use std::os::unix::fs::PermissionsExt;
    let url = "rclone-bundle://enc/demo";
    let (s, _) = Sandbox::with_origin();
    s.gm(&["provider", "enable", "rclone"]).ok();
    s.gm(&["push", url, "main"]).ok();
    let (demo, ours, theirs) = (s.path("home/rclone/enc/demo"), s.path("ours"), s.path("theirs"));
    let copy = |from: &std::path::Path, to: &std::path::Path| {
        fs::create_dir(to).unwrap();
        for f in fs::read_dir(from).unwrap() {
            let f = f.unwrap();
            fs::copy(f.path(), to.join(f.file_name())).unwrap();
        }
    };
    copy(&demo, &ours);
    s.gm(&["push", url, "main:theirs"]).ok();
    fs::rename(&demo, &theirs).unwrap();
    copy(&ours, &demo);
    s.commit("b.txt", "two\n");
    // The hook runs after gm read the storage and before it uploads.
    let hook = s.work().join(".git/hooks/pre-push");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(
        &hook,
        format!(
            "#!/bin/sh\nrm -r '{0}' && cp -r '{1}' '{0}'\n",
            demo.display(),
            theirs.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    s.gm(&["push", url, "main"]).fails(7, "remote_changed");
    let v = s.gm(&["restore", "--from-remote", url, "--to", "all"]).ok();
    assert!(v["data"]["refs"].get("refs/heads/theirs").is_some(), "{v:#}");
    fs::remove_file(&hook).unwrap();
    s.gm(&["push", url, "main"]).ok();
}

#[test]
fn a_purge_also_deletes_older_bundles() {
    let (s, _) = Sandbox::with_origin();
    s.backup_key();
    let url = "rclone-bundle://enc/demo";
    s.gm(&["push", url, "main"]).ok();
    let bad = s.commit("secret.txt", "launch code\n");
    s.gm(&["push", url, "main"]).ok();
    s.git(&["reset", "-q", "--hard", "HEAD~1"]);
    s.commit("clean.txt", "fine\n");
    let v = confirm(&s, &["push", url, "main", "--purge-sensitive"]);
    assert_eq!(
        v["data"]["push"]["purge_report"]["remaining_remote_refs"],
        serde_json::json!([]),
        "{v:#}"
    );
    let names = stored(&s, "demo");
    for f in names.iter().filter(|f| f.ends_with(".bundle")) {
        let p = s.path("home/rclone/enc/demo").join(f);
        let heads = s.git(&["bundle", "list-heads", p.to_str().unwrap()]);
        assert!(!heads.contains(&bad), "{names:?}");
    }
    assert!(v["warnings"].to_string().contains("older bundle"), "{v:#}");
}

#[test]
fn a_version_from_before_a_forced_push_can_be_chosen() {
    let (s, _) = Sandbox::with_origin();
    let url = "rclone-bundle://enc/project";
    s.gm(&["backup", "add", "store", url]).ok();
    s.commit("b.txt", "two\n");
    let lost = s.head();
    s.gm(&["push", "origin", "main"]).ok();
    // Another program replaces the commit, so no rescue branch has it.
    s.git(&["reset", "-q", "--hard", "HEAD~1"]);
    let kept = s.commit("c.txt", "three\n");
    s.git(&["push", "-q", "-f", "--no-verify", "origin", "main"]);
    s.gm(&["sync"]).ok();

    let v = s.gm(&["restore", "--from-remote", "store", "--versions"]).ok();
    let list = v["data"]["versions"].as_array().unwrap();
    let main = |i: usize| list[i]["refs"]["refs/heads/main"].as_str().unwrap();
    assert_eq!((main(0), main(list.len() - 1)), (lost.as_str(), kept.as_str()));
    let file = list[0]["file"].as_str().unwrap();
    s.gm(&["restore", "--from-remote", url, "--at-version", file, "--to", "old"])
        .ok();
    let old = s.work().join("old");
    assert_eq!(s.git(&["-C", old.to_str().unwrap(), "rev-parse", "main"]), lost);

    s.gm(&[
        "restore",
        "--from-remote",
        url,
        "--at-version",
        "no.bundle",
        "--to",
        "none",
    ])
    .fails(14, "not_found");
    s.gm(&["restore", "--from-remote", "origin", "--versions"])
        .fails(9, "unsupported");
}
