//! Settings of providers that gm no longer has.

mod common;

use common::Sandbox;
use gm_core::retired::RETIRED;
use serde_json::json;
use std::fs;

/// Settings as an older gm wrote them.
fn old_settings() -> (Sandbox, String, String) {
    let (s, _) = Sandbox::with_origin();
    let good = s.bare("good.git");
    s.gm(&["backup", "add", "good", &good]).ok();
    let global = s.path("home/.config/gm/config.toml");
    let mut text = String::from("version = 1\n[defaults]\nprovider = \"gosh\"\n[providers.gitly]\nenabled = false\n");
    for r in RETIRED {
        text.push_str(&format!("[providers.{}]\nenabled = true\n", r.id));
        if r.id == "gerrithub" {
            text.push_str("account = \"alice\"\n");
        }
    }
    fs::create_dir_all(global.parent().unwrap()).unwrap();
    fs::write(&global, text).unwrap();
    let local = s.work().join(".git/gm/config.toml");
    let mut text = fs::read_to_string(&local).unwrap();
    text.push_str("\n[[backups]]\nname = \"old\"\nurl = \"gitopia://alice/demo\"\nprovider = \"gitopia\"\nvisibility = \"public\"\nallow_public = true\n");
    fs::write(&local, text).unwrap();
    (s, global.display().to_string(), local.display().to_string())
}

fn status(v: &serde_json::Value, name: &str) -> serde_json::Value {
    let all = v["data"]["sync"]["targets"].as_array().unwrap();
    all.iter().find(|t| t["target"] == name).unwrap()["status"].clone()
}

#[test]
fn old_settings_stay_readable_and_only_their_own_target_fails() {
    let (s, _, _) = old_settings();
    s.gm(&["provider", "list"]).ok();
    s.gm(&["backup", "list"]).ok();
    s.commit("b.txt", "two\n");
    let v = s.gm(&["push"]).fails(11, "partial_failure");
    assert_eq!(status(&v, "good"), "synced", "{v:#}");
    assert_eq!(status(&v, "old"), "failed");
    let text = v.to_string();
    assert!(
        text.contains("no longer supports Gitopia") && text.contains("gm config migrate"),
        "{v:#}"
    );
    let v = s.gm(&["doctor"]).json();
    let all = v["data"]["checks"].as_array().unwrap();
    let c = all.iter().find(|c| c["name"] == "old settings").unwrap();
    for what in [
        "provider gosh",
        "provider gerrithub",
        "default provider gosh",
        "backup old",
    ] {
        assert!(c["detail"].as_str().unwrap().contains(what), "{c:#}");
    }
}

#[test]
fn a_migration_changes_only_what_is_left_over_and_keeps_copies() {
    let (s, global, local) = old_settings();
    let before = [fs::read(&global).unwrap(), fs::read(&local).unwrap()];
    let v = s.gm(&["--dry-run", "config", "migrate"]).ok();
    assert_eq!(v["data"]["changed"]["targets"], json!(["old"]));
    assert_eq!(before, [fs::read(&global).unwrap(), fs::read(&local).unwrap()]);

    let v = s.gm(&["config", "migrate"]).ok();
    assert_eq!(v["data"]["changed"]["default_provider"], "gosh");
    assert!(v["warnings"].to_string().contains("auth logout gerrithub"), "{v:#}");
    let copies = v["data"]["previous"].as_array().unwrap();
    for (file, old) in copies.iter().zip(&before) {
        assert_eq!(&fs::read(file.as_str().unwrap()).unwrap(), old);
    }
    assert_eq!(copies.len(), 2);
    // The account names the token that is still stored, so its section stays.
    let v = s.gm(&["config", "list", "--global"]).ok();
    let left: Vec<_> = v["data"]["providers"].as_object().unwrap().keys().collect();
    assert_eq!(left, ["gerrithub", "gitly"]);
    assert_eq!(v["data"]["defaults"]["provider"], "github");
    let v = s.gm(&["config", "list"]).ok();
    let old = &v["data"]["backups"][1];
    assert_eq!(
        (&old["enabled"], &old["url"]),
        (&json!(false), &json!("gitopia://alice/demo"))
    );
    s.commit("b.txt", "two\n");
    s.gm(&["push"]).ok();
    let v = s.gm(&["config", "migrate"]).ok();
    assert_eq!(v["data"]["previous"], json!([]));

    // Without a credential store the token cannot be deleted, so gm must not forget its name.
    s.gm(&["auth", "logout", "gerrithub"]).fails(3, "keyring_unavailable");
    let v = s.gm(&["config", "get", "--global", "providers.gerrithub.account"]).ok();
    assert_eq!(v["data"]["value"], "alice");
}

#[test]
fn a_retired_provider_is_refused_with_a_way_to_the_data() {
    let (s, _) = Sandbox::with_origin();
    for url in [
        "https://review.gerrithub.io/a/own/demo",
        "rclone://enc/demo",
        "gosh://0:1/x/y",
        "gitopia://a/b",
        "ipfs://k51",
        "rns://0/a/b",
    ] {
        for args in [
            &["push", url, "main"][..],
            &["clone", url, "copy"],
            &["backup", "add", "x", url],
            &["backup", "add", "x", url, "--provider", "generic"],
            &["restore", "--from-remote", url, "--to", "all"],
        ] {
            let v = s.gm(args).fails(9, "unsupported");
            assert!(v["error"]["details"]["read_with"].as_str().unwrap().len() > 20, "{v:#}");
        }
    }
    for r in RETIRED {
        s.gm(&["provider", "enable", r.id]).fails(9, "unsupported");
        s.gm(&["repo", "list", "--provider", r.id]).fails(9, "unsupported");
        s.gm(&["account", "list", r.id]).fails(9, "unsupported");
    }
    // GerritHub overwrites the GitHub repository of the same name. As the primary it must not
    // become an ordinary Git server either.
    s.git(&[
        "remote",
        "set-url",
        "origin",
        "ssh://me@review.gerrithub.io:29418/own/demo",
    ]);
    s.gm(&["push", "origin", "main"]).fails(9, "unsupported");
}
