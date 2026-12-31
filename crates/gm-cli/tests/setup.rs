//! Accounts of official tools, what is missing before a provider works, and dry runs that check
//! everything that can be checked without a change.

mod common;

use common::world::{NAME, World};
use common::{Mock, Sandbox};
use serde_json::Value;

fn step<'a>(v: &'a Value, name: &str) -> &'a Value {
    let steps = v["data"]["setup"]["steps"]
        .as_array()
        .or_else(|| v["data"]["setup"][0]["steps"].as_array())
        .unwrap();
    steps
        .iter()
        .find(|s| s["name"] == name)
        .unwrap_or_else(|| panic!("no step {name}: {steps:#?}"))
}

fn write(s: &Sandbox, name: &str, text: &str) {
    std::fs::write(s.work().join(name), text).unwrap();
}

fn read(s: &Sandbox, name: &str) -> String {
    std::fs::read_to_string(s.path("home").join(name)).unwrap_or_default()
}

#[test]
fn smolforge_uses_the_session_of_sf() {
    let w = World::new("smolforge");
    w.sf();
    let s = &w.s;
    let v = s.gm(&["auth", "status", "smolforge"]).ok();
    let status = &v["data"]["providers"][0]["status"];
    assert_eq!(
        (&status["account"], &status["managed_by"]),
        (&"alice".into(), &"sf".into())
    );

    // `sf` creates only in the own account, so gm must not put the repository there instead.
    s.gm(&["repo", "create", "team/demo", "--provider", "smolforge"])
        .fails(9, "unsupported");
    assert!(!read(s, "sf.log").contains("repo create"));
    let v = s
        .gm(&["repo", "create", "alice/demo", "--provider", "smolforge", "--unlisted"])
        .ok();
    let made = &v["data"]["repository"];
    assert_eq!(made["clone_url"], "https://forge.smol.ai/alice/demo.git");
    // Whoever has the link can read it, so it is not private.
    assert_eq!(made["visibility"], "unlisted");
    s.gm(&["repo", "info", "alice/none", "--provider", "smolforge"])
        .fails(14, "not_found");

    // gm neither asks for a token nor keeps one.
    s.gm_stdin(
        &["--json", "auth", "login", "smolforge", "--token-stdin"],
        "forge_pat_x",
    )
    .fails(2, "usage");
    let v = s.gm(&["auth", "login", "smolforge"]).fails(3, "auth_required");
    assert!(v["error"]["hint"].as_str().unwrap().contains("auth login"));
    assert!(
        !s.gm(&["provider", "info", "smolforge"])
            .stdout
            .contains("GM_SMOLFORGE_TOKEN")
    );

    s.gm(&["auth", "logout", "smolforge"]).ok();
    s.gm(&["auth", "status", "smolforge"]).fails(3, "auth_required");
    let v = s.gm(&["provider", "setup", "smolforge", "--online"]).ok();
    let setup = &v["data"]["setup"][0];
    assert_eq!(
        (&setup["enabled"], &setup["authenticated"]),
        (&true.into(), &false.into())
    );
    assert_eq!(step(&v, "account")["fix"], "run `gm auth login smolforge`");
}

/// Git must get the credential from `sf`, no other helper may see it, and nothing may be written
/// into the user's configuration.
#[test]
fn git_gets_the_credential_of_sf_and_nobody_else_does() {
    let w = World::new("smolforge");
    w.sf();
    let s = &w.s;
    s.gm(&["repo", "create", NAME, "--provider", "smolforge"]).ok();
    w.script("git-credential-other", "echo \"$1\" >> \"$HOME/other.log\"");
    s.git(&["config", "--global", "credential.helper", "other"]);
    let config = || std::fs::read_to_string(s.path("home/.gitconfig")).unwrap();
    let before = config();
    // What the HTTPS client of Git does when a server asks for a login.
    w.script(
        "git-remote-https",
        r#"
path=${2#https://forge.smol.ai/}
printf 'protocol=https\nhost=forge.smol.ai\npath=%s\n\n' "$path" | git credential fill > "$HOME/filled" || exit 128
git credential approve < "$HOME/filled"
echo 'fatal: the end of this test' >&2; exit 128"#,
    );
    let url = format!("https://forge.smol.ai/alice/{NAME}.git");
    assert_ne!(s.gm(&["clone", &url, "x"]).code, 0);
    let filled = read(s, "filled");
    assert!(filled.contains(&format!("password=for-alice/{NAME}.git")), "{filled}");
    assert_eq!(read(s, "other.log"), "", "another helper saw the credential");
    assert_eq!(config(), before);

    // Another service keeps the user's own helper.
    w.script(
        "git-remote-https",
        "printf 'protocol=https\\nhost=git.example.org\\n\\n' | GIT_TERMINAL_PROMPT=0 git credential fill; exit 128",
    );
    s.gm(&["clone", "https://git.example.org/a/b.git", "y"]);
    assert_eq!(read(s, "other.log"), "get\n");
}

#[test]
fn an_address_without_a_credential_is_refused_before_the_push() {
    let w = World::new("smolforge");
    w.sf();
    let s = &w.s;
    let v = s
        .gm(&["push", "https://forge.smol.ai/alice/demo", "main"])
        .fails(2, "invalid_url");
    assert!(
        v["error"]["hint"]
            .as_str()
            .unwrap()
            .contains("https://forge.smol.ai/alice/demo.git")
    );
}

#[test]
fn a_service_out_of_reach_is_not_a_login_problem() {
    let w = World::new("smolforge");
    w.sf();
    let s = &w.s;
    write(s, "../home/sf-down", "");
    s.gm(&["auth", "status", "smolforge"]).fails(8, "network");
    let v = s.gm(&["provider", "check", "smolforge"]).fails(8, "network");
    let setup = &v["data"]["setup"];
    assert_eq!(
        (&setup["reachable"], &setup["authenticated"]),
        (&false.into(), &Value::Null)
    );
    assert_eq!(step(&v, "connection")["status"], "todo");
    assert!(!v["data"]["setup"]["steps"].to_string().contains("auth login"), "{v:#}");
}

#[test]
fn errors_in_front_of_a_service_are_not_refusals_of_the_token() {
    let one = |(status, headers, body, code, error): (u16, &'static str, &'static str, i32, &str)| {
        let mut s = Sandbox::new();
        let mock = Mock::new(move |_, _| (status, headers, body.into()));
        s.gm(&["provider", "enable", "gitly"]).ok();
        s.gm(&["config", "set", "--global", "providers.gitly.endpoint", &mock.url])
            .ok();
        s.gm(&["config", "set", "--global", "providers.gitly.account", "alice"])
            .ok();
        s.env.push(("GM_GITLY_TOKEN".into(), "abcdefgh12345678".into()));
        s.gm(&["account", "list", "gitly"]).fails(code, error);
    };
    let cases = [
        (
            502,
            "Content-Type: text/html\r\nCF-RAY: 1-NRT\r\n",
            "<html>Bad gateway",
            8,
            "network",
        ),
        (522, "CF-RAY: 1-NRT\r\n", "error code: 522", 8, "network"),
        (
            403,
            "CF-RAY: 1-NRT\r\n",
            "<html>Sorry, you have been blocked",
            8,
            "network",
        ),
        // The service itself refuses, whatever stands in front of it.
        (
            403,
            "CF-RAY: 1-NRT\r\n",
            r#"{"message":"insufficient scope"}"#,
            3,
            "auth_failed",
        ),
        (403, "", "<html>Forbidden", 3, "auth_failed"),
    ];
    // Each unreachable service is asked three times, with a pause.
    std::thread::scope(|t| {
        for case in cases {
            t.spawn(move || one(case));
        }
    });
}

#[test]
fn an_account_does_not_enable_a_provider() {
    let w = World::new("smolforge");
    w.sf();
    let s = &w.s;
    s.gm(&["provider", "disable", "smolforge"]).ok();
    s.gm(&["auth", "status", "smolforge"]).ok();
    let v = s.gm(&["provider", "setup", "smolforge", "--online"]).ok();
    let setup = &v["data"]["setup"][0];
    assert_eq!(
        (&setup["enabled"], &setup["authenticated"]),
        (&false.into(), &true.into())
    );
    assert_eq!(setup["ready"], false);
    s.gm(&["provider", "check", "smolforge"]).fails(9, "provider_disabled");
    // What else is missing must not hide behind that.
    s.gm(&["auth", "logout", "smolforge"]).ok();
    s.gm(&["provider", "check", "smolforge"]).fails(3, "auth_required");
    // Nothing is sent there while it is off.
    s.gm(&["repo", "create", "x", "--provider", "smolforge"])
        .fails(9, "provider_disabled");
}

/// Programs that say that there is no identity, and note every other call.
fn without_identities() -> Sandbox {
    let s = Sandbox::new();
    let note = "echo \"$0 $*\" >> \"$HOME/changed\"; exit 9";
    s.tool(
        "rad",
        &format!(
            "#!/bin/sh\ncase \"$*\" in --version) echo 'rad 1.12.0';; path) echo \"$HOME/.radicle\";; self*) echo 'no profile: profile not found' >&2; exit 1;; *) {note};; esac"
        ),
    );
    s.tool("git-remote-rad", "#!/bin/sh\necho 1.12.0");
    s.tool(
        "freenet-git",
        &format!(
            "#!/bin/sh\ncase \"$1\" in whoami|show-identity) echo 'no identity bundle' >&2; exit 1;; *) {note};; esac"
        ),
    );
    s.tool(
        "tangled",
        &format!("#!/bin/sh\ncase \"$1 $2\" in 'auth status') echo 'not logged in' >&2; exit 1;; *) {note};; esac"),
    );
    s.tool("htree", &format!("#!/bin/sh\n{note}"));
    s.tool("keybase", "#!/bin/sh\necho '{\"LoggedIn\":false}'");
    s.tool("git-remote-keybase", "#!/bin/sh\n");
    s
}

#[test]
fn a_dry_run_checks_what_an_identity_needs() {
    let s = without_identities();
    let dry = |args: &[&str]| s.gm(&[&["--dry-run"], args].concat());
    let nsec = format!("nsec1{}", "q".repeat(58));
    write(&s, "nsec.txt", &format!("{nsec}\n"));
    write(&s, "wrong.txt", "hello\n");
    write(&s, "key", "-----BEGIN OPENSSH PRIVATE KEY-----\n");
    write(&s, "bundle", "freegit\u{1}");

    dry(&["account", "create", "radicle"]).fails(2, "usage");
    dry(&["account", "create", "radicle", "--name", "two words"]).fails(2, "usage");
    dry(&["account", "create", "radicle", "--name", "alice"]).ok();
    // The public part has to stand next to the key, and the import needs a name too.
    dry(&["account", "import", "radicle", "--from", "key", "--name", "alice"]).fails(14, "not_found");
    write(&s, "key.pub", "ssh-ed25519 AAAA\n");
    let v = dry(&["account", "import", "radicle", "--from", "key"]).fails(2, "usage");
    assert!(v["error"]["hint"].as_str().unwrap().contains("--name"));
    dry(&["account", "import", "radicle", "--from", "key", "--name", "alice"]).ok();
    dry(&["account", "import", "radicle", "--from", "wrong.txt", "--name", "alice"]).fails(2, "usage");

    let v = dry(&["account", "create", "freenet", "--name", "alice"]).fails(2, "usage");
    let hint = v["error"]["hint"].as_str().unwrap();
    assert!(hint.contains("--email") && hint.contains("Everyone can read"), "{hint}");
    dry(&["account", "create", "freenet", "--name", "alice", "--email", "nobody"]).fails(2, "usage");
    dry(&[
        "account",
        "create",
        "freenet",
        "--name",
        "alice",
        "--email",
        "a@example.org",
    ])
    .ok();
    dry(&["account", "import", "freenet", "--from", "wrong.txt"]).fails(2, "usage");
    dry(&["account", "import", "freenet", "--from", "bundle"]).ok();

    dry(&["account", "import", "iris", "--from", "nsec.txt"]).fails(2, "usage");
    let r = dry(&["account", "import", "iris", "--from", "wrong.txt", "--name", "a"]);
    assert!(!r.stdout.contains("hello"), "a key file must not be shown");
    r.fails(2, "usage");
    let r = dry(&["account", "import", "iris", "--from", "nsec.txt", "--name", "a"]);
    assert!(!r.stdout.contains(&nsec) && !r.stderr.contains(&nsec));
    r.ok();

    dry(&["auth", "login", "tangled"]).fails(2, "usage");
    dry(&["auth", "login", "tangled", "--account", "alice"]).fails(2, "usage");
    dry(&["auth", "login", "tangled", "--account", "alice.tngl.sh"]).ok();
    dry(&["auth", "login", "gitgud"]).fails(2, "usage");
    dry(&["auth", "login", "gitly", "--token-stdin"]).fails(2, "usage");

    dry(&["account", "export", "radicle", "--to", "x"]).fails(4, "confirmation_required");
    assert_eq!(read(&s, "changed"), "", "a dry run changed something");
}

#[test]
fn a_dry_run_checks_a_new_repository() {
    let s = Sandbox::new();
    for id in ["freenet", "radicle", "rebasely", "keybase"] {
        s.gm(&["provider", "enable", id]).ok();
    }
    let dry = |args: &[&str]| s.gm(&[&["--dry-run", "repo", "create"], args].concat());
    dry(&["a b"]).fails(2, "usage");
    dry(&["demo", "--unlisted"]).fails(9, "unsupported");
    dry(&["demo", "--provider", "freenet"]).fails(12, "visibility_policy");
    dry(&["demo", "--provider", "radicle", "--public"]).fails(14, "not_a_repository");
    dry(&["demo", "--provider", "rebasely"]).fails(2, "usage");
    dry(&["demo", "--provider", "keybase", "--public"]).fails(9, "unsupported");
    dry(&["demo"]).ok();
}

#[test]
fn the_advice_names_every_argument_that_a_command_needs() {
    let s = without_identities();
    let fix = |id: &str| {
        let v = s.gm(&["provider", "setup", id, "--online"]).ok();
        step(&v, "account")["fix"].as_str().unwrap().to_owned()
    };
    let radicle = fix("radicle");
    assert!(radicle.contains("import radicle --from <key file> --name"), "{radicle}");
    s.tool("git-remote-freenet", "#!/bin/sh\n");
    s.tool("freenet", "#!/bin/sh\necho 1.0.2");
    let freenet = fix("freenet");
    assert!(
        freenet.contains("--name <public name> --email <public address>") && freenet.contains("Everyone can read"),
        "{freenet}"
    );
    assert!(fix("tangled").contains("--account <handle"));
    assert!(fix("keybase").contains("gm auth login keybase"));
}

/// Nobody notices that a copy spends the time of a service on the jobs of the original.
#[test]
fn a_copy_that_would_run_the_jobs_of_the_original_is_named() {
    let w = World::new("smolforge");
    w.sf();
    let s = &w.s;
    let origin = s.bare("origin.git");
    s.git(&["remote", "add", "origin", &origin]);
    s.gm(&["config", "set", "primary_visibility", "public"]).ok();
    std::fs::create_dir_all(s.work().join(".github/workflows")).unwrap();
    s.commit(".github/workflows/ci.yml", "on: push\n");
    let add = [
        "backup",
        "add",
        "smol",
        "https://forge.smol.ai/alice/demo.git",
        "--allow-public",
    ];
    let plan = [&add[..], &["--dry-run"]].concat();
    let v = s.gm(&plan).ok();
    let said = v["warnings"].to_string();
    assert!(
        said.contains("`.github/workflows` of a copy") && said.contains("`.forge/workflows`"),
        "{said}"
    );
    s.gm(&add).ok();
    let doctor = |s: &Sandbox| s.gm(&["doctor"]).ok().to_string();
    assert!(doctor(s).contains("runs the workflows"));

    std::fs::create_dir_all(s.work().join(".forge/workflows")).unwrap();
    s.commit(".forge/workflows/README.md", "empty\n");
    assert!(!doctor(s).contains("runs the workflows"));
}
