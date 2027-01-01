//! Storage of rclone: adding, logging in, encrypting, saving the keys.

mod common;

use common::{FAKE_RCLONE_SETUP, Run, Sandbox};
use serde_json::{Value, json};
use std::fs;

fn sandbox() -> Sandbox {
    let s = Sandbox::new();
    s.tool("rclone", FAKE_RCLONE_SETUP);
    s
}

fn conf(s: &Sandbox) -> Value {
    fs::read(s.path("home/.config/rclone/rclone.conf")).map_or(json!({}), |b| serde_json::from_slice(&b).unwrap())
}

fn names(s: &Sandbox) -> Vec<String> {
    let v = s.gm(&["storage", "list"]).ok();
    let all = v["data"]["storage"].as_array().unwrap().clone();
    all.iter().map(|x| x["name"].as_str().unwrap().into()).collect()
}

fn one(s: &Sandbox, name: &str) -> Value {
    let v = s.gm(&["storage", "list"]).ok();
    let all = v["data"]["storage"].as_array().unwrap().clone();
    all.into_iter().find(|x| x["name"] == name).unwrap()
}

/// Secrets of a call must be in no answer and in no argument of another program.
fn no_trace(s: &Sandbox, r: Run, secret: &str) -> Run {
    assert!(!r.stdout.contains(secret) && !r.stderr.contains(secret), "{}", r.stdout);
    let log = fs::read_to_string(s.path("home/rclone.log")).unwrap_or_default();
    assert!(!log.contains(secret), "{log}");
    r
}

#[test]
fn kinds_show_the_tier_of_rclone() {
    let s = sandbox();
    let v = s.gm(&["storage", "kinds"]).ok();
    let kinds = v["data"]["kinds"].as_array().unwrap();
    let tier = |n: &str| kinds.iter().find(|k| k["name"] == n).unwrap()["tier"].clone();
    assert_eq!((tier("crypt"), tier("cache")), (1.into(), 5.into()));
    let v = s.gm(&["storage", "kinds", "sftp"]).ok();
    let fields = v["data"]["kind"]["fields"].as_array().unwrap();
    let secret = |n: &str| fields.iter().find(|k| k["name"] == n).unwrap()["secret"].clone();
    assert_eq!((secret("host"), secret("pass")), (false.into(), true.into()));
    s.gm(&["storage", "kinds", "nothing"]).fails(14, "not_found");
}

#[test]
fn a_storage_and_an_encrypted_one_on_top_of_it() {
    let s = sandbox();
    let add = ["storage", "add", "nas", "sftp"];
    s.gm(&add).fails(2, "usage");
    s.gm(&[&add[..], &["--set", "host=nas.local", "--set", "pass=x"]].concat())
        .fails(2, "usage");
    s.gm(&[&add[..], &["--set", "host=nas.local", "--set", "nothing=x"]].concat())
        .fails(2, "usage");
    assert_eq!(conf(&s), json!({}));
    let r = s.gm_stdin(
        &[
            "--json",
            "storage",
            "add",
            "nas",
            "sftp",
            "--set",
            "host=nas.local",
            "--fields-stdin",
        ],
        "pass=never-shown\n",
    );
    no_trace(&s, r, "never-shown").ok();
    assert_eq!(conf(&s)["nas"]["host"], "nas.local");
    // Another storage with this name would be gone without a word.
    s.gm(&["storage", "add", "nas", "local"]).fails(1, "rejected");
    assert_eq!(conf(&s)["nas"]["type"], "sftp");

    let encrypt = ["storage", "encrypt", "enc", "--on", "nas"];
    s.gm(&["storage", "encrypt", "enc", "--on", "nothing"])
        .fails(14, "not_found");
    s.gm(&[&encrypt[..], &["--dir", "../x"]].concat()).fails(2, "usage");
    s.gm(&encrypt).ok();
    let made = conf(&s)["enc"].clone();
    assert_eq!(made["remote"], "nas:gitmulti");
    let (one_key, other) = (made["password"].as_str().unwrap(), made["password2"].as_str().unwrap());
    assert!(one_key.len() > 40 && one_key != other);
    let v = s.gm(&["storage", "encrypt", "enc2", "--on", "nas"]).ok();
    assert!(!v.to_string().contains("obscured"));
    assert_ne!(
        conf(&s)["enc2"]["password"],
        made["password"],
        "every remote has keys of its own"
    );
    s.gm(&["storage", "encrypt", "enc3", "--on", "enc"]).fails(2, "usage");

    let e = one(&s, "enc");
    assert_eq!((&e["encrypted"], &e["tier"]), (&json!(true), &json!(1)));
    assert_eq!(e["on"], json!(["nas", "gitmulti"]));
    s.gm(&["storage", "check", "enc"]).ok();
    fs::write(s.path("home/rclone-offline"), "").unwrap();
    s.gm(&["storage", "check", "enc"]).fails(8, "network");
}

#[test]
fn a_login_happens_in_the_browser() {
    let s = sandbox();
    let drive = ["storage", "add", "d", "drive"];
    // rclone retires the client ID that everybody shares.
    let v = s.gm(&drive).fails(2, "usage");
    assert_eq!(v["error"]["target"], "client_id");
    fs::write(s.path("home/logged-in"), "").unwrap();
    s.gm(&[&drive[..], &["--set", "client_id=me"]].concat()).ok();
    assert_eq!(
        (&one(&s, "d")["login"], &one(&s, "d")["shared_client"]),
        (&json!("present"), &json!(false))
    );
    s.gm(&["storage", "add", "e", "drive", "--shared-client"]).ok();
    assert_eq!(one(&s, "e")["shared_client"], true);

    // A question with several answers needs a person, and nothing is saved before it is answered.
    let v = s.gm(&["storage", "add", "o", "onedrive"]).fails(3, "auth_required");
    assert_eq!(v["error"]["details"]["question"]["name"], "config_type");
    assert_eq!(names(&s), ["d", "e"]);

    let mut all = conf(&s);
    all["d"]["token"] = json!("");
    all["enc"] = json!({ "type": "crypt", "remote": "d:x", "password": "x" });
    fs::write(s.path("home/.config/rclone/rclone.conf"), all.to_string()).unwrap();
    assert_eq!(one(&s, "d")["login"], "missing");
    // The encrypted remote has no login of its own.
    let v = s.gm(&["storage", "connect", "enc"]).ok();
    assert_eq!(v["data"]["name"], "d");
    assert_eq!(one(&s, "d")["login"], "present");
    assert_eq!(conf(&s)["d"]["client_id"], "me");
    s.gm(&["storage", "add", "disk", "local"]).ok();
    s.gm(&["storage", "connect", "disk"]).fails(9, "unsupported");
}

#[test]
fn keys_are_saved_and_come_back() {
    let s = sandbox();
    s.gm(&["storage", "add", "disk", "local"]).ok();
    s.gm(&["storage", "encrypt", "enc", "--on", "disk", "--dir", "/srv/x"])
        .ok();
    assert_eq!(one(&s, "enc")["keys_saved"], false);
    let key = conf(&s)["enc"]["password"].as_str().unwrap().to_owned();
    let hint = |s: &Sandbox| {
        let v = s.gm(&["provider", "setup", "rclone"]).ok();
        let steps = v["data"]["setup"][0]["steps"].as_array().unwrap().clone();
        steps.iter().any(|x| x["name"] == "key copy")
    };
    assert!(hint(&s));

    let file = s.path("keys.age");
    let to = file.to_str().unwrap();
    let export = [
        "--json",
        "account",
        "export",
        "rclone",
        "--to",
        to,
        "--confirm-secret-export",
        "--passphrase-stdin",
    ];
    s.gm_stdin(&export, "short\n").fails(2, "usage");
    assert_eq!(one(&s, "enc")["keys_saved"], false);
    s.gm_stdin(&export, "a long passphrase\n").ok();
    let sealed = fs::read(&file).unwrap();
    assert!(sealed.starts_with(b"age-encryption.org/v1"));
    assert!(!String::from_utf8_lossy(&sealed).contains(&key));
    assert_eq!(one(&s, "enc")["keys_saved"], true);
    assert!(!hint(&s));

    // The remote below another one stays, and the keys go only after an explicit yes.
    s.gm(&["storage", "remove", "disk", "--confirm", "disk"])
        .fails(1, "rejected");
    let v = s.gm(&["storage", "remove", "enc"]).fails(4, "confirmation_required");
    assert_eq!(v["error"]["details"]["removal"]["loses_keys"], true);
    s.gm(&["storage", "remove", "enc", "--confirm", "disk"])
        .fails(4, "confirmation_required");
    s.gm(&["storage", "remove", "enc", "--confirm", "enc"]).ok();
    assert_eq!(names(&s), ["disk"]);

    // An import adds what is missing and changes nothing else.
    let mut all = conf(&s);
    all["disk"]["note"] = json!("changed since");
    fs::write(s.path("home/.config/rclone/rclone.conf"), all.to_string()).unwrap();
    let import = [
        "--json",
        "account",
        "import",
        "rclone",
        "--from",
        to,
        "--passphrase-stdin",
    ];
    s.gm(&["account", "import", "rclone", "--from", to]).fails(2, "usage");
    s.gm_stdin(&import, "another passphrase\n").fails(3, "auth_failed");
    let r = no_trace(&s, s.gm_stdin(&import, "a long passphrase\n"), &key);
    let detail = r.ok()["data"]["status"]["detail"].clone();
    assert_eq!(detail, "added: enc. Not changed, because the name exists already: disk");
    assert_eq!(conf(&s)["enc"]["password"], key);
    assert_eq!(conf(&s)["disk"]["note"], "changed since");
    assert_eq!(one(&s, "enc")["keys_saved"], true);

    // A computer without settings gets the whole file.
    fs::remove_file(s.path("home/.config/rclone/rclone.conf")).unwrap();
    s.gm_stdin(&import, "a long passphrase\n").ok();
    assert_eq!(names(&s), ["disk", "enc"]);
    let other = s.path("not-settings");
    fs::write(&other, "nothing\n").unwrap();
    s.gm(&["account", "import", "rclone", "--from", other.to_str().unwrap()])
        .fails(2, "usage");
}
