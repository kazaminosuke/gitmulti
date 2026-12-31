//! Logins and identities. Substitutes for the official tools write down what gm asked for.

mod common;

use common::{Sandbox, world::World};
use std::fs;
use std::process::Command;

fn with_tool(id: &str, tool: &str, script: &str) -> Sandbox {
    let s = Sandbox::new();
    s.gm(&["provider", "enable", id]).ok();
    s.tool(
        tool,
        &format!("#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$HOME/log\"\n{script}"),
    );
    s
}

fn log(s: &Sandbox) -> String {
    fs::read_to_string(s.path("home/log")).unwrap_or_default()
}

/// The login needs a browser or a password, so gm names the command instead of waiting for ever.
#[test]
fn a_login_that_needs_a_person_names_the_command() {
    let keybase = r#"[ "$1" = status ] && echo '{"Username":"","LoggedIn":false}'"#;
    let same = ("auth", "login");
    for (id, tool, script, args, (group, verb), command) in [
        ("github", "gh", "", &[][..], same, "gh auth login --hostname github.com"),
        (
            "tangled",
            "tangled",
            "",
            &["--account", "a.example"],
            same,
            "tangled auth login -- a.example",
        ),
        ("nostr", "ngit", "", &[], same, "ngit account login -i"),
        ("radicle", "rad", "", &[], same, "rad auth"),
        ("keybase", "keybase", keybase, &[], same, "keybase login"),
        (
            "keybase",
            "keybase",
            keybase,
            &[],
            ("account", "create"),
            "keybase signup",
        ),
        ("rclone", "rclone", "", &[], same, "rclone config"),
        ("rclone", "rclone", "", &[], ("account", "create"), "rclone config"),
        ("filebase", "rclone", "", &[], same, "rclone config"),
    ] {
        let s = with_tool(id, tool, script);
        let mut all = vec![group, verb, id];
        all.extend(args);
        let v = s.gm(&all).fails(3, "auth_required");
        let hint = v["error"]["hint"].as_str().unwrap();
        assert!(hint.contains(&format!("`{command}`")), "{id}: {hint}");
        assert!(
            !log(&s).contains(command.split_once(' ').unwrap().1),
            "{id} was started"
        );
    }
}

/// `script` of util-linux gives the program a terminal.
#[test]
fn in_a_terminal_the_official_tool_asks_the_person() {
    let s = with_tool(
        "keybase",
        "keybase",
        r#"[ "$1" = login ] || exit 0; [ -t 0 ] || exit 9; read -r name; echo "$name" > "$HOME/name""#,
    );
    let run = |command: &str| {
        let gm = env!("CARGO_BIN_EXE_gm");
        let mut c: Command = s.command("script", &s.work());
        c.args(["-qec", &format!("{gm} {command}"), "/dev/null"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped());
        let mut child = c.spawn().unwrap();
        std::io::Write::write_all(child.stdin.as_mut().unwrap(), b"alice\n").unwrap();
        child.wait_with_output().unwrap()
    };
    let out = run("auth login keybase");
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(out.status.success(), "{text}");
    assert!(text.contains("finished the login"), "{text}");
    assert_eq!(fs::read_to_string(s.path("home/name")).unwrap(), "alice\n");
    // The switch for programs also holds in a terminal.
    assert_eq!(run("--non-interactive auth login keybase").status.code(), Some(3));
}

#[test]
fn github_gets_a_token_only_through_standard_input() {
    let s = with_tool(
        "github",
        "gh",
        r#"case "$*" in
  *--with-token) read -r t; [ "$t" = good-token-123 ] && touch "$HOME/in" || { echo 'error validating token: HTTP 401: Bad credentials' >&2; exit 1; };;
  'auth logout '*) rm "$HOME/in";;
  'auth status '*) if [ -e "$HOME/in" ]; then echo '{"hosts":{"github.com":[{"active":true,"login":"alice","state":"success"},{"active":false,"login":"work","state":"success"}]}}'; else echo '{"hosts":{}}'; fi;;
esac"#,
    );
    let login = ["--json", "auth", "login", "github", "--token-stdin"];
    s.gm_stdin(&login, "bad-token-99\n").fails(3, "auth_required");
    let v = s.gm_stdin(&login, "good-token-123\n").ok();
    assert_eq!(v["data"]["status"]["account"], "alice");
    let v = s.gm(&["account", "list", "github"]).ok();
    assert_eq!(v["data"]["providers"][0]["accounts"].as_array().unwrap().len(), 2);
    s.gm(&["auth", "logout", "github"]).ok();
    assert!(log(&s).contains("auth logout --hostname github.com --user alice"));
    assert!(!log(&s).contains("token-"));
    s.gm(&["auth", "logout", "github"]).fails(3, "auth_required");
    s.assert_not_stored("good-token-123");
}

#[test]
fn a_logout_uses_the_command_of_the_official_tool() {
    for (id, tool, command) in [
        ("tangled", "tangled", "auth logout"),
        ("keybase", "keybase", "logout"),
        ("nostr", "ngit", "account logout --keep-credentials --json"),
    ] {
        let s = with_tool(id, tool, "");
        s.gm(&["--dry-run", "auth", "logout", id]).ok();
        assert_eq!(log(&s), "", "{id}");
        s.gm(&["auth", "logout", id]).ok();
        assert_eq!(log(&s), format!("{command}\n"), "{id}");
        s.tool(tool, "#!/bin/sh\necho 'Error: broken' >&2; exit 1\n");
        s.gm(&["auth", "logout", id]).fails(1, "external_tool_failed");
    }
    // A key that is the account cannot be logged out. gm must not delete it instead.
    let s = Sandbox::new();
    for id in ["radicle", "iris", "freenet", "twigpine"] {
        s.gm(&["auth", "logout", id]).fails(9, "unsupported");
    }
}

/// rclone holds many logins, and a crypt remote only stands on top of the one that matters.
#[test]
fn rclone_connects_and_disconnects_the_chosen_storage() {
    let s = with_tool(
        "rclone",
        "rclone",
        r#"case "$*" in
  'config dump') echo '{"enc":{"type":"crypt","remote":"drive:x"},"drive":{"type":"drive"},"disk":{"type":"alias","remote":"/srv"}}';;
  'config disconnect drive:') ;;
  *) echo "NOTICE: Fatal error: S3 root doesn't support Disconnect" >&2; exit 2;;
esac"#,
    );
    s.gm(&["auth", "logout", "rclone"]).fails(2, "usage");
    s.gm(&["account", "use", "rclone", "nobody"]).fails(14, "not_found");
    s.gm(&["account", "use", "rclone", "enc"]).ok();
    s.gm(&["auth", "logout", "rclone"]).ok();
    assert!(log(&s).ends_with("config disconnect drive:\n"), "{}", log(&s));
    let v = s.gm(&["auth", "login", "rclone"]).fails(3, "auth_required");
    assert!(
        v["error"]["hint"]
            .as_str()
            .unwrap()
            .contains("rclone config reconnect drive:")
    );
    s.gm(&["account", "use", "rclone", "disk"]).ok();
    s.gm(&["auth", "logout", "rclone"]).fails(9, "unsupported");
}

/// A new identity, its copy in a file, and the same identity on a new computer.
#[test]
fn identities_move_to_another_computer() {
    let ngit = r#"f=$HOME/key
case "$1 $2" in
  'account whoami') [ -e "$f" ] || { echo 'Error: not logged in' >&2; exit 1; }; echo '{"accounts":[{"npub":"npub1abc","active":true}]}';;
  'account create') echo nsec1''secretkeyqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqq > "$f";;
  'account login') cat "$6" > "$f"; echo '{}';;
  'account export-keys') cat "$f";;
esac"#;
    let rad = r#"d=$HOME/.radicle
case "$1" in
  path) echo "$d";;
  self) echo did:key:z6Mkabc;;
  auth) read -r p; mkdir -p "$d/keys"; echo "-----BEGIN OPENSSH PRIVATE KEY----- nsec1secretkey" > "$d/keys/radicle"; echo "ssh-ed25519 AAAA" > "$d/keys/radicle.pub";;
  config) mkdir -p "$d"; echo '{}' > "$d/config.json";;
esac"#;
    let htree = r#"f=$HOME/.hashtree/keys
case "$1 $2" in
  'user list') if [ -e "$f" ]; then echo '[{"npub":"npub1abc","alias":"self","default":true,"can_sign":true}]'; else echo '[]'; fi;;
  'user ') mkdir -p "$HOME/.hashtree"; echo nsec1''secretkeyqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqq" self" > "$f";;
  'user add') read -r k; mkdir -p "$HOME/.hashtree"; echo "$k $4" > "$f";;
esac"#;
    let freenet = r#"f=$HOME/key
for a in "$@"; do last=$a; done
case "$1" in
  whoami) [ -e "$f" ] || { echo 'Error: no identity bundle' >&2; exit 1; }; printf 'Alice <a@example.invalid>\n  freenet:id:abc\n';;
  init-identity) [ "$FREENET_GIT_PASSPHRASE" = open-sesame ] || exit 8; echo freegit nsec1secretkey > "$f";;
  export-identity) cp "$f" "$last";;
  import-identity) cp "$last" "$f";;
esac"#;
    let twigpine = r#"f=$HOME/key
case "$1 $2" in
  'identity show') [ -e "$f" ] || { echo 'Error: no identity found' >&2; exit 1; }; echo did:key:z6Mkabc;;
  'identity new') echo '{"identity_pem":"nsec1secretkey"}' > "$f";;
  'identity backup') cp "$f" "$4";;
  'identity restore') cp "$3" "$f";;
esac"#;
    for (id, tool, script, account) in [
        ("nostr", "ngit", ngit, "npub1abc"),
        ("radicle", "rad", rad, "did:key:z6Mkabc"),
        ("iris", "htree", htree, "npub1abc"),
        ("freenet", "freenet-git", freenet, "freenet:id:abc"),
        ("twigpine", "twigpine", twigpine, "did:key:z6Mkabc"),
    ] {
        let old = with_tool(id, tool, script);
        let v = old.gm(&["account", "list", id]).ok();
        assert_eq!(v["data"]["providers"][0]["accounts"], serde_json::json!([]), "{id}");
        old.gm(&["auth", "status", id]).fails(3, "auth_required");
        let create = [
            "--json",
            "account",
            "create",
            id,
            "--name",
            "me",
            "--email",
            "me@example.invalid",
            "--passphrase-stdin",
        ];
        let made = old.gm_stdin(&create, "open-sesame\n");
        let text = made.stdout.clone();
        let v = made.ok();
        assert_eq!(v["data"]["status"]["account"], account, "{id}");
        assert!(v["warnings"][0].as_str().unwrap().contains("account export"), "{id}");
        // A second identity would hide the first one, which nobody can make again.
        if id != "iris" {
            old.gm(&["account", "create", id, "--name", "me", "--email", "me@example.invalid"])
                .fails(1, "rejected");
        }
        let file = old.path("copy");
        let to = file.to_str().unwrap();
        old.gm(&["account", "export", id, "--to", to])
            .fails(4, "confirmation_required");
        assert!(!file.exists());
        let export = ["account", "export", id, "--to", to, "--confirm-secret-export"];
        let written = old.gm(&export).ok();
        assert!(fs::read_to_string(&file).unwrap().contains("nsec1secretkey"), "{id}");
        let mode = std::os::unix::fs::PermissionsExt::mode(&fs::metadata(&file).unwrap().permissions());
        assert_eq!(mode & 0o777, 0o600, "{id}");
        old.gm(&export).fails(1, "rejected");

        let new = with_tool(id, tool, script);
        let import = ["account", "import", id, "--from", to, "--name", "me"];
        let v = new.gm(&import).ok();
        assert_eq!(v["data"]["status"]["account"], account, "{id}");
        if id != "iris" {
            new.gm(&import).fails(1, "rejected");
        }
        for s in [&old, &new] {
            let said = format!("{text}{written}{v}{}", log(s));
            assert!(
                !said.contains("nsec1secretkey") && !said.contains("open-sesame"),
                "{id}: {said}"
            );
        }
    }
}

#[test]
fn storage_settings_are_copied_but_never_replaced() {
    let w = World::new("rclone");
    w.rclone();
    let s = &w.s;
    let conf = s.path("home/.config/rclone/rclone.conf");
    let file = s.path("saved.conf");
    fs::write(&file, "no settings\n").unwrap();
    let import = ["account", "import", "rclone", "--from", file.to_str().unwrap()];
    s.gm(&import).fails(2, "usage");
    fs::write(&file, "[enc]\ntype = crypt\npassword = never-shown\n").unwrap();
    let v = s.gm(&import).ok();
    assert!(!v.to_string().contains("never-shown"));
    assert!(fs::read_to_string(&conf).unwrap().contains("never-shown"));
    s.gm(&import).fails(1, "rejected");
    let to = s.path("copy.conf");
    s.gm(&[
        "account",
        "export",
        "rclone",
        "--to",
        to.to_str().unwrap(),
        "--confirm-secret-export",
    ])
    .ok();
    assert_eq!(fs::read(to).unwrap(), fs::read(conf).unwrap());
    let v = s.gm(&["account", "list", "rclone"]).ok();
    assert!(!v.to_string().contains("never-shown"));
    assert!(v.to_string().contains("enc"));
}

#[test]
fn twigpine_registers_the_existing_identity() {
    let s = with_tool(
        "twigpine",
        "twigpine",
        r#"case "$*" in 'identity show') echo did:key:z6Mkabc;; register) echo ok;; *) exit 9;; esac"#,
    );
    let v = s.gm(&["auth", "login", "twigpine"]).ok();
    assert_eq!(v["data"]["status"]["account"], "did:key:z6Mkabc");
    assert_eq!(log(&s).lines().last(), Some("register"));
}

/// Whoever knows only the name of a service must get from here to a working setup.
#[test]
fn every_provider_says_what_is_missing_and_how_to_get_it() {
    let mut s = Sandbox::new();
    for t in ["gh", "rclone", "gitleaks"] {
        s.remove_tool(t);
    }
    s.tool("git", "#!/bin/sh\nexec /usr/bin/git \"$@\"\n");
    // Programs of this computer must not count.
    s.env
        .push(("PATH".into(), s.path("bin").to_string_lossy().into_owned()));
    let all = s.gm(&["provider", "list"]).ok()["data"]["providers"].clone();
    assert_eq!(all.as_array().unwrap().len(), 17);
    for p in all.as_array().unwrap() {
        let id = p["id"].as_str().unwrap();
        let v = s.gm(&["provider", "setup", id]).ok();
        let setup = &v["data"]["setup"][0];
        let steps = setup["steps"].as_array().unwrap();
        assert_eq!(steps[0]["name"], "enabled", "{id}");
        assert_eq!(steps[0]["status"] == "ok", p["enabled"] == true, "{id}");
        for t in p["tools"].as_array().unwrap() {
            assert_eq!(t["installed"], false, "{id}");
            let step = steps.iter().find(|x| x["name"] == t["name"]).unwrap();
            assert_eq!(step["status"], "todo", "{id}");
            assert!(
                step["fix"].as_str().unwrap().starts_with("install it: "),
                "{id}: {step}"
            );
        }
        for step in steps.iter().filter(|x| x["status"] == "todo") {
            assert!(!step["fix"].as_str().unwrap_or("").is_empty(), "{id}: {step}");
        }
        if !p["tools"].as_array().unwrap().is_empty() {
            assert_eq!(setup["ready"], false, "{id}");
            s.gm(&["provider", "enable", id]).ok();
            s.gm(&["provider", "check", id]).fails(13, "dependency_missing");
        }
    }
    // The answer never depends on the network unless the user asks for it.
    let v = s.gm(&["provider", "setup", "gitgud"]).ok();
    assert!(v["data"]["setup"][0]["steps"].to_string().contains("--online"));
}

#[test]
fn versions_are_compared_with_what_gm_needs() {
    let s = with_tool(
        "keybase",
        "keybase",
        r#"case "$*" in 'version -S') cat "$HOME/version";; status*) echo '{"Username":"alice","LoggedIn":true}';; esac"#,
    );
    s.tool("git-remote-keybase", "#!/bin/sh\n");
    fs::write(s.path("home/version"), "5.9.3-20220216\n").unwrap();
    let v = s.gm(&["provider", "check", "keybase"]).fails(13, "dependency_missing");
    assert!(v["error"]["message"].as_str().unwrap().contains("5.9.3"), "{v:#}");
    assert!(v["error"]["hint"].as_str().unwrap().starts_with("update it: "));
    fs::write(s.path("home/version"), "6.5.1-20250614\n").unwrap();
    let v = s.gm(&["provider", "check", "keybase"]).ok();
    assert_eq!(v["data"]["setup"]["ready"], true, "{v:#}");
    let v = s.gm(&["provider", "setup", "keybase"]).ok();
    assert_eq!(v["data"]["setup"][0]["tools"][0]["version"], "6.5.1");
}

/// A push with a locked key fails after everything was prepared, so the checks have to say it before.
#[test]
fn a_locked_radicle_key_is_shown_and_can_be_unlocked() {
    let rad = r#"d=$HOME/.radicle
case "$*" in
  path) echo "$d";;
  --version) echo 'rad 1.12.0';;
  'self --did') echo did:key:z6Mkabc;;
  'self --ssh-fingerprint') echo SHA256:own;;
  'auth --stdin') read -r p; [ "$p" = open-sesame ] || { echo 'error: Passphrase is invalid' >&2; exit 1; }; [ -z "$NO_AGENT" ] || exit 0; echo SHA256:own > "$HOME/agent";;
  'node status') echo 'Node is stopped';;
esac"#;
    let mut s = with_tool("radicle", "rad", rad);
    s.tool("git-remote-rad", "#!/bin/sh\necho git-remote-rad 1.12.0");
    s.tool(
        "ssh-add",
        "#!/bin/sh\n[ -z \"$NO_AGENT\" ] || exit 2\necho '256 SHA256:other x (ED25519)'\n[ ! -e \"$HOME/agent\" ] || echo \"256 $(cat \"$HOME/agent\") Radicle (ED25519)\"\n",
    );
    let step = |s: &Sandbox| {
        let v = s.gm(&["provider", "setup", "radicle"]).ok()["data"]["setup"][0].clone();
        let steps = v["steps"].as_array().unwrap().clone();
        let key = steps.into_iter().find(|x| x["name"] == "key");
        (v["ready"].clone(), key.unwrap_or_default())
    };
    let unlock = ["--json", "auth", "login", "radicle", "--passphrase-stdin"];
    // Without an identity the same command of the tool would create one.
    fs::create_dir_all(s.path("home/.radicle/keys")).unwrap();
    s.gm_stdin(&unlock, "open-sesame\n").fails(3, "auth_required");
    assert!(!log(&s).contains("auth --stdin"));

    // The start of a key with the cipher aes256-ctr.
    let key =
        "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAACmFlczI1Ni1jdHIAAAAGYmNyeXB0AAAAGAAAABAAAAAA\n";
    fs::write(s.path("home/.radicle/keys/radicle"), key).unwrap();
    fs::write(s.path("home/.radicle/keys/radicle.pub"), "ssh-ed25519 AAAA\n").unwrap();
    let (ready, key) = step(&s);
    assert_eq!((ready, &key["status"]), (false.into(), &"todo".into()), "{key}");

    let r = s.gm_stdin(&unlock, "wrong-phrase\n");
    assert!(!r.stdout.contains("wrong-phrase") && !r.stderr.contains("wrong-phrase"));
    r.fails(1, "external_tool_failed");
    // `rad` also succeeds when it could not give the key to an agent.
    s.env.push(("NO_AGENT".into(), "1".into()));
    s.gm_stdin(&unlock, "open-sesame\n").fails(3, "auth_required");
    s.env.pop();
    s.gm_stdin(&unlock, "open-sesame\n").ok();
    let (ready, key) = step(&s);
    assert_eq!((ready, &key["status"]), (true.into(), &"ok".into()), "{key}");
    s.assert_not_stored("open-sesame");

    s.gm_stdin(
        &["--json", "auth", "login", "keybase", "--passphrase-stdin"],
        "open-sesame\n",
    )
    .fails(2, "usage");
}
