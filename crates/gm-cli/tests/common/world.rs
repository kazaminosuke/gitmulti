//! Substitutes for the services of all providers. Every address leads to a bare repository below
//! `srv/`, and every official tool is a small script that prints what the real one prints.
//!
//! The scripts imitate only what the source code or a run of the real program showed. The real
//! programs were tried by hand with `gmulti provider verify`; see docs/PROVIDERS.md.

use super::{FAKE_RCLONE, Mock, Sandbox};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, OnceLock};

pub const NAME: &str = "gmulti-verify";

/// Turns an address into a directory below `srv/`.
const MAP: &str = r#"
at() { echo "$FAKE_SRV/$(echo "$1" | sed -E 's,^[a-z-]+:/*,,; s,^[^/@]*@,,; s,\.git(/|$),\1,; s,/info/lfs$,,; s,/$,,; s,^(z[A-Za-z0-9]+)/z[A-Za-z0-9]+$,\1,')"; }
mk() { git init -q --bare "$(at "$1")" && git --git-dir="$(at "$1")" config receive.advertisePushOptions true && { [ "$2" != private ] || touch "$(at "$1")/private"; }; }
"#;

/// A transport such as HTTPS, SSH bridges or most Git helpers: Git's own protocol goes through it.
const CONNECT: &str = r#"
# Some real helpers refuse to work outside of a repository. Git sets this only inside of one.
case "$2" in https:*) ;; *) [ -n "$GIT_DIR" ] || { echo 'Error: git should set GIT_DIR when remote helper is called' >&2; exit 1; };; esac
d=$(at "$2")
while read -r cmd rest; do case "$cmd" in
  capabilities) printf 'connect\n\n';;
  connect)
    # Without a home directory nobody has a password.
    if [ ! -d "$d" ] || { [ -e "$d/private" ] && [ "$HOME" = /dev/null/none ]; }; then
      echo "fatal: repository '$2' not found" >&2; exit 128
    fi
    # Pushes to Tangled end at the knot, which accepts only what the official program answers.
    case "$2 $rest" in https://tangled.org/*git-receive-pack|https://knot1.tangled.sh/*git-receive-pack)
      git config --get-urlmatch credential.helper https://knot1.tangled.sh | grep -q "/tangled' git credential$" || { echo 'fatal: Authentication failed' >&2; exit 128; };; esac
    echo; exec git "${rest#git-}" "$d";;
  '') exit;;
  *) echo unsupported;;
esac; done
"#;

/// A helper that sends only refs which exist under their name, as the one of Keybase does.
const BY_NAME: &str = r#"
case "$1" in -disk-cache-mode=*) shift;; esac
d=$(at "$2")
[ -d "$d" ] || { echo "fatal: repository '$2' not found" >&2; exit 128; }
while read -r cmd rest; do case "$cmd" in
  capabilities) printf 'fetch\npush\n\n';;
  list) git ls-remote "$d" | while read -r oid name; do
      case "$name" in *^{}) ;; HEAD) ;; *) echo "$oid $name";; esac; done
    head=$(git --git-dir="$d" symbolic-ref HEAD)
    git --git-dir="$d" rev-parse -q --verify "$head" >/dev/null && echo "@$head HEAD"
    echo;;
  # The real one builds a refspec with the name of the remote, which is the URL when it has none.
  fetch) case "$1" in *:*) echo 'git-remote-keybase error: (1) malformed refspec, separators are wrong' >&2; exit 1;; esac
    want=; while [ -n "$cmd" ]; do want="$want ${rest%% *}"; read -r cmd rest || break; done
    git fetch -q --no-write-fetch-head --no-tags "$d" $want >&2 || exit 1; echo;;
  push) while [ -n "$cmd" ]; do
      src=${rest%%:*}; dst=${rest#*:}
      case "${src#+}" in
        ''|refs/*) if git push -q "$d" "$rest" >&2; then echo "ok $dst"; else echo "error $dst failed"; fi;;
        *) echo "error $dst Object does not exist in repository";;
      esac
      read -r cmd rest || break; done; echo;;
  '') exit;;
  *) echo unsupported;;
esac; done
"#;

/// Like the script in the parent module, for every address that `at` knows.
const GIT_LFS: &str = r#"
[ "$1" = install ] && { git config --local filter.lfs.clean 'git-lfs clean'; git config --local filter.lfs.smudge 'cat'; exit; }
store=$(git rev-parse --path-format=absolute --git-common-dir)/lfs/objects
p() { echo "$(echo "$1" | cut -c1-2)/$(echo "$1" | cut -c3-4)/$1"; }
put() { mkdir -p "$(dirname "$2")" && cp "$1" "$2"; }
if [ "$1" = clean ]; then
  t=$(mktemp); cat > "$t"; oid=$(sha256sum "$t" | cut -d' ' -f1); put "$t" "$store/$(p "$oid")"
  printf 'version https://git-lfs.github.com/spec/v1\noid sha256:%s\nsize %s\n' "$oid" "$(stat -c %s "$t")"; rm "$t"; exit
fi
r=$(git config --get remote.lfsdefault || echo origin)
url=$(git config --get lfs.url || git config --get "remote.$r.url" || echo "$r")
case "$url" in file://*) far=${url#file://}/lfs/objects;; /*) far=$url/lfs/objects;; *) far=$(at "$url")/lfs/objects;; esac
case "$1" in
  push) while read -r oid; do put "$store/$(p "$oid")" "$far/$(p "$oid")" || exit 2; done;;
  smudge) oid=$(sed -n 's/^oid sha256://p'); f=$(p "$oid")
    [ -e "$store/$f" ] || put "$far/$f" "$store/$f" || exit 2; cat "$store/$f";;
  checkout) ;;
  *) echo "unexpected: $*" >&2; exit 9;;
esac
"#;

/// What `sf` 0.9.0 printed in the same situations. `$HOME/sf-out` ends the session and
/// `$HOME/sf-down` cuts the connection.
const SF: &str = r#"
[ "$1" = --version ] && { echo 'smolforge 0.9.0'; exit; }
echo "$*" >> "$HOME/sf.log"
fail() { printf '{"schema":"forge.cli.error.v1","code":"%s","message":"%s","retryable":false,"exitCode":%s}\n' "$1" "$3" "$2"; exit "$2"; }
case "$*" in *--base-url=https://forge.smol.ai*) ;; *) fail INVALID_ARGUMENT 64 'the address of the service is missing';; esac
if [ "$1 $2" = 'auth git-credential-helper' ]; then
  [ "$4" = get ] || exit 0
  ask=$(cat); path=$(echo "$ask" | sed -n 's/^path=//p')
  case "$path" in *.git) echo username=alice; echo "password=for-$path"; echo;; esac; exit
fi
[ -e "$HOME/sf-down" ] && fail TRANSPORT_FAILURE 13 'Forge API transport failed: fetch failed'
[ -e "$HOME/sf-out" ] && fail AUTH_REQUIRED 10 'Not authenticated. Run `sf auth login` or set SMOLFORGE_TOKEN.'
for last in "$@"; do :; done
info() { v=public; [ -e "$(at "forge.smol.ai/$1")/private" ] && v=private; [ -e "$(at "forge.smol.ai/$1")/unlisted" ] && v=unlisted
  printf '{"name":"%s","visibility":"%s","default_branch":"main","owner_id":"1","org_id":null%s}' "${1#*/}" "$v" "$2"; }
owner=',"owner_username":"alice","owner":{"username":"alice"}'
case "$1 $2" in
  'whoami '*) echo '{"schema":"forge.auth.whoami.v1","authenticated":true,"auth_type":"session","user":{"id":"1","username":"alice"}}';;
  'auth login') rm -f "$HOME/sf-out";;
  'auth logout') touch "$HOME/sf-out"; echo '{"schema":"forge.auth.logout.v1"}';;
  'repo create') r=forge.smol.ai/alice/$last; [ -d "$(at "$r")" ] && fail CONFLICT 12 '409 : Repository exists'
    kind=$(echo "$*" | sed -n 's/.*--visibility=\([a-z]*\).*/\1/p'); mk "$r" "$kind"
    [ "$kind" = unlisted ] && touch "$(at "$r")/unlisted"
    printf '{"repository":%s}\n' "$(info "alice/$last")";;
  'repo get') [ -d "$(at "forge.smol.ai/$last")" ] || fail NOT_FOUND 11 '404 : Repository not found'
    printf '{"repository":%s}\n' "$(info "$last" "$owner")";;
  'repo list') all=; for r in "$(at forge.smol.ai/alice)"/*; do [ -d "$r" ] && all="$all${all:+,}$(info "alice/$(basename "$r")")"; done
    printf '{"repositories":[%s]}\n' "$all";;
  *) fail INVALID_ARGUMENT 64 "unexpected: $*";;
esac
"#;

/// What `rad` 1.12.0 printed with two nodes on one computer. The other node keeps its copy in
/// `$HOME/bob.git`. It is there if `$HOME/bob` exists, and the user's own node runs if `$HOME/node`
/// exists. `$HOME/bob-lies` makes it report a state that it does not have.
const RAD: &str = r#"
main=$HOME/.radicle; home=${RAD_HOME:-$main}; id=z3gqcJUoA1n9HaHKufZs5FCSGazv5; bob=z6MkbobAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAbbbbbb
echo "$*" >> "$HOME/rad.log"
own=$(at "$id")
state() { git --git-dir="$1" for-each-ref --format='%(objectname) %(refname)' refs/heads refs/tags 2>/dev/null; }
take() { git init -q --bare "$HOME/bob.git"; git --git-dir="$HOME/bob.git" fetch -q --prune "$own" '+refs/heads/*:refs/heads/*' '+refs/tags/*:refs/tags/*'; }
second() { [ "$home" != "$main" ] && [ -z "$SSH_AUTH_SOCK" ] || { echo "the user's own profile was used" >&2; exit 9; }; }
case "$*" in
  path) echo "$home";;
  'self --did') echo did:key:z6Mkabc;;
  'node status') if [ -e "$HOME/node" ]; then printf '✓ Node is running with Node ID z6Mkabc.\n│ Node ID   Address   ?   ⤭   Since │\n'
      [ -e "$HOME/bob" ] && echo "│ $bob   127.0.0.1:9102   ✓   ↗   1 second(s) │"
    else printf 'Node is stopped.\nTo start it, run `rad node start`.\n'; fi; exit 0;;
  'node status --only nid') second; echo z6Mkcheck;;
  "node connect $bob@127.0.0.1:9102"*) second;;
  'auth --alias gmulti-check --stdin') second; mkdir -p "$home"; echo '{"node":{"alias":"gmulti-check"}}' > "$home/config.json";;
  "clone rad:$id --seed $bob "*) second; to=$home/storage/$id; git init -q --bare "$to"
    git --git-dir="$to" fetch -q "$HOME/bob.git" '+refs/heads/*:refs/namespaces/z6Mkabc/refs/heads/*' '+refs/tags/*:refs/namespaces/z6Mkabc/refs/tags/*';;
  "init --name NAME "*) mk "$id"; mkdir -p "$home/storage/$id"; git config remote.rad.pushurl "rad://$id/z6Mkabc";;
  "inspect rad:$id --visibility") echo public;;
  "inspect rad:$id --payload") echo '{"xyz.radicle.project":{"defaultBranch":"NAME"}}';;
  "inspect rad:$id --policy") if [ -e "$HOME/seeded" ]; then echo "Repository rad:$id is being seeded with scope \`followed\`"; else echo "Repository rad:$id is not being seeded"; fi;;
  "seed rad:$id --no-fetch") touch "$HOME/seeded";;
  "sync --announce rad:$id") [ -e "$HOME/node" ] || { echo '✗ Error: to sync a repository, your node must be running' >&2; exit 1; }
    if [ -e "$HOME/seeded" ] && [ -e "$HOME/bob" ]; then take; else echo "✗ No seeds found for rad:$id."; fi; exit 0;;
  "sync status rad:$id") [ -e "$HOME/node" ] || { echo '✗ Error: to sync a repository, your node must be running' >&2; exit 1; }
    echo '│ Node ID           Alias   ?   SigRefs   Timestamp │'; echo '│ (you)             alice   ✓   b2e9cad   now       │'
    [ -d "$HOME/bob.git" ] || exit 0
    m=✗; { [ -e "$HOME/bob-lies" ] || [ "$(state "$HOME/bob.git")" = "$(state "$own")" ]; } && m=✓
    echo "│ z6Mkbob…bbbbbb   bob     $m   b2e9cad   now       │";;
  *) echo "unexpected $*" >&2; exit 9;;
esac"#;

/// The answers that only `gm-providers` needs. Everything else goes to the script of the parent.
const RCLONE_MORE: &str = r#"
root=$HOME/rclone
case "$1" in
  config) case "$2" in
    file) printf 'Configuration file is stored at:\n%s\n' "$HOME/.config/rclone/rclone.conf";;
    dump) echo '{"enc":{"type":"crypt","remote":"plain:x","password":"never-shown"},"plain":{"type":"s3"}}';; esac; exit;;
  mkdir) mkdir -p "$root/$(echo "$2" | sed 's/:/\//')"; exit;;
  lsf) for a in "$@"; do last=$a; done; cd "$root/${last%:}" 2>/dev/null || exit 0
    find . -name "$7" | sed 's,^\./,,'; exit;;
esac
"#;

fn json_answer(v: &Value) -> super::Answer {
    (200, "", v.to_string().into_bytes())
}
fn missing() -> super::Answer {
    (404, "", b"{}".to_vec())
}

/// Creates the bare repository of an address that starts with a host name.
fn make(srv: &Path, path: &str, private: bool) {
    let dir = srv.join(path);
    let ok = Command::new("git")
        .args(["init", "-q", "--bare"])
        .arg(&dir)
        .status()
        .unwrap();
    assert!(ok.success());
    let settings = Command::new("git")
        .arg("-C")
        .arg(&dir)
        .args(["config", "receive.advertisePushOptions", "true"])
        .status();
    assert!(settings.unwrap().success());
    if private {
        std::fs::write(dir.join("private"), "").unwrap();
    }
}

/// Creates the repository and answers with `v`.
fn made(srv: &Path, path: &str, private: bool, v: Value) -> Option<Value> {
    make(srv, path, private);
    Some(v)
}

pub struct World {
    pub s: Sandbox,
    pub srv: PathBuf,
    pub mock: Option<Mock>,
}

impl World {
    /// Enables the provider. Every name of a host leads to `srv/`.
    pub fn new(id: &str) -> Self {
        let mut s = Sandbox::new();
        let srv = s.path("srv");
        std::fs::create_dir(&srv).unwrap();
        s.env.push(("FAKE_SRV".into(), srv.to_string_lossy().into_owned()));
        // Git looks here for its HTTPS client before it looks anywhere else.
        let own = s.path("exec");
        std::fs::create_dir(&own).unwrap();
        let real = Command::new("git").arg("--exec-path").output().unwrap().stdout;
        for f in std::fs::read_dir(String::from_utf8(real).unwrap().trim())
            .unwrap()
            .flatten()
        {
            if !f.file_name().to_string_lossy().starts_with("git-remote-") {
                std::os::unix::fs::symlink(f.path(), own.join(f.file_name())).unwrap();
            }
        }
        s.env.push(("GIT_EXEC_PATH".into(), own.to_string_lossy().into_owned()));
        let w = Self { s, srv, mock: None };
        w.script("git-remote-https", CONNECT);
        w.script("git-lfs", GIT_LFS);
        w.script("git", "exec /usr/bin/git \"$@\"");
        w.s.gm(&["provider", "enable", id]).ok();
        w.set("network.retries", "0");
        w.s.git(&["init", "-q"]);
        w.s.commit("a", "a\n");
        w
    }

    pub fn set(&self, key: &str, value: &str) {
        self.s.gm(&["config", "set", "--global", key, value]).ok();
    }

    /// A script that knows `at` and `mk`.
    pub fn script(&self, name: &str, body: &str) {
        self.s.tool(name, &format!("#!/bin/sh\n{MAP}\n{body}"));
    }
    pub fn helper(&self, scheme: &str) {
        self.script(&format!("git-remote-{scheme}"), CONNECT);
    }
    /// Radicle with a stopped node.
    pub fn rad(&self) {
        self.helper("rad");
        std::fs::create_dir_all(self.s.path("home/.radicle/keys")).unwrap();
        std::fs::write(self.s.path("home/.radicle/keys/radicle.pub"), "ssh-ed25519 AAAA\n").unwrap();
        self.script("rad", &RAD.replace("NAME", NAME));
        self.script(
            "radicle-node",
            "[ -f \"$RAD_HOME/config.json\" ] || exit 9\nexec sleep 60",
        );
    }
    pub fn helper_by_name(&self, scheme: &str) {
        self.script(&format!("git-remote-{scheme}"), BY_NAME);
    }

    /// An HTTP API. The answers get the line of the request, `srv/` and the address of the server.
    pub fn api(&mut self, id: &str, answers: impl Fn(&str, &Path, &str) -> Option<Value> + Send + 'static) {
        let srv = self.srv.clone();
        let me: Arc<OnceLock<String>> = Arc::default();
        let known = me.clone();
        let mock = Mock::new(
            move |line, _| match answers(line, &srv, me.get().map_or("", String::as_str)) {
                Some(v) => json_answer(&v),
                None => missing(),
            },
        );
        known.set(mock.url.clone()).unwrap();
        self.set(&format!("providers.{id}.endpoint"), &mock.url);
        self.mock = Some(mock);
    }

    /// One of the services with a token. `create` is the request that makes the repository, `read`
    /// the one that describes it and `list` the one that lists it.
    pub fn hosted(id: &str) -> (Self, String) {
        let mut w = Self::new(id);
        w.s.env
            .push((format!("GM_{}_TOKEN", id.to_uppercase()), "abcdefgh12345678".into()));
        w.set(&format!("providers.{id}.account"), "alice");
        let full = format!("alice/{NAME}");
        let e = format!("alice%2F{NAME}");
        let who = json!({ "username": "alice" });
        match id {
            "gitgud" => w.api(id, move |l, srv, _| {
                let at = format!("gitgud.io/{full}");
                let v = json!({ "path_with_namespace": full, "http_url_to_repo": format!("https://{at}.git"),
                    "visibility": "private", "default_branch": NAME, "statistics": { "repository_size": 5 } });
                match l {
                    "GET /user" => Some(who.clone()),
                    "GET /namespaces/alice" => Some(json!({ "id": 7 })),
                    "POST /projects" => made(srv, &at, true, v),
                    _ if !srv.join(&at).exists() => None,
                    "GET /projects?membership=true&order_by=id&per_page=100&page=1" => Some(json!([v])),
                    _ => (l == format!("GET /projects/{e}?statistics=true")).then_some(v),
                }
            }),
            "gitmoap" => w.api(id, move |l, srv, _| {
                let at = format!("git.gitmoap.com/{full}");
                let v = json!({ "full_path": full, "visibility": "private", "default_branch": NAME });
                match l {
                    "GET /user" => Some(who.clone()),
                    "GET /groups/by-path/alice" => Some(json!({ "group_id": "g1" })),
                    "POST /repositories" => made(srv, &at, true, v),
                    _ if !srv.join(&at).exists() => None,
                    "GET /user/repositories?limit=100" => Some(json!({ "items": [v], "next_token": null })),
                    _ => (l == format!("GET /repositories/by-path/{e}")).then_some(v),
                }
            }),
            "rebasely" => w.api(id, move |l, srv, _| {
                let at = format!("rebasely.com/{full}");
                let v = json!({ "full_name": full, "visibility": "private", "default_branch": NAME });
                match l {
                    "GET /user" => Some(who.clone()),
                    "POST /orgs/alice/repos" => made(srv, &at, true, json!({})),
                    _ => (srv.join(&at).exists() && l == format!("GET /repos/{full}")).then_some(v),
                }
            }),
            "gitly" => w.api(id, move |l, _, _| {
                let v = json!({ "name": NAME, "full_name": full, "is_public": false,
                    "http_url": format!("https://gitly.org/{full}") });
                match l {
                    "GET /me" => Some(who.clone()),
                    "GET /users/alice/repos" => Some(json!([v])),
                    _ => (l == format!("GET /repos/{full}")).then_some(v),
                }
            }),
            _ => unreachable!("{id}"),
        }
        (w, format!("alice/{NAME}"))
    }

    pub fn sf(&self) {
        self.script("sf", SF);
    }

    pub fn make(&self, path: &str, private: bool) {
        make(&self.srv, path, private);
    }

    /// Runs the common test and returns its record. No step may fail.
    #[track_caller]
    pub fn verify(&self, id: &str, args: &[&str]) -> Value {
        let mut all = vec!["provider", "verify", id];
        all.extend(args);
        let r = self.s.gm(&all);
        let v = r.json();
        let checks = v["data"]["record"]["checks"].as_array().cloned().unwrap_or_default();
        let failed: Vec<_> = checks.iter().filter(|c| c["result"] == "failed").collect();
        assert_eq!(r.code, 0, "{:#}\n{failed:#?}\n{}", v["error"], r.stderr);
        v["data"]["record"].clone()
    }

    pub fn rclone(&self) {
        let rest = FAKE_RCLONE.trim_start_matches("#!/bin/sh\n");
        self.script("rclone", &format!("{RCLONE_MORE}\n{rest}"));
    }
}
