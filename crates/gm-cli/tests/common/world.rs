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
    echo; exec git "${rest#git-}" "$d";;
  '') exit;;
  *) echo unsupported;;
esac; done
"#;

/// A helper that sends only refs which exist under their name, as those of Gitopia, GOSH,
/// Reticulum and Keybase do.
const BY_NAME: &str = r#"
d=$(at "$2")
[ -d "$d" ] || { echo "fatal: repository '$2' not found" >&2; exit 128; }
case "$2" in gitopia:*) git config lfs.url "file://$d";; esac
while read -r cmd rest; do case "$cmd" in
  capabilities) printf 'fetch\npush\n\n';;
  list) git ls-remote "$d" | while read -r oid name; do
      case "$name" in *^{}) ;; HEAD) ;; *) echo "$oid $name";; esac; done
    head=$(git --git-dir="$d" symbolic-ref HEAD)
    git --git-dir="$d" rev-parse -q --verify "$head" >/dev/null && echo "@$head HEAD"
    echo;;
  fetch) want=; while [ -n "$cmd" ]; do want="$want ${rest%% *}"; read -r cmd rest || break; done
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

/// Content addresses are checksums of the content, and an IPNS name is a file with one of them.
pub const IPFS: &str = r#"#!/bin/sh
R=$HOME/ipfs; mkdir -p "$R/cid" "$R/name" "$R/key" "$R/mfs"
sum() { (cd "$1" 2>/dev/null && find . -type f -exec sha256sum {} + -o -type d -print | LC_ALL=C sort || cat "$1") | sha256sum | cut -c1-50; }
keep() { c=bafy$(sum "$1"); [ -e "$R/cid/$c" ] || cp -r "$1" "$R/cid/$c"; echo "$c"; }
real() { case "$1" in /ipfs/*) echo "$R/cid/${1#/ipfs/}";; *) echo "$R/mfs$1";; esac; }
need() { [ -e "$1" ] || { echo 'Error: no link named "x" under y: file does not exist' >&2; exit 1; }; }
case "$1 $2" in
  'version ') echo 'ipfs version 0.43.2';;
  'key list') echo 'k51self self'; for k in "$R/key"/*; do [ -e "$k" ] && echo "$(cat "$k") $(basename "$k")"; done; exit 0;;
  'key gen') [ -e "$R/key/$3" ] && { echo "Error: key with name '$3' already exists" >&2; exit 1; }
    echo "k51$(echo "$3" | sha256sum | cut -c1-59)" | tee "$R/key/$3";;
  'key export') cp "$R/key/$5" "$4";;
  'key import') cat "$4" | tee "$R/key/$3";;
  'name publish') k=$5; echo "${6#/ipfs/}" > "$R/name/$(cat "$R/key/${k#--key=}")"; echo ok;;
  'name resolve') n=$R/name/${3#/ipns/}; [ -e "$n" ] || { echo 'Error: could not resolve name' >&2; exit 1; }; echo "/ipfs/$(cat "$n")";;
  'get -o') f=$(real "$4"); need "$f"; cp -r "$f" "$3";;
  'add '*) for a in "$@"; do last=$a; done; keep "$last";;
  'files mkdir') mkdir -p "$R/mfs$4";;
  'files cp') f=$(real "$4"); need "$f"; t=$(real "$5"); mkdir -p "$(dirname "$t")"; cp -r "$f" "$t";;
  'files stat') f=$(real "$4"); need "$f"; keep "$f";;
  'files rm') rm -r "$R/mfs$5";;
  'pin add'|'pin rm') ;;
  'swarm peers') echo 'Error: this command must be run in online mode' >&2; exit 1;;
  *) echo "unexpected: $*" >&2; exit 9;;
esac
"#;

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
        let both = |v: Value| json!({ "repositories": [v] });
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
            "smolforge" => w.api(id, move |l, srv, _| {
                let at = format!("forge.smol.ai/{full}");
                let v = json!({ "name": NAME, "visibility": "private", "owner": { "username": "alice" } });
                match l {
                    "GET /api/auth/whoami" => Some(json!({ "user": who })),
                    "POST /api/repos" => made(srv, &at, true, json!({ "repository": v })),
                    _ if !srv.join(&at).exists() => None,
                    "GET /api/repos" => Some(both(v)),
                    _ => (l == format!("GET /api/repos/{full}")).then(|| json!({ "repository": v })),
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
            "gerrithub" => w.api(id, move |l, srv, _| {
                let at = format!("review.gerrithub.io/{full}");
                let v = json!({ "id": e, "name": full });
                match l {
                    "GET /a/accounts/self" => Some(who.clone()),
                    _ if l == format!("PUT /a/projects/{e}") => made(srv, &at, false, v),
                    _ if !srv.join(&at).exists() => None,
                    _ if l == format!("GET /projects/{e}") => Some(v),
                    _ => l
                        .starts_with("GET /a/projects/?n=")
                        .then(|| json!({ full.clone(): { "id": e } })),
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
    pub fn ipfs(&self) {
        self.s.tool("ipfs", IPFS);
    }
}
