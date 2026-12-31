//! A push that only reached a program on the same computer is no backup.

mod common;

use common::world::{NAME, World};
use serde_json::Value;

const RAD: &str = "rad://z3gqcJUoA1n9HaHKufZs5FCSGazv5/z6Mkabc";

struct Net(World);

impl Net {
    /// A repository with a primary and a backup on Radicle. Nothing was sent yet.
    fn new() -> Self {
        let w = World::new("radicle");
        w.rad();
        let origin = w.s.bare("origin.git");
        w.s.git(&["remote", "add", "origin", &origin]);
        w.s.gm(&["config", "set", "primary_visibility", "public"]).ok();
        w.s.gm(&["repo", "create", NAME, "--provider", "radicle", "--public"])
            .ok();
        w.s.gm(&["backup", "add", "rad", RAD]).ok();
        Self(w)
    }
    fn is(&self, what: &str, there: bool) {
        let file = self.0.s.path(&format!("home/{what}"));
        if there {
            std::fs::write(file, "").unwrap();
        } else {
            std::fs::remove_file(file).unwrap();
        }
    }
    fn log(&self) -> String {
        std::fs::read_to_string(self.0.s.path("home/rad.log")).unwrap()
    }
    fn push(&self) -> common::Run {
        self.0.s.gm(&["push", "origin", "HEAD"])
    }
    fn status(&self) -> Value {
        self.0.s.gm(&["sync", "--status"]).ok()["data"]["targets"][0].clone()
    }
}

#[test]
fn commits_that_stay_on_this_computer_are_a_failed_backup() {
    let n = Net::new();
    let v = n.push().fails(11, "partial_failure");
    let t = &v["data"]["sync"]["targets"][0];
    assert_eq!(t["status"], "failed");
    assert_eq!(t["error"]["code"], "backup_failed");
    assert_eq!(t["replication"]["state"], "local_only");
    // The transfer itself worked, which used to count as a success.
    let now = n.status();
    assert_eq!(now["live"], "in_sync");
    assert_eq!(now["replication"]["state"], "local_only");
    assert_eq!(now["state"]["last_success"], Value::Null);
    n.0.s.gm(&["sync", "--verify"]).fails(11, "partial_failure");

    // The same for a primary, where the push did what it was told to do.
    let v = n.0.s.gm(&["push", RAD, "HEAD"]).ok();
    assert_eq!(v["data"]["push"]["replication"]["state"], "local_only");
    let warnings = v["warnings"].to_string();
    assert!(warnings.contains("only on this computer"), "{warnings}");
}

#[test]
fn a_backup_waits_until_another_node_has_it() {
    let n = Net::new();
    n.is("node", true);
    // Created without an offer to others. The first push after the scan makes one.
    assert!(!n.log().contains("seed rad:"));
    let v = n.push().ok();
    assert!(n.log().contains("seed rad:"));
    let t = &v["data"]["sync"]["targets"][0];
    assert_eq!((&t["status"], &t["error"]), (&"waiting".into(), &Value::Null));
    assert_eq!(t["replication"]["state"], "waiting");
    assert!(v["warnings"].to_string().contains("rad: "), "{}", v["warnings"]);
    assert_eq!(n.status()["state"]["last_success"], Value::Null);
    let doctor = n.0.s.gm(&["doctor"]).ok().to_string();
    assert!(doctor.contains("not confirmed outside"), "{doctor}");

    n.is("bob", true);
    let v = n.0.s.gm(&["sync", "--retry-failed"]).ok();
    let t = &v["data"]["targets"][0];
    assert_eq!(t["status"], "up_to_date");
    assert_eq!(t["replication"]["state"], "sent");
    assert_eq!(t["replication"]["copies"], 1);
    assert!(n.status()["state"]["last_success"].is_string());

    // The other node goes away, and keeps the older state.
    n.is("bob", false);
    n.0.s.commit("b", "b\n");
    let v = n.push().ok();
    assert_eq!(v["data"]["sync"]["targets"][0]["status"], "waiting");
    // It comes back and takes the commits by itself.
    n.is("bob", true);
    n.is("bob-lies", true);
    let now = n.status();
    assert_eq!(now["replication"]["state"], "sent");
    assert_eq!(now["state"]["status"], "up_to_date");
}

#[test]
fn a_copy_is_confirmed_only_by_reading_it_back() {
    let n = Net::new();
    n.is("node", true);
    n.is("bob", true);
    n.0.s.git(&["tag", "v1"]);
    n.0.s.gm(&["push", "origin", "HEAD", "v1"]).ok();
    assert_eq!(n.status()["replication"]["state"], "sent");
    let get = |args: &[&str]| n.0.s.gm(&[&["sync", "--verify"], args].concat());
    let v = get(&["rad"]).ok();
    let t = &v["data"]["targets"][0];
    assert_eq!(t["replication"]["state"], "confirmed", "{t}");
    assert!(t["state"]["last_confirmed"].is_string());
    get(&["other"]).fails(14, "not_found");
    // The key of the second node is gone with its directory.
    let left = std::process::Command::new("find")
        .arg(n.0.s.root())
        .args(["-path", "*/w-*/rad*"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&left.stdout), "");

    // A node that claims more than it has.
    n.is("bob", false);
    n.is("bob-lies", true);
    n.0.s.commit("b", "b\n");
    n.push().ok();
    assert_eq!(n.status()["replication"]["state"], "sent");
    n.is("bob", true);
    let v = get(&[]).fails(11, "partial_failure");
    let t = &v["data"]["targets"][0];
    assert_eq!(t["replication"]["state"], "waiting");
    let detail = t["replication"]["detail"].as_str().unwrap();
    assert!(
        detail.contains("older or incomplete") && !detail.contains("v1"),
        "{detail}"
    );
}

#[test]
fn a_directory_of_this_computer_is_a_backup_but_never_outside() {
    let w = World::new("generic");
    let (origin, copy) = (w.s.bare("origin.git"), w.s.bare("copy.git"));
    w.s.git(&["remote", "add", "origin", &origin]);
    w.s.gm(&["backup", "add", "disk", &copy]).ok();
    let v = w.s.gm(&["push", "origin", "HEAD"]).ok();
    let t = &v["data"]["sync"]["targets"][0];
    assert_eq!(t["status"], "synced");
    assert_eq!(t["replication"]["state"], "local_only");
    let v = w.s.gm(&["sync", "--verify"]).fails(11, "partial_failure");
    assert_eq!(v["data"]["targets"][0]["replication"]["state"], "local_only");
}

/// Backs up to `url` and returns what gm says about the copy: after the push, and after the check.
fn both(w: &World, url: &str, exits: [i32; 2]) -> [Value; 2] {
    let origin = w.s.bare("origin.git");
    w.s.git(&["remote", "add", "origin", &origin]);
    w.s.gm(&["config", "set", "primary_visibility", "public"]).ok();
    w.s.gm(&["backup", "add", "far", url]).ok();
    let end = |r: common::Run, exit| {
        if exit == 0 {
            r.ok()
        } else {
            r.fails(exit, "partial_failure")
        }
    };
    let pushed = end(w.s.gm(&["push", "origin", "HEAD"]), exits[0]);
    let checked = end(w.s.gm(&["sync", "--verify"]), exits[1]);
    if checked["data"]["targets"][0]["replication"]["state"] == "unknown" {
        let warnings = checked["warnings"].to_string();
        assert!(warnings.contains("nobody can confirm"), "{warnings}");
    }
    [
        pushed["data"]["sync"]["targets"][0]["replication"].clone(),
        checked["data"]["targets"][0]["replication"].clone(),
    ]
}

/// A bare repository for an address, and a helper that notes which directories it may use.
fn network(id: &str, scheme: &str, repo: &str) -> World {
    let w = World::new(id);
    w.helper(scheme);
    let helper = std::fs::read_to_string(w.s.path(&format!("bin/git-remote-{scheme}"))).unwrap();
    let noted = "\necho \"$HTREE_DATA_DIR\" >> \"$HOME/seen\"\n";
    w.s.tool(&format!("git-remote-{scheme}"), &helper.replacen('\n', noted, 1));
    w.make(repo, false);
    w
}

#[test]
fn what_a_local_program_answers_is_never_called_confirmed() {
    let w = network("freenet", "freenet", "P/demo");
    let [pushed, checked] = both(&w, "freenet::P/demo", [0, 0]);
    assert_eq!(pushed["state"], "unknown", "{pushed}");
    assert_eq!(checked["state"], "unknown", "{checked}");
    let detail = checked["detail"].as_str().unwrap();
    assert!(detail.contains("could not read it back"), "{detail}");
    // Whether it is there and whether it stays are two answers.
    assert_eq!(
        (&pushed["may_vanish"], &checked["may_vanish"]),
        (&true.into(), &true.into())
    );
    let doctor = w.s.gm(&["doctor"]).ok().to_string();
    assert!(doctor.contains("must not be the only backup"), "{doctor}");
}

#[test]
fn keybase_is_read_back_without_the_cache_of_the_local_program() {
    let w = network("keybase", "keybase", "private/alice/demo");
    let plain = std::fs::read_to_string(w.s.path("bin/git-remote-keybase")).unwrap();
    let noting = "\nif [ \"$1\" = -disk-cache-mode=off ]; then shift; echo off >> \"$HOME/cache\"; else echo on >> \"$HOME/cache\"; fi\n";
    w.s.tool("git-remote-keybase", &plain.replacen('\n', noting, 1));
    let [pushed, checked] = both(&w, "keybase://private/alice/demo", [0, 0]);
    assert_eq!(pushed["state"], "sent", "{pushed}");
    assert_eq!(checked["state"], "confirmed", "{checked}");
    assert_eq!(checked["may_vanish"], false);
    let used = std::fs::read_to_string(w.s.path("home/cache")).unwrap();
    assert!(used.contains("on\noff\n") && used.ends_with("off\n"), "{used}");
}

#[test]
fn a_node_on_this_computer_is_not_outside() {
    let w = network("twigpine", "twigpine", "did:key:z6Mkabc/demo");
    w.set("providers.twigpine.endpoint", "http://127.0.0.1:9");
    let [pushed, checked] = both(&w, "twigpine://did:key:z6Mkabc/demo", [11, 11]);
    assert_eq!(pushed["state"], "local_only", "{pushed}");
    assert_eq!(checked["state"], "local_only", "{checked}");
}

#[test]
fn hashtree_is_read_without_its_own_data_and_daemon() {
    let w = network("iris", "htree", "npub1abc/demo");
    std::fs::create_dir(w.s.path("home/.hashtree")).unwrap();
    let daemon = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let config = format!("[server]\nbind_address = \"{}\"\n", daemon.local_addr().unwrap());
    std::fs::write(w.s.path("home/.hashtree/config.toml"), config).unwrap();
    let [pushed, checked] = both(&w, "htree://npub1abc/demo", [0, 0]);
    assert_eq!(pushed["state"], "unknown");
    assert_eq!(checked["state"], "unknown");
    assert!(checked["detail"].as_str().unwrap().contains("stop it"), "{checked}");
    let seen = || std::fs::read_to_string(w.s.path("home/seen")).unwrap();
    assert_eq!(seen().trim(), "");

    drop(daemon);
    let v = w.s.gm(&["sync", "--verify"]).ok();
    assert_eq!(v["data"]["targets"][0]["replication"]["state"], "confirmed");
    assert!(seen().trim().ends_with("/htree"), "{}", seen());
}
