//! The list of repositories that the command and the window share.

mod common;

use common::Sandbox;
use std::fs;

fn paths(s: &Sandbox) -> Vec<String> {
    let v = s.gm(&["repo", "known"]).ok();
    let all = v["data"]["repositories"].as_array().unwrap().clone();
    all.iter().map(|k| k["path"].as_str().unwrap().into()).collect()
}

#[test]
fn a_used_repository_is_on_the_list() {
    let (s, _) = Sandbox::with_origin();
    let work = s.work().canonicalize().unwrap().to_string_lossy().into_owned();
    // The push of the sandbox was enough.
    assert_eq!(paths(&s), [work]);
    fs::create_dir(s.work().join("sub")).unwrap();
    s.gm_at(&s.work().join("sub"), &["repo", "register"]).ok();
    assert_eq!(paths(&s).len(), 1);
    s.gm(&["repo", "register", "../home"]).fails(14, "not_a_repository");
    s.gm(&["repo", "register", "nowhere"]).fails(14, "not_found");
    s.gm(&["repo", "forget", ".", "--dry-run"]).ok();
    assert_eq!(paths(&s).len(), 1);
    s.gm(&["repo", "forget", "."]).ok();
    assert_eq!(paths(&s).len(), 0);
    s.gm(&["repo", "forget", "."]).fails(14, "not_found");
    // Nothing in the repository changed.
    assert!(s.git(&["config", "gm.repositoryid"]).len() == 16);
}

/// The window starts with the repositories that the command used before there was a list.
#[test]
fn repositories_that_were_used_before_are_found() {
    let (s, _) = Sandbox::with_origin();
    s.gm(&["repo", "forget", "."]).ok();
    let plain = s.path("plain");
    fs::create_dir(&plain).unwrap();
    s.git_at(&plain, &["init", "-q"]);
    let root = s.root().to_str().unwrap().to_owned();
    let v = s.gm(&["repo", "discover", &root]).ok();
    let found: Vec<_> = v["data"]["repositories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            (
                f["path"].as_str().unwrap().rsplit('/').next().unwrap().to_owned(),
                f["used"] == true,
            )
        })
        .collect();
    assert_eq!(found, [("plain".into(), false), ("work".into(), true)]);
    assert_eq!(paths(&s).len(), 0);
    s.gm(&["repo", "discover", &root, "--register"]).ok();
    assert_eq!(paths(&s).len(), 1);
    fs::remove_dir_all(s.work().join(".git")).unwrap();
    fs::remove_dir_all(s.work()).unwrap();
    fs::create_dir(s.work()).unwrap();
    assert_eq!(paths(&s).len(), 1, "a person decides about one that is gone");
}
