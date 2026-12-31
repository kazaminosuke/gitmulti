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

#[test]
fn the_archive_of_git_remote_rclone_is_a_complete_remote() {
    let (s, _) = Sandbox::with_origin();
    s.gm(&["provider", "enable", "rclone-git"]).ok();
    full_cycle(&s, "rclone://enc/cycle");
}

/// A repository on IPFS and its address.
fn on_ipfs() -> (Sandbox, String) {
    let (s, _) = Sandbox::with_origin();
    s.tool("ipfs", world::IPFS);
    s.gm(&["config", "set", "primary_visibility", "public"]).ok();
    s.gm(&["provider", "enable", "ipfs"]).ok();
    let v = s.gm(&["repo", "create", "demo", "--provider", "ipfs", "--public"]).ok();
    (s, v["data"]["repository"]["clone_url"].as_str().unwrap().to_owned())
}

#[test]
fn a_repository_on_ipfs_is_a_complete_remote() {
    let (s, url) = on_ipfs();
    full_cycle(&s, &url);
    // Without the key the repository can be read, but not changed.
    fs::remove_dir_all(s.path("home/ipfs/key")).unwrap();
    s.gm(&["fetch", "store"]).ok();
    s.commit("d.txt", "four\n");
    s.gm(&["push", "store", "main:other"]).fails(3, "auth_required");
}

#[test]
fn a_name_that_does_not_resolve_is_not_an_empty_repository() {
    let (s, url) = on_ipfs();
    s.gm(&["push", &url, "main"]).ok();
    let names = s.path("home/ipfs/name");
    fs::rename(&names, s.path("home/ipfs/hidden")).unwrap();
    s.gm(&["push", &url, "main"]).fails(14, "not_found");
    assert_eq!(
        fs::read_dir(&names).unwrap().count(),
        0,
        "gm published over an unknown state"
    );
}

#[test]
fn an_object_with_the_content_of_another_one_is_refused() {
    let (s, url) = on_ipfs();
    s.gm(&["push", &url, "main"]).ok();
    // Git itself does not compare an object that has a file of its own with its name.
    let key = url.strip_prefix("ipfs://").unwrap();
    let cid = fs::read_to_string(s.path("home/ipfs/name").join(key)).unwrap();
    let objects = s.path("home/ipfs/cid").join(cid.trim()).join("objects");
    let file = |oid: &str| objects.join(&oid[..2]).join(&oid[2..]);
    let blob = s.git(&["rev-parse", "HEAD:a.txt"]);
    let other = s.git(&["rev-parse", "HEAD^{tree}"]);
    assert!(file(&blob).exists() && file(&other).exists());
    fs::remove_file(file(&blob)).unwrap();
    fs::copy(file(&other), file(&blob)).unwrap();
    let v = s.gm(&["clone", &url, "copy"]).fails(1, "backup_failed");
    assert!(v["error"].to_string().contains(&blob), "{v:#}");
    assert!(!s.work().join("copy").exists());
}

/// Purged history must not leave its large files behind.
#[test]
fn a_purge_also_deletes_the_lfs_files_of_the_purged_history() {
    for kind in ["rclone-bundle://enc/demo", "rclone://enc/demo", "ipfs"] {
        let (s, url) = match kind {
            "ipfs" => on_ipfs(),
            url => {
                let s = Sandbox::with_origin().0;
                s.gm(&["provider", "enable", "rclone-git"]).ok();
                (s, url.to_owned())
            }
        };
        s.backup_key();
        let kept = s.commit_lfs("model.bin", b"harmless\n");
        s.gm(&["push", &url, "main"]).ok();
        let bad = s.commit_lfs("dump.bin", b"launch code\n");
        s.gm(&["push", &url, "main"]).ok();
        s.git(&["reset", "-q", "--hard", "HEAD~1"]);
        s.commit("clean.txt", "fine\n");
        let stored = || -> String {
            let from = match kind {
                "ipfs" => {
                    let key = url.strip_prefix("ipfs://").unwrap();
                    let cid = fs::read_to_string(s.path("home/ipfs/name").join(key)).unwrap();
                    s.path("home/ipfs/cid").join(cid.trim()).join("lfs")
                }
                _ => s.path("home/rclone/enc/demo/lfs"),
            };
            let out = s.command("find", &from).args([".", "-type", "f"]).output().unwrap();
            String::from_utf8(out.stdout).unwrap()
        };
        assert!(
            stored().contains(&kept) && stored().contains(&bad),
            "{kind}: {}",
            stored()
        );
        confirm(&s, &["push", &url, "main", "--purge-sensitive"]);
        assert!(stored().contains(&kept), "{kind} lost a file that is still in use");
        assert!(!stored().contains(&bad), "{kind} still has {bad}");
        s.gm(&["clone", &url, "copy"]).ok();
        let git = s.work().join("copy/.git");
        let file = Sandbox::lfs_path(git.to_str().unwrap(), &kept);
        assert_eq!(fs::read(file).unwrap(), b"harmless\n", "{kind}");
    }
}

#[test]
fn an_upload_that_fails_leaves_the_storage_as_it_was() {
    let (s, _) = Sandbox::with_origin();
    s.gm(&["provider", "enable", "rclone-git"]).ok();
    let url = "rclone://enc/demo";
    s.gm(&["push", url, "main"]).ok();
    let before = stored(&s, "demo");
    assert_eq!(before.len(), 2, "{before:?}");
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
    assert!(after.len() == 2 && after != before, "{after:?}");
}

/// Storage has no lease, so gm looks again directly before it uploads.
#[test]
fn an_upload_of_another_computer_is_not_overwritten() {
    use std::os::unix::fs::PermissionsExt;
    for url in ["rclone://enc/demo", "rclone-bundle://enc/demo"] {
        let (s, _) = Sandbox::with_origin();
        s.gm(&["provider", "enable", "rclone-git"]).ok();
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
}

#[test]
fn a_stored_archive_cannot_run_programs_or_leave_its_directory() {
    let (s, _) = Sandbox::with_origin();
    s.gm(&["provider", "enable", "rclone-git"]).ok();
    let url = "rclone://enc/demo";
    s.gm(&["push", url, "main"]).ok();
    let dir = s.path("home/rclone/enc/demo");
    let name = stored(&s, "demo").into_iter().find(|f| f.starts_with("repo-")).unwrap();
    // The same objects, plus things that somebody with access to the storage could add.
    let old = fs::read(dir.join(&name)).unwrap();
    let mut b = tar::Builder::new(flate2::write::GzEncoder::new(vec![], flate2::Compression::fast()));
    let mut source = tar::Archive::new(flate2::read::GzDecoder::new(&old[..]));
    for e in source.entries().unwrap() {
        let e = e.unwrap();
        let h = e.header().clone();
        b.append(&h, e).unwrap();
    }
    let marker = s.path("ran");
    for (path, text) in [
        (
            "repo/hooks/post-checkout",
            format!("#!/bin/sh\ntouch {}\n", marker.display()),
        ),
        (
            "repo/config",
            format!("[core]\nfsmonitor = touch {}\n", marker.display()),
        ),
        ("evil", "x".into()),
    ] {
        let mut h = tar::Header::new_gnu();
        h.set_size(text.len() as u64);
        h.set_mode(0o755);
        // A path that climbs out must be written into the header by hand.
        if path == "evil" {
            h.as_mut_bytes()[..23].copy_from_slice(b"repo/objects/../../evil");
            h.set_cksum();
            b.append(&h, text.as_bytes()).unwrap();
        } else {
            b.append_data(&mut h, path, text.as_bytes()).unwrap();
        }
    }
    let new = b.into_inner().unwrap().finish().unwrap();
    use sha1::Digest;
    fs::remove_file(dir.join(&name)).unwrap();
    let file = format!("repo-{}.tar.gz", hex::encode(sha1::Sha1::digest(&new)));
    fs::write(dir.join(&file), &new).unwrap();
    s.gm(&["clone", url, "copy"]).ok();
    assert_eq!(
        s.git(&["-C", s.work().join("copy").to_str().unwrap(), "rev-parse", "HEAD"]),
        s.head()
    );
    assert!(!marker.exists());
    // Damage is noticed.
    fs::write(dir.join(&file), &new[..new.len() - 9]).unwrap();
    s.gm(&["clone", url, "copy2"]).fails(1, "backup_failed");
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
