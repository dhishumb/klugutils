#!/usr/bin/env python3
"""The title bar goes and comes back: `window-top-toggle` (`xx`) and `window.hide_decoration`.

    python3 -I tests/window_top.py [--bundle PATH] [--visible] [CASE...]   (default: all)

macOS only. Each case starts the bundle's Ermine (a debug bundle) with a scratch
ERMINE_DIR under target/, a scratch store key and Chromium's mock keychain
(ERMINE_TEST_BACKGROUND=1, never the active app), no window on screen unless
`--visible` (ERMINE_TEST_INVISIBLE=1; AppKit keeps a window's style and frames all the
same), drives it with the bundled ermine-cli, and fails if any process of its scratch
directory is left. What it reads:

- the window's own state, read back by Ermine after each change, from its log
  (`window: title bar hidden: style mask 0x800f, frame WxH, content view WxH, ...`): the
  content view covers the whole frame when the bar is hidden and stops below it when
  shown, and the frame never changes (AppKit kept the content rect when winit made the
  window borderless, so the window lost the bar's height at the top);
- the page's `innerHeight`: it grows by the bar and the tab bar after `xx`, by the bar
  alone after `window.hide_decoration`, and is back where it was after the second `xx`.

Cases:

- `toggle`: `xx`, `xx`, `xx` again.
- `fullscreen`: `:fullscreen` first, then `xx`. Before 3.14.1 winit put the change off
  while it took the window for fullscreen, which it still did when the window never got
  there (a test instance, which is never active, does not), so `xx` hid only the tab bar:
  the bug as reported. Skipped when the window really went fullscreen.
- `setting`: `window.hide_decoration` set and unset on the open window.
- `start`: `window.hide_decoration = true` in config.toml: the first window starts
  without its bar.

Exit status 0 when every case passed. Output: one PASS/FAIL line per check.
"""
import argparse
import json
import os
import re
import secrets
import shutil
import signal
import subprocess
import sys
import tempfile
import time

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
FAILED = []
# `TABBAR_H` in shell.rs; a macOS title bar is 28 pt (32 since macOS 26), never under 22.
TABBAR = 26
BAR_MIN = 22
LINE =re.compile(r"window: title bar (shown|hidden): style mask (0x[0-9a-f]+), frame (\d+)x(\d+), "
                  r"content view (\d+)x(\d+)")


def check(ok, what, detail=""):
    print(("PASS " if ok else "FAIL ") + what + (f" ({detail})" if detail and not ok else ""))
    if not ok:
        FAILED.append(what)
    return ok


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
    def __init__(self, bundle, d, visible):
        self.dir = d
        self.exe = os.path.join(bundle, "Contents/MacOS/ermine")
        self.cli = os.path.join(bundle, "Contents/MacOS/ermine-cli")
        self.env = dict(os.environ)
        for k in ("ERMINE_RPC_SOCKET", "RUST_LOG"):
            self.env.pop(k, None)
        self.env.update({
            "ERMINE_DIR": d, "ERMINE_NEW_INSTANCE": "1", "ERMINE_FOREGROUND": "1",
            "ERMINE_TEST_BACKGROUND": "1", "ERMINE_TEST_KEY": secrets.token_hex(32),
            "RUST_LOG": "ermine=info",
        })
        if not visible:
            self.env["ERMINE_TEST_INVISIBLE"] = "1"
        self.log = os.path.join(d, "test.log")
        with open(self.log, "w") as f:
            self.proc = subprocess.Popen([self.exe], env=self.env, stdin=subprocess.DEVNULL,
                                         stdout=f, stderr=f, start_new_session=True)

    def call(self, method, params=None, wait=20):
        r = subprocess.run([self.cli, "--timeout", str(wait), "--json", "call", method,
                            json.dumps(params or {})], env=self.env, capture_output=True,
                           text=True, timeout=wait + 10)
        if r.returncode != 0:
            return None, r.stderr.strip()
        return (json.loads(r.stdout) if r.stdout.strip() else None), None

    def wait_ready(self, secs=40):
        deadline = time.time() + secs
        while time.time() < deadline:
            tabs, _ = self.call("tab.list", wait=3)
            if tabs and not tabs[0].get("loading"):
                return tabs
            if self.proc.poll() is not None:
                return None
            time.sleep(0.3)
        return None

    def run(self, command):
        return self.call("command.run", {"command": command})

    def states(self):
        """Every title bar change the log has: (shown, mask, frame (w, h), content (w, h))."""
        with open(self.log, errors="replace") as f:
            return [(m[1] == "shown", int(m[2], 16), (int(m[3]), int(m[4])), (int(m[5]), int(m[6])))
                    for m in LINE.finditer(f.read())]

    def settle(self, before):
        """The page's height once the layout settled after a change (and the new log lines)."""
        last = None
        for _ in range(40):
            time.sleep(0.15)
            h, _ = self.call("js.eval", {"code": "innerHeight"}, wait=5)
            if h is not None and h == last:
                break
            last = h
        return last, self.states()[before:]

    def quit(self, secs=40):
        subprocess.run([self.cli, "--timeout", "10", ":quit"], env=self.env, capture_output=True,
                       timeout=20)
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


def change(e, name, action, shown):
    """Run `action`; the new page height and the last state it logged, checked against `shown`."""
    before = len(e.states())
    action()
    h, new = e.settle(before)
    if not check(bool(new), f"{name}: the title bar changed", "no 'window: title bar' line"):
        return h, None
    s = new[-1]
    ok = s[0] == shown
    if shown:
        ok &= s[3][1] < s[2][1]
    else:
        ok &= s[3] == s[2] and bool(s[1] & (1 << 15))
    check(ok, f"{name}: the title bar is {'shown' if shown else 'hidden'}, the content view "
          f"{'below it' if shown else 'the whole frame'}", repr(s))
    return h, s


def case_toggle(e):
    h0, _ = e.settle(0)
    frame0 = e.states()[-1][2] if e.states() else None
    h1, s1 = change(e, "toggle: xx", lambda: e.run("window-top-toggle"), shown=False)
    check(h0 is not None and h1 is not None and h1 >= h0 + TABBAR + BAR_MIN,
          "toggle: xx gives the page the bar's and the tab bar's room", f"{h0} -> {h1}")
    h2, s2 = change(e, "toggle: xx again", lambda: e.run("window-top-toggle"), shown=True)
    check(h2 == h0, "toggle: the second xx puts the page back as it was", f"{h0} -> {h1} -> {h2}")
    if s1 and s2:
        check(s1[2] == s2[2] and (frame0 is None or frame0 == s1[2]),
              "toggle: the window's frame never moved", f"{frame0} {s1[2]} {s2[2]}")
    h3, _ = change(e, "toggle: xx a third time", lambda: e.run("window-top-toggle"), shown=False)
    check(h3 == h1, "toggle: the third xx hides both again", f"{h1} -> {h3}")


def case_fullscreen(e):
    h0, _ = e.settle(0)
    e.run("fullscreen")
    time.sleep(2.5)
    # Fullscreen leaves the page all of the screen but the tab bar and the statusbar.
    tall, _ = e.call("js.eval", {"code": "screen.height - innerHeight < 60"})
    if tall:
        print("SKIP fullscreen: the window really went fullscreen")
        e.run("fullscreen")
        return
    h1, _ = change(e, "fullscreen: xx after :fullscreen", lambda: e.run("window-top-toggle"),
                   shown=False)
    check(h0 is not None and h1 is not None and h1 >= h0 + TABBAR + BAR_MIN,
          "fullscreen: xx hides the title bar too, not only the tab bar", f"{h0} -> {h1}")
    e.run("fullscreen")
    time.sleep(1)
    change(e, "fullscreen: xx again", lambda: e.run("window-top-toggle"), shown=True)


def case_setting(e):
    h0, _ = e.settle(0)
    h1, _ = change(e, "setting: window.hide_decoration = true",
                   lambda: e.call("config.set", {"name": "window.hide_decoration", "value": True,
                                                 "temp": True}), shown=False)
    check(h0 is not None and h1 is not None and h1 >= h0 + BAR_MIN,
          "setting: the page takes the bar's room", f"{h0} -> {h1}")
    h2, _ = change(e, "setting: window.hide_decoration unset",
                   lambda: e.call("config.unset", {"name": "window.hide_decoration",
                                                   "temp": True}), shown=True)
    check(h2 == h0, "setting: the page is back as it was", f"{h0} -> {h2}")


def case_start(e):
    s = e.states()
    check(bool(s) and not s[0][0] and s[0][2] == s[0][3],
          "start: the first window starts without its title bar", repr(s[:1]))
    h0, _ = e.settle(0)
    h1, _ = change(e, "start: window.hide_decoration = false",
                   lambda: e.call("config.set", {"name": "window.hide_decoration", "value": False,
                                                 "temp": True}), shown=True)
    check(h0 is not None and h1 is not None and h1 < h0, "start: the bar comes back above the page",
          f"{h0} -> {h1}")


CASES = {
    "toggle": (case_toggle, ""),
    "fullscreen": (case_fullscreen, ""),
    "setting": (case_setting, ""),
    "start": (case_start, '"window.hide_decoration" = true\n'),
}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--bundle", default=os.path.join(ROOT, "bundle", "Ermine.app"))
    ap.add_argument("--visible", action="store_true", help="show the windows")
    ap.add_argument("cases", nargs="*")
    a = ap.parse_args()
    if sys.platform != "darwin":
        print("SKIP window_top: macOS only (X11 takes winit's decorations)")
        return 0
    os.makedirs(os.path.join(ROOT, "target"), exist_ok=True)
    for name in a.cases or list(CASES):
        fn, config = CASES[name]
        d = tempfile.mkdtemp(prefix=f"window-top-{name}-", dir=os.path.join(ROOT, "target"))
        with open(os.path.join(d, "config.toml"), "w") as f:
            f.write('"url.start_pages" = ["data:text/html,<title>top</title><body style=margin:0>"]\n')
            f.write(config)
        e = Ermine(a.bundle, d, a.visible)
        try:
            if check(e.wait_ready() is not None, f"{name}: Ermine starts"):
                fn(e)
        finally:
            check(e.quit(), f"{name}: Ermine quits")
            if not gone(d):
                e.kill_all()
                check(False, f"{name}: no process of the scratch directory is left")
            else:
                shutil.rmtree(d, ignore_errors=True)
    print("FAILED: " + ", ".join(FAILED) if FAILED else "all passed")
    return 1 if FAILED else 0


if __name__ == "__main__":
    sys.exit(main())
