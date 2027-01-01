#!/usr/bin/env python3
"""Imitates the parts of rclone 1.76.1 that gm uses to set up storage.

The settings are JSON in $HOME/.config/rclone/rclone.conf. The questions and the messages are those
that the real program printed in an isolated home. Nothing here uses the network: the "login"
ends when the file $HOME/logged-in exists.
"""
import http.server, json, os, pathlib, socketserver, sys, threading, time

home = pathlib.Path(os.environ["HOME"])
args = sys.argv[1:]
conf = home / ".config/rclone/rclone.conf"
if "--config" in args:
    conf = pathlib.Path(args[args.index("--config") + 1])
with open(home / "rclone.log", "a") as log:
    log.write(" ".join(args) + "\n")


def load():
    return json.loads(conf.read_text()) if conf.exists() else {}


def save(all):
    conf.parent.mkdir(parents=True, exist_ok=True)
    conf.write_text(json.dumps(all))


def option(name, **more):
    return {"Name": name, "Help": "About " + name, "Hide": 0, "Required": False, "IsPassword": False,
            "Sensitive": False, "Advanced": False, "DefaultStr": "", "Examples": None, "Type": "string", **more}


def kind(name, about, tier, options, virtual=False):
    return {"Name": name, "Description": about, "Hide": False, "Options": options,
            "Overview": {"Tier": f"Tier {tier}", "Virtual": virtual}}


LOGIN = [option("client_id", Sensitive=True), option("client_secret", Sensitive=True),
         option("token", Advanced=True, Sensitive=True), option("auth_url", Advanced=True)]
KINDS = [
    kind("local", "Local Disk", 1, []),
    kind("crypt", "Encrypt/Decrypt a remote", 1, [option("remote", Required=True),
         option("password", Required=True, IsPassword=True), option("password2", IsPassword=True)], True),
    kind("drive", "Google Drive", 1, LOGIN + [option("scope")]),
    kind("onedrive", "Microsoft OneDrive", 1, LOGIN),
    kind("sftp", "SSH/SFTP", 1, [option("host", Required=True, Sensitive=True), option("user", Sensitive=True),
         option("pass", IsPassword=True)]),
    kind("cache", "Cache a remote", 5, [option("remote", Required=True)], True),
]


def ask(state, name, kind="string", default="", examples=None, error=""):
    return {"State": state, "Result": "", "Error": error,
            "Option": option(name, Type=kind, DefaultStr=default, Examples=examples)}


DONE = {"State": "", "Option": None, "Error": "", "Result": ""}
waiting = threading.Event()


def after(all, name, state, result):
    """The questions of a storage with a browser login."""
    v = all[name]
    if v["type"] not in ("drive", "onedrive"):
        return DONE
    if state == "":
        if v["type"] == "drive" and not v.get("client_id"):
            return ask("client_id_warning", "config_shared_client_id", "bool", "false")
        return ask("*oauth-islocal", "config_is_local", "bool", "true")
    if state == "client_id_warning":
        return ask("*oauth-islocal", "config_is_local", "bool", "true") if result == "true" else DONE
    if state == "*oauth-islocal":
        waiting.set()
        while not (home / "logged-in").exists():
            time.sleep(0.02)
        waiting.clear()
        v["token"] = '{"access_token":"token-of-the-test"}'
        save(all)
        if v["type"] == "drive":
            return ask("teamdrive_ok", "config_change_team_drive", "bool", "false")
        kinds = [{"Value": "onedrive", "Help": "OneDrive Personal"}, {"Value": "sharepoint", "Help": "A site"}]
        return ask("choose", "config_type", default="onedrive", examples=kinds)
    if state == "choose":
        v["drive_type"] = result
        save(all)
    return DONE


def answer(path, q):
    all = load()
    if path == "rc/noop":
        return {}
    if path == "config/oauthstatus":
        return {"status": "running", "authUrl": "http://127.0.0.1:53682/auth?state=x"} if waiting.is_set() else {"status": "stopped"}
    name, opt = q["name"], q.get("opt", {})
    if path == "config/get":
        return all[name]
    if path == "config/delete":
        all.pop(name, None)
        save(all)
        return {}
    if path == "config/create":
        new = {k: "obscured-" + v if opt.get("obscure") and k.startswith("pass") else v for k, v in q["parameters"].items()}
        # Like the real one, this replaces a remote that exists.
        all[name] = {"type": q["type"], **new}
        save(all)
        return after(all, name, "", "")
    if path == "config/update":
        return after(all, name, opt.get("state", ""), opt.get("result", ""))
    raise KeyError(path)


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def address_string(self):
        return "local"

    def do_POST(self):
        q = json.loads(self.rfile.read(int(self.headers.get("Content-Length", 0))) or b"{}")
        try:
            status, body = 200, answer(self.path.strip("/"), q)
        except Exception as e:
            # The real one repeats the request, with everything in it.
            status, body = 500, {"error": repr(e), "input": q, "status": 500}
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


class Server(socketserver.ThreadingMixIn, socketserver.UnixStreamServer):
    daemon_threads = True


if args[0] == "version":
    print("rclone v1.76.1")
elif args[0] == "rcd":
    Server(args[args.index("--rc-addr") + 1].removeprefix("unix://"), Handler).serve_forever()
elif args[:2] == ["config", "providers"]:
    print(json.dumps(KINDS))
elif args[:2] == ["config", "dump"]:
    print(json.dumps(load()))
elif args[:2] == ["config", "file"]:
    print("Configuration file is stored at:\n" + str(conf))
elif args[0] == "lsf":
    if (home / "rclone-offline").exists():
        sys.exit("Failed to lsf: dial tcp: lookup storage.invalid: no such host")
elif args[0] == "listremotes":
    print(json.dumps([{"name": n, "type": v["type"]} for n, v in load().items()]))
else:
    print("unexpected: " + " ".join(args), file=sys.stderr)
    sys.exit(9)
