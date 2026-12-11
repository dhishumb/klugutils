#!/usr/bin/env python3
"""Sign-in cookies across restarts, kills and closed tabs, against a real engine.

    python3 -I tests/cookies.py [--bundle PATH] [CASE...]   (default: all)

Each case starts the bundle's Ermine (a debug bundle) with a scratch ERMINE_DIR under
target/, a scratch store key, Chromium's mock keychain (ERMINE_TEST_BACKGROUND=1) and no
window on screen (ERMINE_TEST_INVISIBLE=1), drives it with the bundled ermine-cli, and
fails if any process of its scratch directory is left. Its own HTTP server (on
127.0.0.1) answers for three hosts, which Chromium resolves to loopback and treats as
secure (so `Secure`, `__Secure-` and `__Host-` cookies are accepted over http):

- `mail.site.localhost`, the signed-in site (think mail.google.com): `/set` sets the shapes a
  sign-in leaves: `ph` (persistent, host-only), `pd` (persistent, `Domain=site.localhost`, as
  Google's `.google.com` ones), `s` (a session cookie, no expiry), `__Secure-p`
  (persistent, `Secure`), `__Host-h` (persistent, `__Host-` prefixed), `__Secure-s`
  (session, `Secure`);
- `drive.site.localhost`, another host of the same site (drive.google.com): gets `pd`;
- `127.0.0.1`, another site (youtube.com, accounts.google.com seen from it): `/hop`
  sets `hop` (persistent, `SameSite=None; Secure`) and `hops` (session) on a top-level
  redirect back to `mail.site.localhost`, as a sign-in hop between sites does; `/set3p` is loaded
  in a frame of a `mail.site.localhost` page and sets `x3p` (`SameSite=None; Secure`), which
  `content.cookies.accept`'s default `no-3rdparty` refuses, as Chrome does with
  third-party cookies blocked.

`/echo` answers with a title naming the cookies the browser sent: what a site sees is
the test, not what the store holds. The kill case also reads the cookie database the
killed run left (names and expiry flags only).

- `restart`: defaults; a clean `:quit` and a new start (which restores no tabs): every
  persistent cookie is sent again, the session cookies are not (Chrome without
  "Continue where you left off").
- `restore`: `auto_save.session = true`: the start restores the tabs, and the session
  cookies come back with them (Chrome with "Continue where you left off").
- `pattern`: `auth.cookies.persist_session` lists mail.site.localhost: its session cookies stay
  across a start that restores nothing; 127.0.0.1's do not.
- `upgrade`: defaults; install.sh's hot swap (`_upgrade` saved, `:quit`, a start that
  loads it): the session cookies come back with the tabs.
- `restart-cmd`: defaults; `:restart`: the same.
- `kill`: defaults; SIGKILL 8 s after the sign-in (past Ermine's cookie flush, well before
  Chromium's own 30 s commit): the persistent cookies are on disk, and the next start,
  which restores the killed run's tabs, sends the session cookies too (Chrome restores
  them after a crash).
- `retention`: defaults: a site's cookies stay after its last tab closed, past the
  retention window; `content.retention.forget_after` set (seconds here, through
  ERMINE_TEST_RETENTION_SECONDS) still forgets them.
- `kill-slow` (not in `all`): SIGKILL 40 s after the sign-in: what Chromium's own commit
  keeps without Ermine's flush.

Exit status 0 when every case passed. Output: one PASS/FAIL line per check.
"""
import argparse
import http.server
import json
import os
import secrets
import shutil
import signal
import socket
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
FAILED = []
YEAR = 365 * 86400

# What a sign-in on mail.site.localhost leaves.
PERSISTENT_A = ["__Host-h", "__Secure-p", "pd", "ph"]
SESSION_A = ["__Secure-s", "s"]


def check(ok, what, detail=""):
    print(("PASS " if ok else "FAIL ") + what + (f" ({detail})" if detail and not ok else ""))
    if not ok:
        FAILED.append(what)
    return ok


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def page(self, title, body="", cookies=(), status=200, location=None):
        data = f"<!doctype html><title>{title}</title>{body}".encode()
        self.send_response(status)
        for c in cookies:
            self.send_header("Set-Cookie", c)
        if location:
            self.send_header("Location", location)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        u = urllib.parse.urlsplit(self.path)
        q = urllib.parse.parse_qs(u.query)
        port = self.server.server_address[1]
        if u.path == "/set":
            self.page("set", cookies=[
                f"ph=1; Max-Age={YEAR}; Path=/",
                f"pd=1; Domain=site.localhost; Max-Age={YEAR}; Path=/",
                "s=1; Path=/",
                f"__Secure-p=1; Secure; Max-Age={YEAR}; Path=/",
                f"__Host-h=1; Secure; Max-Age={YEAR}; Path=/",
                "__Secure-s=1; Secure; Path=/",
            ])
        elif u.path == "/frame":
            src = f"http://127.0.0.1:{port}/set3p"
            self.page("frame", f'<iframe src="{src}" onload="document.title=\'frame loaded\'"></iframe>')
        elif u.path == "/set3p":
            self.page("set3p", cookies=[f"x3p=1; SameSite=None; Secure; Max-Age={YEAR}; Path=/"])
        elif u.path == "/hop":
            to = q.get("to", [f"http://mail.site.localhost:{port}/land"])[0]
            self.page("hop", status=302, location=to, cookies=[
                f"hop=1; SameSite=None; Secure; Max-Age={YEAR}; Path=/",
                "hops=1; Path=/",
            ])
        elif u.path == "/echo":
            names = sorted({c.split("=", 1)[0].strip()
                            for c in (self.headers.get("Cookie") or "").split(";") if "=" in c})
            self.page("echo:" + ",".join(names))
        else:
            self.page("landed " + u.path)


class Server:
    def __init__(self):
        self.httpd = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.port = self.httpd.server_address[1]
        self.thread = threading.Thread(target=self.httpd.serve_forever, daemon=True)
        self.thread.start()

    def url(self, host, path):
        return f"http://{host}:{self.port}{path}"

    def stop(self):
        self.httpd.shutdown()
        self.httpd.server_close()


def scratch_pids(d):
    out = subprocess.run(["pgrep", "-f", d], capture_output=True, text=True).stdout
    return [int(p) for p in out.split()]


def gone(d, secs=20):
    deadline = time.time() + secs
    while time.time() < deadline:
        if not scratch_pids(d):
            return True
        time.sleep(0.3)
    return False


class Ermine:
    def __init__(self, bundle, d, key, env_extra=None, args=()):
        self.dir = d
        self.exe = os.path.join(bundle, "Contents/MacOS/ermine") if bundle.endswith(".app") \
            else os.path.join(bundle, "ermine")
        self.cli = os.path.join(os.path.dirname(self.exe), "ermine-cli")
        self.env = dict(os.environ)
        for k in ("ERMINE_RPC_SOCKET", "RUST_LOG"):
            self.env.pop(k, None)
        self.env.update({
            "ERMINE_DIR": d, "ERMINE_NEW_INSTANCE": "1", "ERMINE_FOREGROUND": "1",
            "ERMINE_TEST_BACKGROUND": "1", "ERMINE_TEST_INVISIBLE": "1",
            "ERMINE_TEST_KEY": key, "RUST_LOG": "ermine=info",
        })
        self.env.update(env_extra or {})
        self.log = os.path.join(d, f"test-{int(time.time() * 1000)}.log")
        with open(self.log, "w") as f:
            self.proc = subprocess.Popen([self.exe, *args], env=self.env, stdin=subprocess.DEVNULL,
                                         stdout=f, stderr=f, start_new_session=True)

    def cli_run(self, *args, timeout=40):
        r = subprocess.run([self.cli, *args], env=self.env, capture_output=True, text=True,
                           timeout=timeout)
        return r.returncode, r.stdout.strip(), r.stderr.strip()

    def call(self, method, params=None, wait=30):
        code, out, err = self.cli_run("--timeout", str(wait), "--json", "call", method,
                                      json.dumps(params or {}), timeout=wait + 10)
        if code != 0:
            return None, err
        return json.loads(out) if out else None, None

    def wait_ready(self, secs=40):
        deadline = time.time() + secs
        while time.time() < deadline:
            tabs, _ = self.call("tab.list", wait=3)
            if tabs:
                return tabs
            if self.proc.poll() is not None:
                return None
            time.sleep(0.3)
        return None

    def tabs(self):
        tabs, _ = self.call("tab.list", wait=5)
        return tabs or []

    def wait_tab_title(self, tab_id, pred, secs=15):
        deadline = time.time() + secs
        title = None
        while time.time() < deadline:
            for t in self.tabs():
                if t.get("id") == tab_id:
                    title = t.get("title")
                    if title is not None and pred(title):
                        return title
            time.sleep(0.25)
        return title

    def open(self, url, want, secs=15):
        """Open `url` in a new tab; the tab once its title is `want` (or None)."""
        tab, err = self.call("tab.open", {"url": url})
        if not tab:
            return None
        title = self.wait_tab_title(tab["id"], lambda t: t == want, secs)
        return tab if title == want else None

    def echo(self, server, host):
        """The cookie names `host` gets sent, from a fresh tab that is closed again."""
        tab, err = self.call("tab.open", {"url": server.url(host, "/echo")})
        if not tab:
            return None
        title = self.wait_tab_title(tab["id"], lambda t: t.startswith("echo:"))
        self.call("tab.close", {"tab": tab["id"]})
        if not title or not title.startswith("echo:"):
            return None
        names = title[len("echo:"):]
        return sorted(n for n in names.split(",") if n)

    def sign_in(self, server):
        """The sign-in: the cookie shapes on mail.site.localhost, the hop, the third-party frame."""
        ok = self.open(server.url("mail.site.localhost", "/set"), "set") is not None
        hop = server.url("127.0.0.1", "/hop?to=" + urllib.parse.quote(server.url("mail.site.localhost", "/land"), safe=""))
        ok &= self.open(hop, "landed /land") is not None
        ok &= self.open(server.url("mail.site.localhost", "/frame"), "frame loaded") is not None
        return ok

    def log_text(self):
        with open(self.log, errors="replace") as f:
            return f.read()

    def quit(self, secs=40):
        self.cli_run("--timeout", "10", ":quit", timeout=20)
        try:
            self.proc.wait(secs)
            return True
        except subprocess.TimeoutExpired:
            return False

    def kill_all(self):
        for p in scratch_pids(self.dir):
            try:
                os.kill(p, signal.SIGKILL)
            except ProcessLookupError:
                pass
        try:
            self.proc.wait(5)
        except subprocess.TimeoutExpired:
            pass


def scratch(name, config=""):
    d = tempfile.mkdtemp(prefix=f"cookies-{name}-", dir=os.path.join(ROOT, "target"))
    if config:
        with open(os.path.join(d, "config.toml"), "w") as f:
            f.write(config)
    return d


def stored(d):
    """(name, persistent) of the cookies in the profile's database, read from a copy."""
    for sub in ("Default", "default"):
        path = os.path.join(d, "cache", "cef", sub, "Cookies")
        if os.path.exists(path):
            break
    else:
        return []
    copy = os.path.join(d, "cookies-copy.db")
    shutil.copyfile(path, copy)
    for ext in ("-journal", "-wal"):
        if os.path.exists(path + ext):
            shutil.copyfile(path + ext, copy + ext)
    con = sqlite3.connect(copy)
    try:
        return sorted((n, bool(p)) for n, p in con.execute("select name, has_expires from cookies"))
    finally:
        con.close()


def has_all(names, want):
    return names is not None and all(w in names for w in want)


def has_none(names, unwanted):
    return names is not None and not any(w in names for w in unwanted)


def before_restart(e, server, name):
    """The sign-in, and what the sites get before any restart."""
    check(e.sign_in(server), f"{name}: the sign-in pages load")
    a = e.echo(server, "mail.site.localhost")
    check(has_all(a, PERSISTENT_A + SESSION_A), f"{name}: mail.site.localhost gets its cookies", repr(a))
    check(has_none(a, ["x3p"]), f"{name}: no third-party cookie was set from the frame", repr(a))
    x = e.echo(server, "127.0.0.1")
    check(has_all(x, ["hop", "hops"]), f"{name}: the hop between sites set 127.0.0.1's cookies", repr(x))
    check(has_none(x, ["x3p"]), f"{name}: 127.0.0.1 has no cookie from inside the frame", repr(x))
    b = e.echo(server, "drive.site.localhost")
    check(b == ["pd"], f"{name}: drive.site.localhost gets the Domain= cookie only", repr(b))


def run_case(name, bundle, server, config, after, second_args=()):
    """Sign in on a used profile, end that run with `after(e, d)`, start again (with
    `second_args`), yield the second instance and the scratch directory."""
    d = scratch(name, config)
    key = secrets.token_hex(32)
    e = e2 = None
    try:
        # A profile that has been used before: Chromium writes the profile's Preferences
        # only some seconds into its first run, and a run killed before that leaves a
        # profile without them, on which Chromium drops the session cookies at the next
        # start (measured); a real profile always has them.
        e = Ermine(bundle, d, key)
        e.wait_ready()
        check(e.quit(), f"{name}: a first run on the profile quits")
        e = Ermine(bundle, d, key)
        if not check(e.wait_ready() is not None, f"{name}: Ermine answers RPC"):
            return
        before_restart(e, server, name)
        after(e, d)
        check(gone(d), f"{name}: the first run's processes ended")
        e2 = Ermine(bundle, d, key, args=second_args)
        if not check(e2.wait_ready() is not None, f"{name}: the second run answers RPC"):
            return
        yield e2, d
        check(e2.quit(), f"{name}: the second run quits")
    finally:
        for x in (e, e2):
            if x is not None and x.proc.poll() is None:
                x.kill_all()
        check(gone(d), f"{name}: no process of the scratch dir is left")


def clean_quit(name):
    def after(e, d):
        check(e.quit(), f"{name}: :quit ends the first run")
    return after


def case_restart(bundle, server):
    name = "restart"
    for e2, d in run_case(name, bundle, server, "", clean_quit(name)):
        urls = [t.get("url", "") for t in e2.tabs()]
        check(not any("localhost" in u for u in urls), f"{name}: the start restored no tabs", repr(urls))
        a = e2.echo(server, "mail.site.localhost")
        check(has_all(a, PERSISTENT_A), f"{name}: every persistent cookie is sent again", repr(a))
        check(has_none(a, SESSION_A), f"{name}: the session cookies are gone (no session restored)", repr(a))
        x = e2.echo(server, "127.0.0.1")
        check(has_all(x, ["hop"]) and has_none(x, ["hops"]),
              f"{name}: the hop's persistent cookie stays, its session one goes", repr(x))
        b = e2.echo(server, "drive.site.localhost")
        check(b == ["pd"], f"{name}: drive.site.localhost still gets the Domain= cookie", repr(b))


def case_restore(bundle, server):
    name = "restore"
    for e2, d in run_case(name, bundle, server, '"auto_save.session" = true\n', clean_quit(name)):
        urls = [t.get("url", "") for t in e2.tabs()]
        check(any("mail.site.localhost" in u for u in urls), f"{name}: the start restored the tabs", repr(urls))
        a = e2.echo(server, "mail.site.localhost")
        check(has_all(a, PERSISTENT_A + SESSION_A),
              f"{name}: persistent and session cookies come back with the restored tabs", repr(a))
        x = e2.echo(server, "127.0.0.1")
        check(has_all(x, ["hop", "hops"]), f"{name}: 127.0.0.1's session cookie too", repr(x))


def case_pattern(bundle, server):
    name = "pattern"
    config = '[auth.cookies]\npersist_session = ["*://mail.site.localhost/*"]\n'
    for e2, d in run_case(name, bundle, server, config, clean_quit(name)):
        a = e2.echo(server, "mail.site.localhost")
        check(has_all(a, PERSISTENT_A + SESSION_A),
              f"{name}: a listed site keeps its session cookies across a start that restores nothing",
              repr(a))
        x = e2.echo(server, "127.0.0.1")
        check(has_all(x, ["hop"]) and has_none(x, ["hops"]),
              f"{name}: an unlisted site's session cookie goes", repr(x))


def kill_after(name, wait):
    def after(e, d):
        time.sleep(wait)
        os.kill(e.proc.pid, signal.SIGKILL)
        e.proc.wait(5)
        check(gone(d, 20), f"{name}: the killed run's helpers end")
        rows = stored(d)
        names = [n for n, _ in rows]
        check(has_all(names, PERSISTENT_A + ["hop"]),
              f"{name}: the persistent cookies were on disk {wait} s after the sign-in", repr(rows))
        check(has_all(names, SESSION_A + ["hops"]),
              f"{name}: and the session cookies", repr(rows))
    return after


def case_upgrade(bundle, server):
    """What install.sh's upgrade does: `_upgrade` saved, `:quit`, the new build started
    with `:session-load --force --temp --delete _upgrade`. Defaults otherwise."""
    name = "upgrade"

    def after(e, d):
        code, _, err = e.cli_run("--timeout", "10", ":session-save --force --quiet _upgrade")
        check(code == 0, f"{name}: _upgrade saved", err)
        check(e.quit(), f"{name}: :quit ends the first run")

    load = (":session-load --force --temp --delete _upgrade",)
    for e2, d in run_case(name, bundle, server, "", after, load):
        urls = [t.get("url", "") for t in e2.tabs()]
        check(any("mail.site.localhost" in u for u in urls), f"{name}: the new build has the tabs", repr(urls))
        a = e2.echo(server, "mail.site.localhost")
        check(has_all(a, PERSISTENT_A + SESSION_A),
              f"{name}: and every cookie, session ones included", repr(a))


def case_restart_cmd(bundle, server):
    """`:restart` with defaults: the new process restores the tabs and their session
    cookies."""
    name = "restart-cmd"
    d = scratch(name)
    key = secrets.token_hex(32)
    e = None
    try:
        e = Ermine(bundle, d, key)
        e.wait_ready()
        check(e.quit(), f"{name}: a first run on the profile quits")
        e = Ermine(bundle, d, key)
        if not check(e.wait_ready() is not None, f"{name}: Ermine answers RPC"):
            return
        check(e.sign_in(server), f"{name}: the sign-in pages load")
        code, _, err = e.cli_run("--timeout", "10", ":restart", timeout=20)
        check(code == 0, f"{name}: :restart answers", err)
        try:
            e.proc.wait(40)
        except subprocess.TimeoutExpired:
            pass
        check(e.proc.poll() is not None, f"{name}: the old process ended")
        deadline = time.time() + 60
        tabs = []
        while time.time() < deadline and e.proc.poll() is not None:
            tabs, _ = e.call("tab.list", wait=3)
            if tabs:
                break
            time.sleep(0.5)
        urls = [t.get("url", "") for t in tabs or []]
        check(any("mail.site.localhost" in u for u in urls), f"{name}: the new process has the tabs", repr(urls))
        a = e.echo(server, "mail.site.localhost")
        check(has_all(a, PERSISTENT_A + SESSION_A), f"{name}: and every cookie, session ones included",
              repr(a))
        e.cli_run("--timeout", "10", ":quit", timeout=20)
    finally:
        if not gone(d, 30) and e is not None:
            e.kill_all()
        check(gone(d), f"{name}: no process of the scratch dir is left")


def case_kill(bundle, server, wait=8, name="kill"):
    for e2, d in run_case(name, bundle, server, "", kill_after(name, wait)):
        urls = [t.get("url", "") for t in e2.tabs()]
        check(any("mail.site.localhost" in u for u in urls), f"{name}: the start restored the killed run's tabs",
              repr(urls))
        a = e2.echo(server, "mail.site.localhost")
        check(has_all(a, PERSISTENT_A), f"{name}: every persistent cookie is sent again", repr(a))
        check(has_all(a, SESSION_A), f"{name}: the session cookies come back with the restored tabs",
              repr(a))
        x = e2.echo(server, "127.0.0.1")
        check(has_all(x, ["hop", "hops"]), f"{name}: 127.0.0.1's cookies too", repr(x))


def case_retention(bundle, server):
    name = "retention"
    d = scratch(name)
    e = Ermine(bundle, d, secrets.token_hex(32), {"ERMINE_TEST_RETENTION_SECONDS": "1"})
    try:
        if not check(e.wait_ready() is not None, f"{name}: Ermine answers RPC"):
            return
        tab = e.open(server.url("mail.site.localhost", "/set"), "set")
        check(tab is not None, f"{name}: the sign-in page loads")
        if tab:
            e.call("tab.close", {"tab": tab["id"]})
        # Past any window: the default forgets nothing.
        time.sleep(6)
        a = e.echo(server, "mail.site.localhost")
        check(has_all(a, PERSISTENT_A),
              f"{name}: by default a site's cookies stay after its last tab closed", repr(a))
        # Turned on (seconds here): a closed site not kept is forgotten.
        tab = e.open(server.url("mail.site.localhost", "/set"), "set")
        if tab:
            e.call("tab.close", {"tab": tab["id"]})
        e.cli_run("--timeout", "10", ":set content.retention.forget_after 2")
        deadline = time.time() + 20
        while time.time() < deadline and "retention: forgot" not in e.log_text():
            time.sleep(0.5)
        time.sleep(1)
        a = e.echo(server, "mail.site.localhost")
        check(has_none(a, PERSISTENT_A + SESSION_A),
              f"{name}: content.retention.forget_after set still forgets them", repr(a))
        check(e.quit(), f"{name}: quits")
    finally:
        if e.proc.poll() is None:
            e.kill_all()
        check(gone(d), f"{name}: no process of the scratch dir is left")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--bundle", default=os.path.join(ROOT, "bundle/Ermine.app"))
    ap.add_argument("cases", nargs="*", default=["all"])
    a = ap.parse_args()
    cases = ["restart", "restore", "pattern", "upgrade", "restart-cmd", "kill", "retention"] \
        if "all" in a.cases else a.cases
    os.makedirs(os.path.join(ROOT, "target"), exist_ok=True)
    server = Server()
    try:
        for c in cases:
            print(f"== {c}")
            if c == "restart":
                case_restart(a.bundle, server)
            elif c == "restore":
                case_restore(a.bundle, server)
            elif c == "pattern":
                case_pattern(a.bundle, server)
            elif c == "upgrade":
                case_upgrade(a.bundle, server)
            elif c == "restart-cmd":
                case_restart_cmd(a.bundle, server)
            elif c == "kill":
                case_kill(a.bundle, server)
            elif c == "kill-slow":
                case_kill(a.bundle, server, wait=40, name="kill-slow")
            elif c == "retention":
                case_retention(a.bundle, server)
            else:
                raise SystemExit(f"unknown case {c}")
    finally:
        server.stop()
    print(f"{'FAILED: ' + ', '.join(FAILED) if FAILED else 'all passed'}")
    sys.exit(1 if FAILED else 0)


if __name__ == "__main__":
    main()
