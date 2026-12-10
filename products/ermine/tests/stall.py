#!/usr/bin/env python3
"""The pump watch and the crash-recovery session, against a real engine (3.13.0).

    python3 -I tests/stall.py [--bundle PATH] [inject|control|crash|restart|misc|all]...

Each case starts the bundle's Ermine (a debug bundle: the knobs below are debug-only)
with a scratch ERMINE_DIR under target/, a scratch store key (ERMINE_TEST_KEY), Chromium's
mock keychain (ERMINE_TEST_BACKGROUND=1) and no window on screen (ERMINE_TEST_INVISIBLE=1),
against tools/testpages/serve.py on 127.0.0.1, drives it with the bundled ermine-cli, and
ends it with `:quit` (or, in `crash`, SIGKILL on purpose); it fails if any process of its
scratch directory is left.

- `inject`: ERMINE_TEST_DROP_CEF_WORK=2000 drops every pump request CEF makes from 2 s
  after Chromium is ready, as a lost request would. A page opened then must still load
  within 10 s, `eval` must answer, and the log must hold the watch's kept (ERROR) line
  "Chromium had work waiting ... and asked for no pump".
- `control`: the same, with ERMINE_TEST_NO_RESCUE=1 (the watch only looks and tells): the
  page must not load, `eval` must fail with the clear timeout error (not hang), and the
  log must say the engine is not answering. This shows the fault is real and that
  `inject` passes because of the watch. `:quit` must still end the process (bounded).
- `crash`: two named tabs, SIGKILL after the crash-recovery session was written, a new
  start on the same directory restores both tabs and their names; after a clean `:quit`
  the next start opens the start page only. Also the tab-name lookups (`tab.focus`
  `name`, `:tab-select name:`, `ermine-cli focus name:`).
- `misc`: `window-top-toggle` hides and restores `tabs.show` (a `:set -t` value too),
  `window.hide_decoration` sets at runtime, and a refused connection is one kept `ERROR`
  line without the address's query.
- `restart`: the control's fault, then `:restart`: the stalled process must end in
  bounded time and a new one come up on the same directory with the tabs.

Exit status 0 when every case passed. Output: one PASS/FAIL line per check.
"""
import argparse
import os
import secrets
import signal
import socket
import subprocess
import sys
import tempfile
import time
import json

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
FAILED = []


def check(ok, what, detail=""):
    print(("PASS " if ok else "FAIL ") + what + (f" ({detail})" if detail and not ok else ""))
    if not ok:
        FAILED.append(what)
    return ok


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Server:
    def __init__(self):
        self.port = free_port()
        self.proc = subprocess.Popen(
            [sys.executable, "-I", os.path.join(ROOT, "tools/testpages/serve.py"), str(self.port)],
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        deadline = time.time() + 5
        while time.time() < deadline:
            try:
                socket.create_connection(("127.0.0.1", self.port), 0.2).close()
                return
            except OSError:
                time.sleep(0.1)
        raise SystemExit("serve.py did not start")

    def url(self, path):
        return f"http://127.0.0.1:{self.port}{path}"

    def stop(self):
        self.proc.terminate()
        self.proc.wait(5)


def scratch_pids(d):
    out = subprocess.run(["pgrep", "-f", d], capture_output=True, text=True).stdout
    return [int(p) for p in out.split()]


class Ermine:
    def __init__(self, bundle, d, key, env_extra=None, args=()):
        self.bundle, self.dir, self.key = bundle, d, key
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
        env = {k: v for k, v in self.env.items()}
        r = subprocess.run([self.cli, *args], env=env, capture_output=True, text=True,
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

    def wait_title(self, title, secs):
        deadline = time.time() + secs
        while time.time() < deadline:
            if any(t.get("title") == title for t in self.tabs()):
                return True
            time.sleep(0.25)
        return False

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
        """Last resort: everything of this scratch directory."""
        for p in scratch_pids(self.dir):
            try:
                os.kill(p, signal.SIGKILL)
            except ProcessLookupError:
                pass
        try:
            self.proc.wait(5)
        except subprocess.TimeoutExpired:
            pass


def gone(d, secs=15):
    deadline = time.time() + secs
    while time.time() < deadline:
        if not scratch_pids(d):
            return True
        time.sleep(0.3)
    return False


def case_inject(bundle, server, control):
    name = "control" if control else "inject"
    d = tempfile.mkdtemp(prefix=f"stall-{name}-", dir=os.path.join(ROOT, "target"))
    env = {"ERMINE_TEST_DROP_CEF_WORK": "2000"}
    if control:
        env["ERMINE_TEST_NO_RESCUE"] = "1"
    e = Ermine(bundle, d, secrets.token_hex(32), env, [server.url("/land/start")])
    try:
        if not check(e.wait_ready() is not None, f"{name}: Ermine answers RPC"):
            return
        # Let the drop begin (2 s after Chromium is ready) and the heartbeat end.
        time.sleep(4)
        code, out, err = e.cli_run("--timeout", "10", "--json", "call", "tab.open",
                                   json.dumps({"url": server.url("/land/after-drop")}))
        check(code == 0, f"{name}: tab.open answers", err)
        loaded = e.wait_title("landed /land/after-drop", 10)
        t0 = time.time()
        code, out, err = e.cli_run("--timeout", "20", "eval", "6*7", timeout=40)
        took = time.time() - t0
        log = e.log_text()
        if control:
            check(not loaded, "control: without the watch's pumps the page does not load")
            check(code != 0 and "no answer from the page" in err,
                  "control: eval fails with a clear timeout error", f"code {code}, {err!r}")
            check(took < 25, f"control: eval ends in bounded time ({took:.1f} s)")
            check("pump watch: the page engine has not answered" in log,
                  "control: the log says the engine is not answering")
        else:
            check(loaded, "inject: the page loads with CEF's requests dropped")
            check(code == 0 and out == "42", "inject: eval answers", f"code {code}, {out!r} {err!r}")
            check("Chromium had work waiting" in log and "ERROR" in log,
                  "inject: the kept stranded-pump line is in the log")
            dropped = [l for l in log.splitlines() if "requests dropped" in l]
            check(bool(dropped), "inject: the line counts the dropped requests")
        lines = [l for l in log.splitlines() if "pump watch:" in l]
        for l in lines[:4]:
            print("  log:", l[:300])
        t0 = time.time()
        check(e.quit(), f"{name}: :quit ends the process")
        print(f"  quit took {time.time() - t0:.1f} s, exit {e.proc.returncode}")
    finally:
        if e.proc.poll() is None:
            e.kill_all()
        check(gone(d), f"{name}: no process of the scratch dir is left")


def case_crash(bundle, server):
    d = tempfile.mkdtemp(prefix="stall-crash-", dir=os.path.join(ROOT, "target"))
    key = secrets.token_hex(32)
    e = Ermine(bundle, d, key, args=[server.url("/land/one")])
    try:
        if not check(e.wait_ready() is not None, "crash: first run answers RPC"):
            return
        e.call("tab.open", {"url": server.url("/land/two")})
        check(e.wait_title("landed /land/two", 15), "crash: second tab loads")
        e.cli_run("--timeout", "10", ":tab-rename work")
        e.cli_run("--timeout", "10", ":tab-focus 1")
        e.cli_run("--timeout", "10", ":tab-rename mail")
        time.sleep(7)  # the crash session is compared every 5 s
        os.kill(e.proc.pid, signal.SIGKILL)
        e.proc.wait(5)
        check(gone(d, 20), "crash: the killed run's helpers end")
        e2 = Ermine(bundle, d, key)
        tabs = e2.wait_ready() or []
        time.sleep(2)
        tabs = e2.tabs()
        urls = [t.get("url", "") for t in tabs]
        names = sorted(t.get("name") or "" for t in tabs)
        check(any(u.endswith("/land/one") for u in urls) and any(u.endswith("/land/two") for u in urls),
              "crash: the next start restores both tabs", repr(urls))
        check(names == ["mail", "work"], "crash: and their names", repr(names))
        check("did not quit cleanly" in e2.log_text(), "crash: the log says the last run did not quit cleanly")
        # Pick by name (part 2 of 3.13.0): tab.focus name, :tab-select name:.
        r, err = e2.call("tab.focus", {"name": "wor"})
        check(r is not None and r.get("name") == "work", "names: tab.focus {name: wor} picks work", err)
        e2.cli_run("--timeout", "10", ":tab-select name:MAIL")
        cur, _ = e2.call("tab.current")
        check(cur is not None and cur.get("name") == "mail", "names: :tab-select name:MAIL picks mail")
        code, _, err = e2.cli_run("--timeout", "10", "focus", "name:work")
        cur, _ = e2.call("tab.current")
        check(code == 0 and cur.get("name") == "work", "names: ermine-cli focus name:work", err)
        code, _, err = e2.cli_run("--timeout", "10", "focus", "name:nothing")
        check(code == 1 and "no tab named" in err, "names: an unknown name is an error", err)
        check(e2.quit(), "crash: the second run quits cleanly")
        check(gone(d), "crash: no process left after the clean quit")
        e3 = Ermine(bundle, d, key)
        e3.wait_ready()
        time.sleep(2)
        tabs = e3.tabs()
        urls = [t.get("url", "") for t in tabs]
        check(len(tabs) == 1 and not any("/land/" in u for u in urls),
              "crash: after a clean quit the next start restores nothing", repr(urls))
        check(e3.quit(), "crash: the third run quits")
    finally:
        for x in ("e", "e2", "e3"):
            obj = locals().get(x)
            if obj is not None and obj.proc.poll() is None:
                obj.kill_all()
        check(gone(d), "crash: no process of the scratch dir is left")


def case_restart(bundle, server):
    """`:restart` while the engine stands still (the control's fault): the old process
    ends in bounded time and a new one comes up with the tabs."""
    d = tempfile.mkdtemp(prefix="stall-restart-", dir=os.path.join(ROOT, "target"))
    env = {"ERMINE_TEST_DROP_CEF_WORK": "2000", "ERMINE_TEST_NO_RESCUE": "1"}
    e = Ermine(bundle, d, secrets.token_hex(32), env, [server.url("/land/start")])
    try:
        if not check(e.wait_ready() is not None, "restart: Ermine answers RPC"):
            return
        time.sleep(4)
        e.call("tab.open", {"url": server.url("/land/stuck")}, wait=10)
        deadline = time.time() + 15
        while time.time() < deadline and "has not answered" not in e.log_text():
            time.sleep(0.5)
        check("has not answered" in e.log_text(), "restart: the stall is noticed")
        t0 = time.time()
        code, out, err = e.cli_run("--timeout", "10", ":restart", timeout=20)
        check(code == 0, "restart: :restart answers", err)
        try:
            e.proc.wait(40)
            ended = True
        except subprocess.TimeoutExpired:
            ended = False
        check(ended, f"restart: the stalled process ends ({time.time() - t0:.1f} s, exit {e.proc.returncode})")
        # The new process: same directory, RPC up, the tabs back.
        deadline = time.time() + 60
        tabs = []
        while time.time() < deadline:
            tabs, _ = e.call("tab.list", wait=3)
            if tabs:
                break
            time.sleep(0.5)
        tabs = tabs or []
        urls = [t.get("url", "") for t in tabs]
        check(any(u.endswith("/land/start") for u in urls),
              f"restart: a new process came up with the tabs ({time.time() - t0:.1f} s)", repr(urls))
        new = [p for p in scratch_pids(d) if p != e.proc.pid]
        check(bool(new), "restart: the new process runs")
        e.cli_run("--timeout", "10", ":quit", timeout=20)
    finally:
        if not gone(d, 45):
            e.kill_all()
        check(gone(d), "restart: no process of the scratch dir is left")


def case_misc(bundle, server):
    """`window-top-toggle` puts `tabs.show` back as it was; a failed load is logged."""
    d = tempfile.mkdtemp(prefix="stall-misc-", dir=os.path.join(ROOT, "target"))
    e = Ermine(bundle, d, secrets.token_hex(32), args=[server.url("/land/misc")])

    def tabs_show():
        r, _ = e.call("config.get", {"name": "tabs.show"})
        return r and r.get("value")

    try:
        if not check(e.wait_ready() is not None, "misc: Ermine answers RPC"):
            return
        before = tabs_show()
        e.cli_run("--timeout", "10", ":window-top-toggle")
        check(tabs_show() == "never", "top: hidden, tabs.show is never", repr(tabs_show()))
        e.cli_run("--timeout", "10", ":window-top-toggle")
        check(tabs_show() == before, f"top: shown again, tabs.show is {before!r}", repr(tabs_show()))
        e.cli_run("--timeout", "10", ":set -t tabs.show switching")
        e.cli_run("--timeout", "10", ":window-top-toggle")
        e.cli_run("--timeout", "10", ":window-top-toggle")
        check(tabs_show() == "switching", "top: a :set -t value comes back", repr(tabs_show()))
        code, out, err = e.cli_run("--timeout", "10", ":set window.hide_decoration true")
        check(code == 0, "top: window.hide_decoration set at runtime", err)
        code, out, err = e.cli_run("--timeout", "10", ":set window.hide_decoration false")
        check(code == 0 and "opened from now on" not in (out + err),
              "top: and no 'new windows only' warning", out + err)
        # A refused connection: a main-frame load error, logged at a kept level.
        e.call("tab.open", {"url": "http://127.0.0.1:9/nothing?secret=1"})
        deadline = time.time() + 10
        while time.time() < deadline and "load failed in" not in e.log_text():
            time.sleep(0.3)
        line = next((l for l in e.log_text().splitlines() if "load failed in" in l), "")
        check("ERROR" in line and "secret" not in line, "load error: one ERROR line, no query", line)
        print("  log:", line[:200])
        check(e.quit(), "misc: quits")
    finally:
        if e.proc.poll() is None:
            e.kill_all()
        check(gone(d), "misc: no process of the scratch dir is left")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--bundle", default=os.path.join(ROOT, "bundle/Ermine.app"))
    ap.add_argument("cases", nargs="*", default=["all"])
    a = ap.parse_args()
    cases = ["inject", "control", "crash", "restart", "misc"] if "all" in a.cases else a.cases
    server = Server()
    try:
        for c in cases:
            print(f"== {c}")
            if c == "inject":
                case_inject(a.bundle, server, False)
            elif c == "control":
                case_inject(a.bundle, server, True)
            elif c == "crash":
                case_crash(a.bundle, server)
            elif c == "restart":
                case_restart(a.bundle, server)
            elif c == "misc":
                case_misc(a.bundle, server)
            else:
                raise SystemExit(f"unknown case {c}")
    finally:
        server.stop()
    print(f"{'FAILED: ' + ', '.join(FAILED) if FAILED else 'all passed'}")
    sys.exit(1 if FAILED else 0)


if __name__ == "__main__":
    main()
