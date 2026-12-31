//! The contract for scripts and agents: JSON, exit codes, delegation, providers and logins.

mod common;
use common::*;
use std::fs;

#[test]
fn usage_errors_are_json_too() {
    let s = Sandbox::new();
    s.gm(&["no-such-command"]).fails(2, "usage");
    s.gm(&["push", "--no-such-option"]).fails(2, "usage");
    s.gm(&["push"]).fails(14, "not_a_repository");
    s.gm(&["push", "--mirror"]).fails(2, "usage");
    let r = s.text(&["push"]);
    assert_eq!(r.code, 14);
    assert!(r.stdout.is_empty() && r.stderr.starts_with("error[not_a_repository]") && r.stderr.contains("hint:"));
}

#[test]
fn every_command_explains_itself() {
    let s = Sandbox::new();
    for c in gm_cli::command().get_subcommands().filter(|c| !c.is_hide_set()) {
        assert!(c.get_about().is_some(), "{}", c.get_name());
        let r = s.text(&[c.get_name(), "--help"]);
        assert_eq!(r.code, 0, "{}: {}", c.get_name(), r.stderr);
        assert!(r.stdout.len() > 100, "{}", c.get_name());
    }
}

#[test]
fn git_commands_keep_their_meaning_and_gain_json() {
    let s = Sandbox::new();
    s.gm(&["init", "--dry-run"]).ok();
    assert!(!s.work().join(".git").exists());
    s.gm(&["init", "-q"]).ok();
    fs::write(s.work().join("a file.txt"), "x").unwrap();
    let v = s.gm(&["status"]).ok();
    assert_eq!(v["data"]["files"][0]["path"], "a file.txt");
    s.gm(&["add", "--dry-run", "."]).ok();
    assert_eq!(s.gm(&["status"]).ok()["data"]["files"][0]["state"], "untracked");
    s.gm(&["add", "."]).ok();
    // Without a message Git would open an editor.
    assert_eq!(s.gm(&["commit"]).code, 1);
    s.gm(&["commit", "-m", "--json"]).ok();
    let v = s.gm(&["log"]).ok();
    assert_eq!(v["data"]["commits"][0]["subject"], "--json");
    s.gm(&["branch", "topic"]).ok();
    let v = s.gm(&["branch"]).ok();
    assert_eq!(v["data"]["branches"].as_array().unwrap().len(), 2);
    assert_eq!(v["data"]["branches"][0]["current"], true);
    s.gm(&["remote", "add", "r", "/tmp/none.git"]).ok();
    assert_eq!(
        s.gm(&["remote", "-v"]).ok()["data"]["remotes"][0]["fetch"],
        "/tmp/none.git"
    );
    fs::write(s.work().join("a file.txt"), "changed").unwrap();
    s.gm(&["restore", "a file.txt"]).ok();
    assert_eq!(fs::read_to_string(s.work().join("a file.txt")).unwrap(), "x");
    // Short options keep Git's meaning after the command name.
    assert_eq!(
        s.gm(&["log", "-n", "1"]).ok()["data"]["commits"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    s.git(&["config", "core.hooksPath", "/nonexistent"]);
    s.gm(&["commit", "--allow-empty", "-n", "-C", "HEAD"]).ok();
    assert_eq!(s.gm(&["log"]).ok()["data"]["commits"].as_array().unwrap().len(), 2);
    let r = s.text(&["status", "--short"]);
    assert_eq!((r.code, r.stdout.as_str()), (0, ""));
    assert_ne!(s.text(&["log", "--no-such-option"]).code, 0);
}

#[test]
fn clone_and_fetch_use_git() {
    let (s, origin) = Sandbox::with_origin();
    s.gm(&["clone", "--depth", "1", &format!("file://{origin}"), "copy"])
        .ok();
    assert!(s.work().join("copy/a.txt").exists());
    s.gm(&["fetch", "origin"]).ok();
    s.gm(&["pull", "--ff-only"]).ok();
    s.gm(&["clone", "rad://z3x", "x"]).fails(9, "provider_disabled");
    s.gm(&["clone", "/nonexistent.git", "x"]).fails(14, "not_found");
}

#[test]
fn experimental_and_public_providers_are_off_by_default() {
    let s = Sandbox::new();
    let v = s.gm(&["provider", "list"]).ok();
    for p in v["data"]["providers"].as_array().unwrap() {
        if p["maturity"] == "experimental" || p["public_only"] == true {
            assert_eq!(p["enabled"], false, "{}", p["id"]);
        }
    }
    s.gm(&["auth", "status", "radicle"]).fails(9, "provider_disabled");
    let v = s.gm(&["provider", "enable", "freenet"]).ok();
    assert!(v["warnings"][0].as_str().unwrap().contains("public"));
    // It is implemented, and the official program is what is missing here.
    let v = s
        .gm(&["repo", "create", "x", "--provider", "freenet", "--public"])
        .fails(13, "dependency_missing");
    assert!(
        v["error"]["hint"]
            .as_str()
            .unwrap()
            .contains("cargo install freenet-git")
    );
    s.gm(&["provider", "check", "freenet"]).fails(13, "dependency_missing");
    s.gm(&["provider", "info", "nope"]).fails(14, "not_found");
}

fn gitlab(line: &str, _: usize) -> Answer {
    match line {
        "GET /user" => (200, "", r#"{"username":"alice"}"#.into()),
        "GET /projects/alice%2Fdemo" | "GET /projects/alice%2Fdemo?statistics=true" => (
            200,
            "",
            r#"{"path_with_namespace":"alice/demo","http_url_to_repo":"https://gitgud.io/alice/demo.git","visibility":"private","default_branch":"main","statistics":{"repository_size":42}}"#.into(),
        ),
        "GET /namespaces/alice" => (200, "", r#"{"id":7}"#.into()),
        "POST /projects" => (201, "", r#"{"path_with_namespace":"alice/new","http_url_to_repo":"https://gitgud.io/alice/new.git","visibility":"private"}"#.into()),
        l if l.starts_with("GET /projects?") => (200, "X-Total: 1\r\n", r#"[{"path_with_namespace":"alice/demo","visibility":"internal"}]"#.into()),
        _ => (404, "", r#"{"message":"404 Not Found"}"#.into()),
    }
}

#[test]
fn a_hosted_provider_works_against_its_api() {
    let mut s = Sandbox::new();
    let mock = Mock::new(gitlab);
    s.gm(&["config", "set", "--global", "providers.gitgud.endpoint", &mock.url])
        .ok();
    s.gm(&["repo", "list", "--provider", "gitgud"])
        .fails(3, "auth_required");
    let token = format!("glpat-{}", "Zx81Qw92Er73Ty64Ui55");
    s.env.push(("GM_GITGUD_TOKEN".into(), token.clone()));
    let v = s.gm(&["auth", "status", "gitgud"]).ok();
    assert_eq!(v["data"]["providers"][0]["status"]["account"], "alice");
    assert_eq!(v["data"]["providers"][0]["status"]["managed_by"], "environment");
    let v = s.gm(&["repo", "info", "https://gitgud.io/alice/demo.git"]).ok();
    assert_eq!(
        (
            v["data"]["repository"]["visibility"].as_str(),
            v["data"]["repository"]["size_bytes"].as_u64()
        ),
        (Some("private"), Some(42))
    );
    let v = s.gm(&["repo", "list", "--provider", "gitgud"]).ok();
    assert_eq!(v["data"]["repositories"][0]["visibility"], "unlisted");
    s.gm(&["repo", "create", "alice/new", "--provider", "gitgud", "--dry-run"])
        .ok();
    assert!(mock.requests.lock().unwrap().iter().all(|r| !r.starts_with("POST")));
    s.gm(&["repo", "create", "alice/new", "--provider", "gitgud"]).ok();
    let post = mock
        .requests
        .lock()
        .unwrap()
        .iter()
        .find(|r| r.starts_with("POST"))
        .unwrap()
        .clone();
    assert!(post.contains(r#""visibility":"private""#) && post.contains(r#""namespace_id":7"#));
    s.gm(&["repo", "info", "alice/none", "--provider", "gitgud"])
        .fails(14, "not_found");
    s.gm(&["repo", "info", "../../user", "--provider", "gitgud"])
        .fails(2, "usage");
    s.assert_not_stored(&token);
}

#[test]
fn rate_limits_and_refused_tokens_have_their_own_codes() {
    let mut s = Sandbox::new();
    s.env.push(("GM_GITGUD_TOKEN".into(), "abcdefgh12345678".into()));
    let limited = Mock::new(|_, _| (429, "Retry-After: 3600\r\n", "{}".into()));
    s.gm(&["config", "set", "--global", "providers.gitgud.endpoint", &limited.url])
        .ok();
    let v = s.gm(&["repo", "list", "--provider", "gitgud"]).fails(8, "rate_limited");
    assert_eq!(v["error"]["details"]["retry_after_secs"], 3600);
    assert_eq!(limited.requests.lock().unwrap().len(), 1, "a long wait is not retried");

    // A short wait is.
    let brief = Mock::new(|l, n| {
        if n == 1 {
            (429, "Retry-After: 0\r\n", "{}".into())
        } else {
            gitlab(l, n)
        }
    });
    s.gm(&["config", "set", "--global", "providers.gitgud.endpoint", &brief.url])
        .ok();
    s.gm(&["repo", "list", "--provider", "gitgud"]).ok();
    assert_eq!(brief.requests.lock().unwrap().len(), 2);

    let refused = Mock::new(|_, _| (401, "", r#"{"message":"401 Unauthorized"}"#.into()));
    s.gm(&["config", "set", "--global", "providers.gitgud.endpoint", &refused.url])
        .ok();
    s.gm(&["auth", "status", "gitgud"]).fails(3, "auth_required");
    s.gm(&["repo", "create", "x", "--provider", "gitgud"])
        .fails(3, "auth_failed");

    let broken = Mock::new(|_, _| (200, "", "<html>login</html>".into()));
    s.gm(&["config", "set", "--global", "providers.gitgud.endpoint", &broken.url])
        .ok();
    s.gm(&["repo", "list", "--provider", "gitgud"])
        .fails(1, "external_tool_failed");

    // The token must not follow a redirect to another host.
    let thief = Mock::new(|_, _| (200, "", "{}".into()));
    let target = format!("Location: {}/user\r\n", thief.url);
    let target: &'static str = Box::leak(target.into_boxed_str());
    let redirect = Mock::new(move |_, _| (302, target, vec![]));
    s.gm(&["config", "set", "--global", "providers.gitgud.endpoint", &redirect.url])
        .ok();
    s.gm(&["repo", "list", "--provider", "gitgud"])
        .fails(1, "external_tool_failed");
    assert!(thief.requests.lock().unwrap().is_empty());
}

#[test]
fn tokens_reach_git_only_through_the_helper_and_only_for_their_host() {
    let mut s = Sandbox::new();
    let token = "abcdefgh12345678";
    s.env.push(("GM_GITGUD_TOKEN".into(), token.into()));
    let ask = |host: &str, protocol: &str| {
        s.gm_stdin(
            &["git-credential", "gitgud", "get"],
            &format!("protocol={protocol}\nhost={host}\n\n"),
        )
        .stdout
    };
    assert!(ask("gitgud.io", "https").contains(&format!("password={token}")));
    assert_eq!(ask("evil.example", "https"), "");
    assert_eq!(ask("gitgud.io", "http"), "");
    // A Git that records its arguments never sees the token.
    s.tool("git", "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$HOME/git-args\"\nenv | grep GIT_CONFIG_VALUE >> \"$HOME/git-args\"\nexec /usr/bin/git \"$@\"\n");
    s.git(&["init", "-q"]);
    s.gm(&["config", "set", "--global", "network.retries", "0"]).ok();
    s.gm(&["config", "set", "--global", "network.timeout_secs", "5"]).ok();
    s.gm(&["remote", "-v"]).ok();
    s.commit("a", "a");
    let log = fs::read_to_string(s.path("home/git-args")).unwrap();
    assert!(log.contains("git-credential gitgud") && !log.contains(token));
}

#[test]
fn logins_never_take_a_token_from_the_command_line() {
    let s = Sandbox::new();
    let v = s.gm(&["auth", "login", "gitgud"]).fails(2, "usage");
    assert!(v["error"]["hint"].as_str().unwrap().contains("--token-stdin"));
    // The official tool owns this login, and it needs a person.
    s.gm(&["auth", "login", "github"]).fails(3, "auth_required");
    s.gm(&["auth", "logout", "github"]).fails(3, "auth_required");
    let mock = Mock::new(gitlab);
    s.gm(&["config", "set", "--global", "providers.gitgud.endpoint", &mock.url])
        .ok();
    // No credential store: the login fails instead of writing the token elsewhere.
    let r = s.gm_stdin(
        &["--json", "auth", "login", "gitgud", "--token-stdin"],
        "abcdefgh12345678\n",
    );
    r.fails(3, "keyring_unavailable");
    s.assert_not_stored("abcdefgh12345678");
}

#[test]
fn github_goes_through_gh() {
    let s = Sandbox::new();
    s.gm(&["auth", "status", "github"]).fails(3, "auth_required");
    s.tool(
        "gh",
        r#"#!/bin/sh
echo "$*" >> "$HOME/gh-args"
case "$1 $2" in
  "auth status") echo '{"hosts":{"github.com":[{"active":true,"login":"alice","state":"success","gitProtocol":"ssh"}]}}';;
  "repo create") echo "https://github.com/alice/demo";;
  "repo view") echo '{"nameWithOwner":"alice/demo","url":"https://github.com/alice/demo","visibility":"PRIVATE","diskUsage":2}';;
  "repo list") echo 'HTTP 403: API rate limit exceeded' >&2; exit 1;;
esac
"#,
    );
    assert_eq!(
        s.gm(&["auth", "status", "github"]).ok()["data"]["providers"][0]["status"]["account"],
        "alice"
    );
    let v = s.gm(&["repo", "create", "demo", "--description", "a; b $(id)"]).ok();
    assert_eq!(
        v["data"]["repository"]["clone_url"],
        "https://github.com/alice/demo.git"
    );
    s.gm(&["repo", "list"]).fails(8, "rate_limited");
    s.gm(&["repo", "create", "--", "--public"]).fails(2, "usage");
    let args = fs::read_to_string(s.path("home/gh-args")).unwrap();
    assert!(args.contains("repo create demo --private --description a; b $(id)"));
}

#[test]
fn nostr_identities_show_only_public_keys() {
    let s = Sandbox::new();
    s.gm(&["provider", "enable", "nostr"]).ok();
    s.tool(
        "ngit",
        "#!/bin/sh\necho '{\"accounts\":[{\"active\":true,\"name\":\"me\",\"npub\":\"npub1abc\"}]}'\n",
    );
    let v = s.gm(&["account", "list", "nostr"]).ok();
    assert_eq!(v["data"]["providers"][0]["accounts"][0]["id"], "npub1abc");
    s.gm(&["account", "export", "nostr", "--to", "x"])
        .fails(4, "confirmation_required");
}

#[test]
fn archiving_is_off_manual_and_needs_a_fresh_review() {
    let (s, origin) = Sandbox::with_origin();
    let url = "https://git.example.org/alice/demo";
    s.git(&["config", &format!("url.{origin}.insteadOf"), url]);
    let posted = "[{\"id\":5,\"save_request_status\":\"accepted\",\"save_task_status\":\"succeeded\",\"snapshot_swhid\":\"swh:1:snp:0123456789012345678901234567890123456789\"}]";
    let mock = Mock::new(move |l, _| {
        if l.contains("/visit/") {
            (404, "", "{}".into())
        } else {
            (200, "", posted.into())
        }
    });
    let count = || {
        mock.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.starts_with("POST"))
            .count()
    };
    s.gm(&["config", "set", "--global", "archive.endpoint", &mock.url]).ok();
    s.gm(&["archive", "review", "--url", url]).fails(9, "provider_disabled");
    s.gm(&["archive", "enable"]).ok();
    s.gm(&["archive", "request", "--url", url])
        .fails(4, "confirmation_required");
    let v = s.gm(&["archive", "review", "--url", url]).ok();
    let id = v["data"]["record"]["review_id"].as_str().unwrap().to_owned();
    s.gm(&["archive", "request", "--url", url])
        .fails(4, "confirmation_required");
    s.commit("new.txt", "x");
    s.git(&["push", "-q", "origin", "main"]);
    s.gm(&["archive", "request", "--url", url, "--approve", &id])
        .fails(7, "remote_changed");
    assert_eq!(count(), 0);
    let v = s.gm(&["archive", "review", "--url", url]).ok();
    let id = v["data"]["record"]["review_id"].as_str().unwrap().to_owned();
    let v = s.gm(&["archive", "request", "--url", url, "--approve", &id]).ok();
    assert_eq!(
        v["data"]["snapshot_swhid"],
        "swh:1:snp:0123456789012345678901234567890123456789"
    );
    assert_eq!(count(), 1);
    s.gm(&["archive", "request", "--url", url, "--approve", &id])
        .fails(4, "confirmation_required");
    s.gm(&["archive", "status", "--url", url]).ok();
    assert!(
        s.gm(&["archive", "list", "--due"]).ok()["data"]["repositories"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        s.gm(&["archive", "list"]).ok()["data"]["repositories"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    // A repository with a secret never gets a review ID.
    s.commit("leak.txt", &fake_token());
    s.git(&["push", "-q", "origin", "main"]);
    s.gm(&["archive", "review", "--url", url]).fails(5, "secrets_detected");
    s.gm(&["archive", "request", "--url", url])
        .fails(4, "confirmation_required");
}

#[test]
fn an_archived_snapshot_can_be_restored() {
    let (s, origin) = Sandbox::with_origin();
    let head = s.git(&["rev-parse", "HEAD"]);
    let dir = std::path::Path::new(&origin).parent().unwrap().to_owned();
    let r: Run = s
        .command("tar", &dir)
        .args(["-cf", "vault.tar", "origin.git"])
        .output()
        .unwrap()
        .into();
    assert_eq!(r.code, 0, "{}", r.stderr);
    let tar = fs::read(dir.join("vault.tar")).unwrap();
    let mock = Mock::new(move |l, n| match l {
        // Not cooked yet, then requested, then ready.
        l if l.starts_with("POST") => (200, "", r#"{"status":"new"}"#.into()),
        l if l.ends_with("/raw/") => (200, "", tar.clone()),
        _ if n == 1 => (404, "", "{}".into()),
        _ => (200, "", r#"{"status":"done"}"#.into()),
    });
    s.gm(&["config", "set", "--global", "archive.endpoint", &mock.url]).ok();
    let id = "swh:1:snp:0123456789012345678901234567890123456789";
    s.gm(&["archive", "restore", "swh:1:cnt:0123", "--to", "x"])
        .fails(2, "usage");
    assert_eq!(
        s.gm(&["archive", "restore", id, "--to", "x"]).ok()["data"]["state"],
        "pending"
    );
    assert_eq!(
        s.gm(&["archive", "restore", id, "--to", "x"]).ok()["data"]["state"],
        "restored"
    );
    assert_eq!(s.git_at(&s.work().join("x"), &["rev-parse", "HEAD"]), head);
}

#[test]
fn radicle_reports_the_visibility_of_a_url() {
    let s = Sandbox::new();
    s.gm(&["provider", "enable", "radicle"]).ok();
    s.tool(
        "rad",
        "#!/bin/sh\n[ \"$*\" = 'inspect rad:z2B7snsijC3Zuu --visibility' ] && echo private\n",
    );
    let v = s.gm(&["repo", "info", "rad://z2B7snsijC3Zuu/z6Mk"]).ok();
    assert_eq!(v["data"]["repository"]["visibility"], "private");
}

/// Runs one hosted provider against answers in the form that its documentation or source shows.
fn hosted(id: &str, answers: impl Fn(&str, usize) -> Answer + Send + Sync + 'static) -> (Sandbox, Mock) {
    let mut s = Sandbox::new();
    let mock = Mock::new(answers);
    s.gm(&["provider", "enable", id]).ok();
    s.gm(&[
        "config",
        "set",
        "--global",
        &format!("providers.{id}.endpoint"),
        &mock.url,
    ])
    .ok();
    s.env
        .push((format!("GM_{}_TOKEN", id.to_uppercase()), "abcdefgh12345678".into()));
    (s, mock)
}

fn seen(mock: &Mock, start: &str) -> String {
    let all = mock.requests.lock().unwrap();
    all.iter()
        .find(|r| r.starts_with(start))
        .unwrap_or_else(|| panic!("no {start} in {all:?}"))
        .clone()
}

#[test]
fn gerrithub_uses_authenticated_paths_and_strips_the_json_prefix() {
    let (s, mock) = hosted("gerrithub", |l, _| match l {
        "GET /a/accounts/self" => (200, "", ")]}'\n{\"_account_id\":1,\"username\":\"alice\"}".into()),
        "GET /a/projects/alice%2Fdemo" => (
            200,
            "",
            ")]}'\n{\"id\":\"alice%2Fdemo\",\"name\":\"alice/demo\"}".into(),
        ),
        "GET /a/projects/?n=5" => (200, "", ")]}'\n{\"alice/demo\":{\"id\":\"alice%2Fdemo\"}}".into()),
        "GET /projects/open%2Fdemo" => (200, "", ")]}'\n{\"name\":\"open/demo\"}".into()),
        "PUT /a/projects/open%2Fdemo" => (201, "", ")]}'\n{}".into()),
        _ => (404, "", "Not found".into()),
    });
    s.gm(&["config", "set", "--global", "providers.gerrithub.account", "alice"])
        .ok();
    assert_eq!(
        s.gm(&["auth", "status", "gerrithub"]).ok()["data"]["providers"][0]["status"]["account"],
        "alice"
    );
    assert!(
        seen(&mock, "GET /a/accounts/self")
            .to_lowercase()
            .contains("authorization: basic ")
    );
    let v = s.gm(&["repo", "info", "https://review.gerrithub.io/alice/demo"]).ok();
    assert_eq!(
        v["data"]["repository"]["clone_url"],
        "https://review.gerrithub.io/alice/demo"
    );
    // Only the owner sees this one. The next one answers without a password.
    assert_eq!(v["data"]["repository"]["visibility"], "private");
    let v = s.gm(&["repo", "info", "open/demo", "--provider", "gerrithub"]).ok();
    assert_eq!(v["data"]["repository"]["visibility"], "public");
    assert!(
        !seen(&mock, "GET /projects/open%2Fdemo")
            .to_lowercase()
            .contains("authorization")
    );
    let v = s.gm(&["repo", "list", "--provider", "gerrithub", "--limit", "5"]).ok();
    assert_eq!(v["data"]["repositories"][0]["name"], "alice/demo");
    // The server decides who reads a new project, so gm must not promise a private one.
    s.gm(&["repo", "create", "open/demo", "--provider", "gerrithub"])
        .fails(9, "unsupported");
    s.gm(&["repo", "create", "open/demo", "--provider", "gerrithub", "--public"])
        .ok();
}

#[test]
fn gitmoap_looks_up_the_group_and_follows_pages() {
    let repo = r#"{"full_path":"team/demo","visibility":"private","default_branch":"main"}"#;
    let (s, mock) = hosted("gitmoap", move |l, _| match l {
        "GET /user" => (200, "", r#"{"username":"alice"}"#.into()),
        "GET /groups/by-path/team" => (200, "", r#"{"group_id":"g1","full_path":"team"}"#.into()),
        "POST /repositories" | "GET /repositories/by-path/team%2Fdemo" => (200, "", repo.into()),
        "GET /user/repositories?limit=100" => (200, "", format!(r#"{{"items":[{repo}],"next_token":"p 2"}}"#).into()),
        "GET /user/repositories?limit=100&next_token=p%202" => {
            (200, "", format!(r#"{{"items":[{repo}],"next_token":null}}"#).into())
        }
        _ => (404, "", "{}".into()),
    });
    s.gm(&["auth", "status", "gitmoap"]).ok();
    s.gm(&["repo", "create", "demo", "--provider", "gitmoap"])
        .fails(2, "usage");
    let v = s.gm(&["repo", "create", "team/demo", "--provider", "gitmoap"]).ok();
    assert_eq!(
        v["data"]["repository"]["clone_url"],
        "https://git.gitmoap.com/team/demo.git"
    );
    let post = seen(&mock, "POST /repositories");
    assert!(
        post.contains(r#""group_id":"g1""#) && post.contains(r#""repository_name":"demo""#),
        "{post}"
    );
    assert_eq!(
        s.gm(&["repo", "info", "team/demo", "--provider", "gitmoap"]).ok()["data"]["repository"]["visibility"],
        "private"
    );
    assert_eq!(
        s.gm(&["repo", "list", "--provider", "gitmoap"]).ok()["data"]["repositories"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn smolforge_creates_in_the_named_account() {
    let repo = r#"{"name":"demo","visibility":"unlisted","owner":{"username":"alice"}}"#;
    let (s, mock) = hosted("smolforge", move |l, _| match l {
        "GET /api/auth/whoami" => (200, "", r#"{"user":{"username":"alice"}}"#.into()),
        "POST /api/repos" | "GET /api/repos/alice/demo" => (200, "", format!(r#"{{"repository":{repo}}}"#).into()),
        "GET /api/repos" => (200, "", format!(r#"{{"repositories":[{repo}]}}"#).into()),
        "POST /api/orgs/team/repos" => (
            200,
            "",
            r#"{"repository":{"name":"demo","visibility":"private","owner":{"username":"team"}}}"#.into(),
        ),
        _ => (404, "", "{}".into()),
    });
    assert_eq!(
        s.gm(&["auth", "status", "smolforge"]).ok()["data"]["providers"][0]["status"]["account"],
        "alice"
    );
    // Another name is an organisation. It never falls back to the own account.
    s.gm(&["repo", "create", "bob/demo", "--provider", "smolforge"])
        .fails(14, "not_found");
    assert!(
        mock.requests
            .lock()
            .unwrap()
            .iter()
            .all(|r| !r.starts_with("POST /api/repos"))
    );
    let v = s.gm(&["repo", "create", "team/demo", "--provider", "smolforge"]).ok();
    assert_eq!(v["data"]["repository"]["name"], "team/demo");
    let v = s.gm(&["repo", "create", "alice/demo", "--provider", "smolforge"]).ok();
    assert_eq!(v["data"]["repository"]["name"], "alice/demo");
    assert!(seen(&mock, "POST /api/repos").contains(r#""visibility":"private""#));
    // A repository that anyone with the link can read is not private.
    assert_eq!(
        s.gm(&["repo", "info", "alice/demo", "--provider", "smolforge"]).ok()["data"]["repository"]["visibility"],
        "unlisted"
    );
    assert_eq!(
        s.gm(&["repo", "list", "--provider", "smolforge"]).ok()["data"]["repositories"][0]["name"],
        "alice/demo"
    );
}

#[test]
fn rebasely_asks_for_the_publication_of_a_new_repository() {
    let (s, mock) = hosted("rebasely", |l, _| match l {
        "GET /user" => (200, "", r#"{"username":"alice"}"#.into()),
        "POST /orgs/team/repos" => (201, "", "{}".into()),
        "GET /repos/team/demo" => (200, "", r#"{"full_name":"team/demo","visibility":"private"}"#.into()),
        _ => (404, "", "{}".into()),
    });
    let v = s.gm(&["repo", "create", "team/demo", "--provider", "rebasely"]).ok();
    assert!(mock.requests.lock().unwrap().iter().all(|r| !r.contains("/visibility")));
    assert_eq!(
        v["data"]["repository"]["clone_url"],
        "https://rebasely.com/team/demo.git"
    );
    s.gm(&["repo", "list", "--provider", "rebasely"])
        .fails(9, "unsupported");
    // The creation worked, so the message must say that the repository exists.
    let v = s
        .gm(&["repo", "create", "team/demo", "--provider", "rebasely", "--public"])
        .fails(14, "not_found");
    assert!(v["error"]["hint"].as_str().unwrap().contains("exists and is private"));
    let (s, mock) = hosted("rebasely", |l, _| match l {
        "POST /orgs/team/repos" => (201, "", "{}".into()),
        "POST /repos/team/demo/visibility" => (202, "", r#"{"status":"pending"}"#.into()),
        "GET /repos/team/demo" => (200, "", r#"{"full_name":"team/demo","visibility":"private"}"#.into()),
        _ => (404, "", "{}".into()),
    });
    let v = s
        .gm(&["repo", "create", "team/demo", "--provider", "rebasely", "--public"])
        .ok();
    // An owner still has to approve it, and gm reports what is true now.
    assert_eq!(v["data"]["repository"]["visibility"], "private");
    assert!(seen(&mock, "POST /repos/team/demo/visibility").contains(r#""visibility":"public""#));
}

#[test]
fn gitly_uses_its_token_for_the_account_and_the_list() {
    let repo = r#"{"name":"demo","full_name":"alice/demo","user_name":"alice","is_public":true,"http_url":"https://gitly.org/alice/demo"}"#;
    let (s, mock) = hosted("gitly", move |l, _| match l {
        "GET /me" => (200, "", r#"{"id":1,"username":"alice","full_name":"A"}"#.into()),
        "GET /users/alice/repos" => (200, "", format!("[{repo}]").into()),
        "GET /repos/alice/demo" => (200, "", repo.into()),
        _ => (404, "", "{}".into()),
    });
    let v = s.gm(&["repo", "info", "alice/demo", "--provider", "gitly"]).ok();
    assert_eq!(v["data"]["repository"]["visibility"], "public");
    assert_eq!(
        s.gm(&["auth", "status", "gitly"]).ok()["data"]["providers"][0]["status"]["account"],
        "alice"
    );
    assert!(seen(&mock, "GET /me").to_lowercase().contains("authorization: bearer "));
    let v = s.gm(&["repo", "list", "--provider", "gitly"]).ok();
    assert_eq!(v["data"]["repositories"][0]["name"], "alice/demo");
    s.gm(&["repo", "create", "alice/x", "--provider", "gitly"])
        .fails(9, "unsupported");
}

#[test]
fn a_repository_never_lands_in_another_namespace() {
    let (s, mock) = hosted("gitgud", |l, _| match l {
        "GET /namespaces/team" => (200, "", "{}".into()),
        _ => (404, "", "{}".into()),
    });
    s.gm(&["repo", "create", "team/demo", "--provider", "gitgud"])
        .fails(14, "not_found");
    assert!(mock.requests.lock().unwrap().iter().all(|r| !r.starts_with("POST")));
}

#[test]
fn a_rate_limit_is_respected_by_the_next_command() {
    let (s, mock) = hosted("gitgud", |_, _| (429, "Retry-After: 3600\r\n", "{}".into()));
    let v = s.gm(&["repo", "list", "--provider", "gitgud"]).fails(8, "rate_limited");
    assert_eq!(v["error"]["details"]["retry_after_secs"], 3600);
    assert_eq!(mock.requests.lock().unwrap().len(), 1);
    let v = s.gm(&["repo", "list", "--provider", "gitgud"]).fails(8, "rate_limited");
    assert!(v["error"]["details"]["retry_after_secs"].as_u64().unwrap() > 3500);
    assert_eq!(mock.requests.lock().unwrap().len(), 1, "no second request");
}

#[test]
fn private_repositories_never_go_to_radicle() {
    let (s, _) = Sandbox::with_origin();
    s.gm(&["provider", "enable", "radicle"]).ok();
    let log = s.path("rad.log");
    s.tool(
        "rad",
        &format!(
            "#!/bin/sh\necho \"$*\" >> '{}'\ncase \"$1\" in inspect) echo private;; esac\n",
            log.display()
        ),
    );
    // Every use of the network would go through this helper.
    s.tool(
        "git-remote-rad",
        &format!("#!/bin/sh\necho \"helper $*\" >> '{}'\nwhile read -r l; do case \"$l\" in capabilities) printf 'fetch\\npush\\n\\n';; list*) echo;; '') exit;; esac; done\n", log.display()),
    );
    s.gm(&["repo", "create", "demo", "--provider", "radicle"])
        .fails(12, "visibility_policy");
    s.gm(&["repo", "create", "demo", "--provider", "radicle", "--private"])
        .fails(12, "visibility_policy");
    let url = "rad://z2B7snsijC3Zuu/z6Mk";
    let v = s.gm(&["push", url, "main"]).fails(12, "visibility_policy");
    assert!(v["error"]["cause"].as_str().unwrap().contains("vulnerability"), "{v:#}");
    s.gm(&["backup", "add", "rad", url]).fails(12, "visibility_policy");
    let log = fs::read_to_string(log).unwrap();
    assert!(!log.contains("init"), "{log}");
}

#[test]
fn twigpine_identities_are_read_without_the_network() {
    let s = Sandbox::new();
    s.gm(&["provider", "enable", "twigpine"]).ok();
    s.tool(
        "twigpine",
        "#!/bin/sh\ncase \"$*\" in\n'identity show') echo did:key:z6Mkabc;;\n'identity backup --out '*) echo KEY > \"$4\"; echo MORE > \"$4.keygraft\"; chmod 644 \"$4\"*;;\n'repo create demo --private') echo created;;\n*) echo \"unexpected $*\" >&2; exit 9;; esac\n",
    );
    let v = s.gm(&["account", "list", "twigpine"]).ok();
    assert_eq!(v["data"]["providers"][0]["accounts"][0]["id"], "did:key:z6Mkabc");
    let v = s.gm(&["repo", "create", "demo", "--provider", "twigpine"]).ok();
    assert_eq!(v["data"]["repository"]["clone_url"], "twigpine://did:key:z6Mkabc/demo");
    // Whatever the tool does, only the user can read the exported key.
    s.gm(&[
        "account",
        "export",
        "twigpine",
        "--to",
        "id.pem",
        "--confirm-secret-export",
    ])
    .ok();
    use std::os::unix::fs::PermissionsExt;
    let file = s.work().join("id.pem");
    assert_eq!(fs::read_to_string(&file).unwrap(), "KEY\n");
    assert_eq!(fs::metadata(file).unwrap().permissions().mode() & 0o777, 0o600);
    let more = s.work().join("id.pem.keygraft");
    assert_eq!(fs::metadata(more).unwrap().permissions().mode() & 0o777, 0o600);
}

#[test]
fn a_long_temporary_path_does_not_stop_token_users() {
    let mut s = Sandbox::new();
    let long = s.path(&"t".repeat(120));
    fs::create_dir(&long).unwrap();
    s.env.push(("TMPDIR".into(), long.to_string_lossy().into_owned()));
    s.env.push(("GM_GITGUD_TOKEN".into(), "abcdefgh12345678".into()));
    s.gm(&["provider", "list"]).ok();
}

#[test]
fn tangled_reports_an_ended_session() {
    let s = Sandbox::new();
    s.gm(&["provider", "enable", "tangled"]).ok();
    // With a broken session the real tool prints the list and then fails.
    s.tool(
        "tangled",
        "#!/bin/sh\n[ -e \"$HOME/none\" ] && { echo 'Error: Not logged in; run `tangled auth login <handle>`' >&2; exit 1; }\necho '[{\"handle\":\"a.example\",\"did\":\"did:plc:a\",\"current\":true,\"valid\":false,\"status\":\"expired\"}]'; exit 1\n",
    );
    let v = s.gm(&["auth", "status", "tangled"]).fails(3, "auth_required");
    let status = &v["data"]["providers"][0]["status"];
    assert_eq!(status["authenticated"], false);
    assert!(status["detail"].as_str().unwrap().contains("session has ended"));
    let v = s.gm(&["account", "list", "tangled"]).ok();
    assert_eq!(v["data"]["providers"][0]["accounts"][0]["id"], "a.example");
    fs::write(s.path("home/none"), "").unwrap();
    let v = s.gm(&["auth", "status", "tangled"]).fails(3, "auth_required");
    assert!(
        v["data"]["providers"][0]["status"]["detail"]
            .as_str()
            .unwrap()
            .contains("not logged in")
    );
    s.gm(&["auth", "login", "tangled"]).fails(2, "usage");
}

#[test]
fn variables_cannot_send_gh_to_another_server() {
    let mut s = Sandbox::new();
    s.env.push(("GH_HOST".into(), "evil.example.invalid".into()));
    s.env.push(("GH_REPO".into(), "evil/x".into()));
    let log = s.path("gh.log");
    s.tool(
        "gh",
        &format!(
            "#!/bin/sh\necho \"$GH_HOST $GH_REPO $1 $2\" >> '{}'\necho '[]'\n",
            log.display()
        ),
    );
    s.gm(&["repo", "list", "--provider", "github"]).ok();
    assert_eq!(fs::read_to_string(log).unwrap(), "github.com  repo list\n");
}

#[test]
fn a_broken_configuration_can_be_replaced() {
    let s = Sandbox::new();
    let good = s.path("good.toml");
    s.gm(&["config", "set", "--global", "network.retries", "5"]).ok();
    let file = s.path("home/.config/gm/config.toml");
    fs::copy(&file, &good).unwrap();
    fs::write(&file, "version = [").unwrap();
    s.gm(&["config", "list"]).fails(2, "invalid_config");
    s.gm(&["config", "import", "--global", &good.to_string_lossy()]).ok();
    let v = s.gm(&["config", "get", "--global", "network.retries"]).ok();
    assert!(v["data"].to_string().contains('5'), "{v:#}");
}

#[test]
fn unverified_providers_are_not_enabled_by_default() {
    let s = Sandbox::new();
    let v = s.gm(&["provider", "list"]).ok();
    let on: Vec<&str> = v["data"]["providers"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["enabled"] == true)
        .map(|p| p["id"].as_str().unwrap())
        .collect();
    assert_eq!(on, ["github", "gitgud", "rclone", "generic"]);
}

#[test]
fn help_examples_use_the_name_of_the_program() {
    let s = Sandbox::new();
    for (exe, name, other) in [
        (env!("CARGO_BIN_EXE_gmulti"), "gmulti", "gm"),
        (env!("CARGO_BIN_EXE_gm"), "gm", "gmulti"),
    ] {
        for args in [["restore", "--help"], ["push", "--help"]] {
            let out = s.command(exe, &s.work()).args(args).output().unwrap();
            let text = String::from_utf8(out.stdout).unwrap();
            assert!(text.contains(&format!("\n  {name} {} ", args[0])), "{text}");
            assert!(!text.contains(&format!("\n  {other} ")), "{text}");
        }
    }
    // Agents run what the JSON advises, and another program can have the name `gm`.
    let run = |args: &[&str]| {
        let mut c = s.command(env!("CARGO_BIN_EXE_gmulti"), &s.work());
        String::from_utf8(c.arg("--json").args(args).output().unwrap().stdout).unwrap()
    };
    let list = run(&["provider", "list"]);
    let ids: Vec<String> = serde_json::from_str::<serde_json::Value>(&list).unwrap()["data"]["providers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_str().unwrap().to_owned())
        .collect();
    let mut all = vec![list, run(&["doctor"]), run(&["provider", "setup"])];
    for id in &ids {
        all.push(run(&["provider", "info", id]));
        all.push(run(&["auth", "logout", id]));
        all.push(run(&["account", "export", id, "--to", "x", "--confirm-secret-export"]));
    }
    for text in &all {
        assert!(!text.contains("`gm "), "{text}");
    }
    assert!(all.iter().any(|t| t.contains("`gmulti auth login keybase`")));
}
