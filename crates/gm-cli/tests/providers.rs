//! Every provider goes through the test that `gmulti provider verify` runs with real services.
//! Here substitutes stand in their place, so only gm's own part is shown to work.

mod common;

use common::fake_token;
use common::world::{NAME, World};
use serde_json::{Value, json};
use std::path::Path;

/// What the common test can show. The other features have tests of their own.
const TESTED: &[&str] = &[
    "auth_status",
    "repo_create",
    "repo_list",
    "repo_info",
    "visibility",
    "push",
    "force_push",
    "branch_create",
    "branch_delete",
    "tags",
    "clone",
    "fetch",
    "restore",
    "lfs",
];

/// Runs the test and compares the result with what gm says about the provider: every feature that
/// it calls implemented must have passed, apart from `except`.
#[track_caller]
fn complete(w: &World, id: &str, args: &[&str], except: &[&str]) -> Value {
    let record = w.verify(id, args);
    let checks = record["checks"].as_array().unwrap();
    let passed: Vec<&str> = checks
        .iter()
        .filter(|c| c["result"] == "passed")
        .flat_map(|c| c["covers"].as_array().unwrap())
        .map(|c| c.as_str().unwrap())
        .collect();
    let info = w.s.gm(&["provider", "info", id]).ok();
    let info = &info["data"];
    assert_eq!(info["verified"]["url"], record["url"]);
    for c in TESTED {
        let one = &info["capabilities"][c];
        let implemented = one["implementation"] == "implemented";
        assert!(implemented || one["implementation"] == "unsupported", "{id} {c}: {one}");
        assert_eq!(
            passed.contains(c),
            implemented && !except.contains(c),
            "{id} {c}: {one}\n{record:#}"
        );
    }
    // The second run finds the repository of the first one and leaves nothing new behind.
    let before = count(&w.srv);
    let again = w.verify(id, args);
    assert_eq!(again["url"], record["url"]);
    assert_eq!(count(&w.srv), before, "a second repository appeared");
    record
}

fn count(dir: &Path) -> usize {
    let Ok(all) = std::fs::read_dir(dir) else { return 0 };
    let dirs: Vec<_> = all.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    if dir.join("HEAD").exists() {
        return 1;
    }
    dirs.iter().map(|d| count(d)).sum()
}

#[test]
fn github() {
    let w = World::new("github");
    w.script(
        "gh",
        &format!(
            r#"
info() {{ v=PRIVATE; [ -e "$(at "$1")/private" ] || v=PUBLIC
  printf '{{"nameWithOwner":"%s","url":"https://%s","visibility":"%s","defaultBranchRef":{{"name":"{NAME}"}},"diskUsage":3}}' "${{1#github.com/}}" "$1" "$v"; }}
r=github.com/alice/{NAME}
case "$1 $2" in
  'auth status') echo '{{"hosts":{{"github.com":[{{"active":true,"state":"success","login":"alice","gitProtocol":"https"}}]}}}}';;
  'repo create') [ -d "$(at $r)" ] && {{ echo "GraphQL: Name already exists on this account" >&2; exit 1; }}
    mk "$r" "${{4#--}}"; echo "https://$r";;
  'repo view') [ -d "$(at "$3")" ] || {{ echo 'GraphQL: Could not resolve to a Repository' >&2; exit 1; }}; info "$3";;
  'repo list') echo "[$(info "$r")]";;
  *) exit 9;;
esac"#
        ),
    );
    complete(&w, "github", &["--create", &format!("alice/{NAME}")], &[]);
}

fn hosted(id: &str, args: &[&str], except: &[&str]) -> World {
    let (w, name) = World::hosted(id);
    let mut all = vec!["--create", name.as_str()];
    all.extend(args);
    complete(&w, id, &all, except);
    w
}

#[test]
fn gitgud() {
    hosted("gitgud", &[], &[]);
}
#[test]
fn gitmoap() {
    hosted("gitmoap", &[], &[]);
}
#[test]
fn smolforge() {
    let w = World::new("smolforge");
    w.sf();
    complete(&w, "smolforge", &["--create", &format!("alice/{NAME}")], &[]);
}
#[test]
fn rebasely() {
    hosted("rebasely", &[], &[]);
}
#[test]
fn gitly() {
    let (w, name) = World::hosted("gitly");
    w.make(&format!("gitly.org/{name}"), true);
    complete(&w, "gitly", &["--repo", &format!("https://gitly.org/{name}")], &[]);
}

#[test]
fn gitflow() {
    let mut w = World::new("gitflow");
    w.s.env.push(("GM_GITFLOW_TOKEN".into(), "abcdefgh12345678".into()));
    w.make(&format!("gitflow.cloud/alice/{NAME}"), false);
    let url = format!("https://gitflow.cloud/alice/{NAME}.git");
    complete(&w, "gitflow", &["--repo", &url], &[]);
}

#[test]
fn generic() {
    let w = World::new("generic");
    let path = w.srv.join("own.git");
    // Nobody can ask a directory whether strangers read it.
    let except = &["visibility"];
    complete(&w, "generic", &["--create", &path.to_string_lossy()], except);
    // The server of a stranger answers without a password.
    w.make("git.example.org/a/b", false);
    let v = w.s.gm(&["repo", "info", "https://git.example.org/a/b"]).ok();
    assert_eq!(v["data"]["repository"]["visibility"], "public");
    w.make("git.example.org/a/c", true);
    let v = w.s.gm(&["repo", "info", "https://git.example.org/a/c"]).ok();
    assert_eq!(v["data"]["repository"]["visibility"], "unknown");
}

#[test]
fn a_repository_with_other_content_is_never_a_test_repository() {
    let w = World::new("generic");
    let url = w.s.bare("theirs.git");
    w.s.git(&["push", "-q", &url, "HEAD:refs/heads/main"]);
    let before = w.s.refs(&url);
    let v =
        w.s.gm(&["provider", "verify", "generic", "--repo", &url])
            .fails(1, "rejected");
    assert!(v["error"]["cause"].as_str().unwrap().contains("refs/heads/main"));
    // The same with a branch that has the name of the marker, but not its first commit.
    w.s.git_at(Path::new(&url), &["branch", "-m", "main", "gmulti-verify"]);
    w.s.gm(&["provider", "verify", "generic", "--repo", &url])
        .fails(1, "rejected");
    assert_eq!(w.s.refs(&url).len(), before.len());
    // A failed step makes the command fail, and the record names it.
    let own = w.s.bare("refuses.git");
    w.s.hook(
        &own,
        "update",
        "#!/bin/sh\ncase \"$1\" in refs/tags/*) echo no tags >&2; exit 1;; esac\n",
    );
    let v = w.s.gm(&["provider", "verify", "generic", "--repo", &own]);
    assert_eq!(v.code, 11, "{}", v.stdout);
    let info = w.s.gm(&["provider", "info", "generic"]).ok();
    let checks = info["data"]["verified"]["checks"].as_array().unwrap().clone();
    let tag = checks.iter().find(|c| c["name"] == "tag").unwrap();
    assert_eq!(tag["result"], "failed");
}

#[test]
fn rclone() {
    let w = World::new("rclone");
    w.rclone();
    complete(&w, "rclone", &["--create", &format!("enc/{NAME}")], &[]);
}
#[test]
fn filebase() {
    let w = World::new("filebase");
    w.rclone();
    complete(&w, "filebase", &["--create", &format!("enc/{NAME}")], &[]);
}
fn tangled_world() -> World {
    let mut w = World::new("tangled");
    w.script(
        "tangled",
        r#"case "$*" in
  'auth status --template json') echo '[{"handle":"alice.example","did":"did:plc:abc","current":true,"valid":true,"status":"active"}]';;
  'repo create --visibility '*) for a in "$@"; do last=$a; done
    [ "$4" = private ] && at=knot1.tangled.sh/did:plc:repo || at=tangled.org/alice.example/$last
    mk "$at" "$4"; echo "{\"url\":\"https://tangled.org/alice.example/$last\"}";;
  *) echo "unexpected $*" >&2; exit 9;; esac"#,
    );
    w.api("tangled", |l, srv, me| match l {
        "GET /xrpc/com.atproto.identity.resolveHandle?handle=alice.example" => Some(json!({ "did": "did:plc:abc" })),
        "GET /did%3Aplc%3Aabc" => Some(json!({ "service": [{ "id": "#atproto_pds", "serviceEndpoint": me }] })),
        _ if l.starts_with("GET /xrpc/com.atproto.repo.listRecords?repo=did%3Aplc%3Aabc") => {
            // Repositories have other records since 2026-12, with the name at the end of the address.
            let public = srv.join("tangled.org/alice.example").join(NAME).exists();
            let private = srv.join("knot1.tangled.sh/did:plc:repo").exists();
            let one = json!({ "uri": format!("at://did:plc:abc/org.tangled.repo.declaration/{NAME}"),
                "value": { "repo": "did:plc:repo" } });
            let here = (public || private) && l.contains("collection=org.tangled.repo.declaration&");
            Some(json!({ "records": if here { vec![one] } else { vec![] } }))
        }
        "GET /did%3Aplc%3Arepo" => Some(json!({ "service": [
            { "id": "#atproto_pds", "serviceEndpoint": "https://knot1.tangled.sh" },
            { "id": "#tangled_knot", "serviceEndpoint": "https://knot1.tangled.sh/repo/a5" }] })),
        _ => None,
    });
    w
}
#[test]
fn tangled() {
    let w = tangled_world();
    complete(&w, "tangled", &["--create", NAME, "--public"], &[]);
}
/// tangled.org does not show a private repository even to its owner, but its knot does.
#[test]
fn tangled_private() {
    let w = tangled_world();
    let r = complete(&w, "tangled", &["--create", NAME, "--private"], &[]);
    assert_eq!(r["url"], "https://knot1.tangled.sh/did:plc:repo");
    let v =
        w.s.gm(&[
            "repo",
            "info",
            "--provider",
            "tangled",
            &format!("alice.example/{NAME}"),
        ])
        .ok();
    assert_eq!(v["data"]["repository"]["visibility"], "private", "{v:#}");
    assert_eq!(v["data"]["repository"]["clone_url"], r["url"]);
}

#[test]
fn radicle() {
    let w = World::new("radicle");
    w.rad();
    complete(&w, "radicle", &["--create", NAME, "--public"], &[]);
}

#[test]
fn iris() {
    let w = World::new("iris");
    std::fs::create_dir(w.s.path("home/.hashtree")).unwrap();
    std::fs::write(w.s.path("home/.hashtree/keys"), "x\n").unwrap();
    // The first push makes the repository; before it an address is an error.
    w.s.tool(
        "git-remote-htree",
        "#!/bin/sh\nd=${2#htree://}; m=${d#*#}; d=$FAKE_SRV/${d%#*}\n[ \"$m\" = private ] || [ ! -e \"$d/private\" ] || { echo 'Error: This repo is private (author-only).' >&2; exit 1; }\nwhile read -r cmd rest; do case \"$cmd\" in\n  capabilities) printf 'connect\\n\\n';;\n  connect) [ -d \"$d\" ] || [ \"$rest\" = git-upload-pack ] || { git init -q --bare \"$d\" >&2; [ \"$m\" != private ] || touch \"$d/private\"; }\n    [ -d \"$d\" ] || { echo 'Error: No repository root observed' >&2; exit 1; }\n    echo; exec git \"${rest#git-}\" \"$d\";;\n  '') exit;;\nesac; done\n",
    );
    w.script(
        "htree",
        r#"case "$*" in
  'user list --json') echo '[{"npub":"npub1abc","alias":"self","default":true,"can_sign":true}]';;
  repos*) echo 'Repositories:'; for d in "$FAKE_SRV"/npub1abc/*; do [ -d "$d" ] && echo "  htree://npub1abc/$(basename "$d")"; done; exit 0;;
  *) echo "unexpected $*" >&2; exit 9;; esac"#,
    );
    complete(&w, "iris", &["--create", NAME, "--public"], &[]);
    let secret = "gmulti-verify-private";
    let record = complete(&w, "iris", &["--create", secret, "--private"], &[]);
    let url = format!("htree://npub1abc/{secret}#private");
    assert_eq!(record["url"], url);
    let v = w.s.gm(&["repo", "info", &url, "--provider", "iris"]).ok();
    assert_eq!(v["data"]["repository"]["visibility"], "private");
    // Without the mark nobody can know, so gm does not claim anything.
    let v = w.s.gm(&["repo", "info", secret, "--provider", "iris"]).ok();
    assert_eq!(v["data"]["repository"]["visibility"], "unknown");
    // The key of a shared repository would end in the settings of Git and in messages.
    let shared = format!("htree://npub1abc/x#k={}", "a1".repeat(32));
    let r = w.s.gm(&["backup", "add", "shared", &shared]);
    assert!(!r.stdout.contains("a1a1a1") && !r.stderr.contains("a1a1a1"));
    r.fails(2, "invalid_url");
    // A second repository with the name would replace the first one.
    let create = ["repo", "create", NAME, "--provider", "iris", "--public"];
    w.s.gm(&create).fails(1, "rejected");
    // The servers keep everything, so the creation must not send a commit of an invented author.
    let create = ["repo", "create", "clean", "--provider", "iris", "--public"];
    w.s.gm(&create).ok();
    let all = ["cat-file", "--batch-all-objects", "--batch-check=%(objecttype)"];
    assert_eq!(w.s.git_at(&w.srv.join("npub1abc/clean"), &all), "tree");
    // What an interrupted run leaves there is finished, also that of an older version.
    let tree = w.s.git(&["rev-parse", "HEAD^{tree}"]);
    for (name, spec) in [
        ("started", format!("{tree}:refs/tags/gmulti-create")),
        ("older", "HEAD:refs/heads/gmulti-create".into()),
    ] {
        let left = w.srv.join("npub1abc").join(name);
        w.s.git(&["init", "-q", "--bare", &left.to_string_lossy()]);
        w.s.git(&["push", "-q", &left.to_string_lossy(), &spec]);
        let create = ["repo", "create", name, "--provider", "iris", "--public"];
        w.s.gm(&create).ok();
        assert_eq!(w.s.git(&["ls-remote", &left.to_string_lossy()]), "");
        w.s.gm(&create).fails(1, "rejected");
    }
}

#[test]
fn freenet() {
    let w = World::new("freenet");
    w.helper("freenet");
    w.script(
        "freenet-git",
        r#"case "$1" in
  whoami) printf 'Alice <a@example.invalid>\n  freenet:id:abc\n'
    for d in "$FAKE_SRV"/P/*; do [ -d "$d" ] && echo "  freenet:P/$(basename "$d")"; done; exit 0;;
  create) [ "$4 $5" = '--default-branch refs/heads/gmulti-verify' ] || exit 9
    mk "P/$3"; echo "  git URL:     freenet::P/$3";;
  *) echo "unexpected $*" >&2; exit 9;; esac"#,
    );
    complete(&w, "freenet", &["--create", NAME], &[]);
}

#[test]
fn twigpine() {
    let mut w = World::new("twigpine");
    w.helper("twigpine");
    w.script(
        "twigpine",
        r#"case "$*" in
  'identity show') echo did:key:z6Mkabc;;
  'repo create '*) case "$*" in *--private*) v=private;; esac; mk "twigpine://did:key:z6Mkabc/$3" $v;;
  # Printed by twigpine 0.10.1. Strangers get nothing about a private repository.
  'repo list') printf 'Repositories (z6Mkabc...)\n\n'; [ -e "$(at "twigpine://did:key:z6Mkabc/gmulti-verify")" ] &&
    echo '  gmulti-verify             private   2026-12-31  Only for automatic tests; may be deleted'; exit 0;;
  'repo info gmulti-verify') [ -e "$(at "twigpine://did:key:z6Mkabc/$3")" ] || { echo "Error: repository 'z6Mkabc/$3' not found" >&2; exit 1; }
    printf 'Repository: z6Mkabc/gmulti-verify\n  Public:     false\n  Branch:     gmulti-verify\n';;
  *) echo "unexpected $*" >&2; exit 9;; esac"#,
    );
    w.api("twigpine", |l, srv, _| {
        let at = srv.join("did:key:z6Mkabc").join(NAME);
        let v = json!({ "name": NAME, "owner_did": "did:key:z6Mkabc", "default_branch": NAME,
            "is_public": !at.join("private").exists() });
        match l {
            "GET /api/v1/repos?owner=z6Mkabc" if at.join("private").exists() => Some(json!([])),
            _ if !at.exists() || at.join("private").exists() => None,
            "GET /api/v1/repos?owner=z6Mkabc" => Some(json!([v])),
            _ => (l == format!("GET /api/v1/repos/z6Mkabc/{NAME}")).then_some(v),
        }
    });
    complete(&w, "twigpine", &["--create", NAME], &[]);
}

#[test]
fn keybase() {
    let w = World::new("keybase");
    w.helper_by_name("keybase");
    w.script(
        "keybase",
        r#"case "$*" in
  'status --json') echo '{"Username":"alice","LoggedIn":true,"Device":{"name":"laptop"}}';;
  'git create '*) mk "private/alice/$3" private; echo "Repo created! You can clone it with: git clone keybase://private/alice/$3";;
  'git list') echo 'personal repos:'; for d in "$FAKE_SRV"/private/alice/*; do n=$(basename "$d"); echo "  $n  keybase://private/alice/$n"; done;;
  *) echo "unexpected $*" >&2; exit 9;; esac"#,
    );
    complete(&w, "keybase", &["--create", NAME], &[]);
}

/// A relay and a GRASP server at one address, as in reality.
struct Nostr {
    w: World,
    npub: String,
    /// Files whose existence changes what the server does.
    open: std::path::PathBuf,
    asked: std::path::PathBuf,
}

/// `private` makes a server with GRASP-08: it talks only to those who prove who they are.
fn nostr_world(private: bool) -> Nostr {
    use k256::schnorr::{Signature, SigningKey, VerifyingKey, signature::hazmat::*};
    use sha2::{Digest, Sha256};
    use std::io::{Read, Write};
    use tokio_tungstenite::tungstenite::{Message, accept};
    let mut w = World::new("nostr");
    w.helper("nostr");
    let key = SigningKey::from_bytes(&[7; 32].into()).unwrap();
    let author = key.verifying_key().to_bytes();
    let text = |hrp: &str, b: &[u8]| bech32::encode::<bech32::Bech32>(bech32::Hrp::parse(hrp).unwrap(), b).unwrap();
    let (npub, nsec) = (text("npub", &author), text("nsec", &[7; 32]));
    let author = hex::encode(author);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let host = listener.local_addr().unwrap().to_string();
    let (open, asked) = (w.s.path("open"), w.s.path("asked"));
    let mut clone = vec!["clone".to_owned(), format!("http://{host}/{npub}/{NAME}.git")];
    if !private {
        clone.push(format!("https://grasp.invalid/{npub}/{NAME}.git"));
    }
    let event = move |name: &str, signed: bool| {
        let mut tags = json!([["d", name], ["name", name], clone]);
        if private {
            tags.as_array_mut().unwrap().push(json!(["private", "true"]));
        }
        let id = Sha256::digest(json!([0, author, 1_700_000_000, 30617, tags, ""]).to_string());
        let sig: Signature = key.sign_prehash(if signed { &id } else { &[1; 32] }).unwrap();
        json!({ "id": hex::encode(id), "pubkey": author, "created_at": 1_700_000_000, "kind": 30617,
            "tags": tags, "content": "", "sig": hex::encode(sig.to_bytes()) })
    };
    // The answer to the challenge must be a signed event for this relay.
    let proves = |e: &Value, relay: &str| {
        let id = Sha256::digest(json!([0, e["pubkey"], e["created_at"], 22242, e["tags"], ""]).to_string());
        let bytes = |v: &Value| hex::decode(v.as_str().unwrap()).unwrap();
        let sig = Signature::try_from(bytes(&e["sig"]).as_slice()).unwrap();
        let key = VerifyingKey::from_bytes(bytes(&e["pubkey"]).as_slice().try_into().unwrap()).unwrap();
        e["tags"] == json!([["relay", relay], ["challenge", "c1"]]) && key.verify_prehash(&id, &sig).is_ok()
    };
    let made = w.srv.join(&npub).join(NAME);
    let (open2, asked2, relay) = (open.clone(), asked.clone(), format!("ws://{host}"));
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut head = [0; 2048];
            let mut n = 0;
            while !head[..n].windows(4).any(|x| x == b"\r\n\r\n") {
                n = stream.peek(&mut head).unwrap();
            }
            let request = String::from_utf8_lossy(&head[..n]).to_lowercase();
            if !request.contains("upgrade: websocket") {
                let _ = stream.read(&mut head);
                let (status, body) = match request.split(' ').nth(1).unwrap() {
                    "/" if private => (200, r#"{"supported_grasps":["GRASP-01","GRASP-08"]}"#),
                    "/" => (200, r#"{"supported_grasps":["GRASP-01"]}"#),
                    _ if private && !open2.exists() => (401, ""),
                    _ => (200, "refs"),
                };
                let size = body.len();
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} X\r\ncontent-length: {size}\r\nconnection: close\r\n\r\n{body}"
                );
                continue;
            }
            let Ok(mut socket) = accept(stream) else { continue };
            let say = |v: Value| Message::text(v.to_string());
            let mut known = !private;
            if private {
                let _ = socket.send(say(json!(["AUTH", "c1"])));
            }
            while let Ok(Message::Text(question)) = socket.read() {
                let q: Value = serde_json::from_str(&question).unwrap();
                if q[0] == "AUTH" {
                    known = proves(&q[1], &relay);
                    std::fs::write(&asked2, "").unwrap();
                    let _ = socket.send(say(json!(["OK", q[1]["id"], known, ""])));
                    continue;
                }
                assert_eq!(q[2]["kinds"], json!([30617]));
                if !known {
                    let _ = socket.send(say(json!(["CLOSED", "gm", "auth-required: who are you?"])));
                    continue;
                }
                // Whoever runs a relay can invent events, but not signatures.
                let _ = socket.send(say(json!(["EVENT", "gm", event("forged", false)])));
                if made.exists() {
                    let _ = socket.send(say(json!(["EVENT", "gm", event(NAME, true)])));
                }
                let _ = socket.send(say(json!(["EOSE", "gm"])));
            }
        }
    });
    w.s.git(&["config", "--global", "nostr.relay-default-set", &format!("ws://{host}")]);
    w.s.git(&[
        "config",
        "--global",
        "nostr.grasp-default-set",
        &format!("http://{host}"),
    ]);
    w.s.env.push(("FAKE_NPUB".into(), npub.clone()));
    w.s.env.push(("FAKE_NSEC".into(), nsec));
    // The real one ends with this error when there is no branch that it could push.
    w.script(
        "ngit",
        r#"case "$*" in
  'account whoami --json --offline') echo "{\"accounts\":[{\"npub\":\"$FAKE_NPUB\",\"name\":\"alice\",\"active\":true}]}";;
  'account export-keys --secret') echo "$FAKE_NSEC";;
  "--signer $FAKE_NPUB init --name "*) [ "$5" = "$7" ] || exit 9
    git rev-parse -q --verify 'HEAD^{commit}' >/dev/null || exit 9
    u=nostr://$FAKE_NPUB/$5; mk "$u"; git config remote.origin.url "$u"
    for b in main master; do git push -q "$(at "$u")" "$b" 2>/dev/null && { echo '{}'; exit 0; }; done
    echo '{"command_status":"error","error":"set remote origin to nostr url and tried to push main or master branch but they dont exist yet"}'; exit 1;;
  *) echo "unexpected $*" >&2; exit 9;; esac"#,
    );
    Nostr { w, npub, open, asked }
}

#[test]
fn nostr() {
    let n = nostr_world(false);
    complete(&n.w, "nostr", &["--create", NAME, "--public"], &[]);
    let v = n.w.s.gm(&["repo", "list", "--provider", "nostr"]).ok();
    assert_eq!(v["data"]["repositories"].as_array().unwrap().len(), 1, "{v:#}");
    assert_eq!(v["data"]["repositories"][0]["visibility"], "public");
    assert!(!n.asked.exists(), "gm said who it is although nobody asked");
    // `ngit init` would replace the announcement of the first one.
    n.w.s
        .gm(&["repo", "create", NAME, "--provider", "nostr", "--public"])
        .fails(1, "rejected");
}

#[test]
fn nostr_keeps_a_private_repository_only_on_servers_that_refuse_strangers() {
    let n = nostr_world(true);
    complete(&n.w, "nostr", &["--create", NAME, "--private"], &[]);
    let url = format!("nostr://{}/{NAME}", n.npub);
    let info = |name: &str| {
        let v = n.w.s.gm(&["repo", "info", name, "--provider", "nostr"]).ok();
        v["data"]["repository"]["visibility"].clone()
    };
    assert_eq!(info(NAME), "private");
    assert!(n.asked.exists());
    // The announcement still says "private", but now everybody can read the repository.
    std::fs::write(&n.open, "").unwrap();
    assert_eq!(info(&url), "public");

    // The usual servers are public, whatever the announcement says.
    let n = nostr_world(false);
    let create = ["repo", "create", NAME, "--provider", "nostr", "--private"];
    n.w.s.gm(&create).fails(12, "visibility_policy");
    n.w.s.git(&["config", "--global", "--unset", "nostr.grasp-default-set"]);
    n.w.s.gm(&create).fails(2, "invalid_config");
    // Private is also what gm makes when nothing is said.
    n.w.s.gm(&create[..5]).fails(2, "invalid_config");
    assert_eq!(count(&n.w.srv), 0);
}

/// The relays tell what a repository should be. Only a Git server can show that it has the commits.
#[test]
fn nostr_counts_the_servers_that_have_the_commits() {
    let n = nostr_world(false);
    let s = &n.w.s;
    s.gm(&["repo", "create", NAME, "--provider", "nostr", "--public"]).ok();
    let origin = s.bare("origin.git");
    s.git(&["remote", "add", "origin", &origin]);
    s.gm(&["config", "set", "primary_visibility", "public"]).ok();
    s.gm(&["backup", "add", "far", &format!("nostr://{}/{NAME}", n.npub)])
        .ok();
    let v = s.gm(&["push", "origin", "HEAD"]).ok();
    let t = &v["data"]["sync"]["targets"][0];
    assert_eq!(
        (&t["status"], &t["replication"]["state"]),
        (&json!("waiting"), &json!("waiting"))
    );

    let there = n.w.srv.join("grasp.invalid").join(&n.npub);
    std::fs::create_dir_all(&there).unwrap();
    std::os::unix::fs::symlink(n.w.srv.join(&n.npub).join(NAME), there.join(NAME)).unwrap();
    let v = s.gm(&["sync", "--retry-failed"]).ok();
    let t = &v["data"]["targets"][0];
    assert_eq!(
        (&t["status"], &t["replication"]["copies"]),
        (&json!("up_to_date"), &json!(1))
    );
    let v = s.gm(&["sync", "--verify"]).ok();
    assert_eq!(v["data"]["targets"][0]["replication"]["state"], "confirmed");
}

/// Outside of a repository Git does not set `GIT_DIR`, and some helpers stop without it.
#[test]
fn a_helper_works_outside_of_a_repository() {
    let n = nostr_world(false);
    let s = &n.w.s;
    s.gm(&["repo", "create", NAME, "--provider", "nostr", "--public"]).ok();
    let url = format!("nostr://{}/{NAME}", n.npub);
    s.gm(&["push", &url, "HEAD:refs/heads/main"]).ok();
    let elsewhere = s.path("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    let out = s
        .command(env!("CARGO_BIN_EXE_gm"), &elsewhere)
        .args(["restore", "--from-remote", &url, "--to", "copy"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(elsewhere.join("copy/a").exists());
}

/// Some official tools send commits while they create a repository.
#[test]
fn creating_a_repository_sends_nothing_that_was_not_scanned() {
    let n = nostr_world(false);
    let s = &n.w.s;
    s.commit("key.txt", &format!("TOKEN={}\n", fake_token()));
    s.gm(&["repo", "create", NAME, "--provider", "nostr", "--public"]).ok();
    let there = n.w.srv.join(&n.npub).join(NAME);
    assert_eq!(s.git(&["ls-remote", &there.to_string_lossy()]), "");
    assert_eq!(s.git(&["config", "--default", "none", "nostr.repo"]), "none");

    // `rad init` has no such way out, so the branch is scanned before.
    let w = World::new("radicle");
    w.rad();
    w.s.commit("key.txt", &format!("TOKEN={}\n", fake_token()));
    w.s.gm(&["repo", "create", NAME, "--provider", "radicle", "--public"])
        .fails(5, "secrets_detected");
    assert_eq!(count(&w.srv), 0);
}

/// A new provider must not be forgotten here.
#[test]
fn every_provider_has_a_test() {
    let w = World::new("generic");
    let source = include_str!("providers.rs");
    for p in w.s.gm(&["provider", "list"]).ok()["data"]["providers"]
        .as_array()
        .unwrap()
    {
        let name = p["id"].as_str().unwrap().replace('-', "_");
        assert!(
            source.contains(&format!("#[test]\nfn {name}() {{")),
            "{name} has no test"
        );
    }
}
