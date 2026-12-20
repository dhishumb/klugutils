#!/usr/bin/env python3
"""The downloads bar gets out of the way (3.17): rows leave by themselves, the bar can be
dismissed, a hidden download stays visible in the statusbar.

    python3 -I tests/downloads_bar.py [--bundle PATH] [--probe] [CASE...]   (default: all)

macOS (the debug bundle; on Linux pass `--bundle bundle` under Xvfb). Starts the bundle's
Ermine with a scratch ERMINE_DIR under target/, a scratch store key, Chromium's mock
keychain (ERMINE_TEST_BACKGROUND=1: never the active app, so every case runs unfocused)
and no window on screen (ERMINE_TEST_INVISIBLE=1), against a threaded HTTP server of its
own on 127.0.0.1 (a port per run) that serves files to download, fast, slowly, or cut off
part way. It drives Ermine with the bundled ermine-cli and fails if any process of its
scratch directory is left. Downloads go to a scratch directory (no prompt) unless a case
asks for the prompt.

What it reads:

- the page's `innerHeight`, which is the window's height less the chrome: the bar's rows
  (18 px each plus 4) come off it, and it is back where it was when the bar has gone;
- the log's `downloads bar:` lines, which Ermine writes when the bar's height or the
  statusbar's download indicator changes, with their timestamps, so a case can tell when
  the bar went without asking Ermine anything meanwhile (an RPC request wakes the event
  loop, which would hide a timer that never fires by itself).

Cases (in order):

- `one`: one fast download; its row is in the bar, then the bar is gone about
  `downloads.bar.finished_time` (4 s) after it finished, with no request in between.
- `several`: three at once; all rows go, the page gets all of the room back.
- `failed`: the server cuts the file off; the red row stays three times as long (12 s).
- `canceled`: `download-cancel` on a slow download; the same 12 s.
- `tab`: a download finishing while another tab is showing.
- `long`: a slow download (8 s): its row is there the whole time.
- `dismiss`: `download-bar-toggle` while a slow download runs: the bar goes at once, the
  download goes on to the end (the file is whole), the statusbar's indicator says one is
  running, and nothing comes back when it finishes.
- `esc`: the line Escape runs in normal mode (`<Escape>` in `defaults.rs`) hides the bar
  too.
- `failure`: a hidden download that fails brings the bar back with its red row.
- `new`: a new download brings the bar back with its own row only.
- `toggle`: `download-bar-toggle` on a hidden bar shows the running rows again.
- `prompt`: the location prompt answered with `prompt-open-download` (open when done,
  here with `true`, which opens nothing): the row leaves when the download finishes.

`--probe` prints the timeline of the first cases without the checks that need 3.17 (for
measuring an older build).

Exit status 0 when every case passed. Output: one PASS/FAIL line per check.
"""
import argparse
import http.server
import json
import os
import re
import secrets
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse
from datetime import datetime

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
FAILED = []
ROW = 18  # `DOWNLOAD_ROW_H` in downloads.rs
PAD = 4  # the bar's margin
DONE_SECS = 4.0  # `downloads.bar.finished_time`'s default
FAILED_SECS = 12.0  # three times it
BAR_LINE = re.compile(r"^(\S+)\s+\w+\s+\S+: downloads bar: (\d+) rows?, (\d+) px, (\d+) hidden running")
FINISHED_LINE = re.compile(r"^(\S+)\s+\w+\s+\S+: download finished: .*state=(\w+)|"
                           r"^(\S+)\s+\w+\s+\S+:.*state=(\w+).*download finished")


def check(ok, what, detail=""):
    print(("PASS " if ok else "FAIL ") + what + (f" ({detail})" if detail and not ok else ""))
    if not ok:
        FAILED.append(what)
    return ok


def stamp(s):
    """A tracing timestamp (`2026-12-19T23:01:02.123456Z`) as seconds since the epoch."""
    s = s.rstrip("Z")
    if "." in s:
        head, frac = s.split(".", 1)
        s = head + "." + frac[:6]
    return datetime.fromisoformat(s + "+00:00").timestamp()


# --- the server -----------------------------------------------------------------------------

class Handler(http.server.BaseHTTPRequestHandler):
    """`/` a page; `/file/NAME?size=N&secs=S&cut=F` NAME as an attachment of N bytes, sent
    over S seconds, cut off (the connection dropped) after the fraction F."""

    protocol_version = "HTTP/1.1"

    def log_message(self, *a):
        pass

    def do_GET(self):
        u = urllib.parse.urlparse(self.path)
        q = dict(urllib.parse.parse_qsl(u.query))
        if not u.path.startswith("/file/"):
            body = b"<title>dl</title><body style=margin:0>downloads</body>"
            self.send_response(200)
            self.send_header("Content-Type", "text/html")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        name = u.path[len("/file/"):]
        size = int(q.get("size", "200000"))
        secs = float(q.get("secs", "0"))
        cut = float(q.get("cut", "0"))
        # `resume=1`: validators and byte ranges, so Chromium resumes a cut download where
        # it stopped; only the first request is cut.
        resume = q.get("resume") == "1"
        start = 0
        rng = self.headers.get("Range", "")
        if resume and rng.startswith("bytes="):
            start = int(rng[len("bytes="):].split("-")[0] or 0)
            cut = 0
            self.send_response(206)
            self.send_header("Content-Range", f"bytes {start}-{size - 1}/{size}")
        else:
            self.send_response(200)
        if resume:
            self.send_header("ETag", '"v1"')
            self.send_header("Last-Modified", "Mon, 01 Dec 2026 00:00:00 GMT")
            self.send_header("Accept-Ranges", "bytes")
        self.send_header("Content-Type", "application/octet-stream")
        self.send_header("Content-Disposition", f'attachment; filename="{name}"')
        self.send_header("Content-Length", str(size - start))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        steps = 40
        chunk = max(1, size // steps)
        sent = start
        try:
            while sent < size:
                n = min(chunk, size - sent)
                if cut and sent + n > size * cut:
                    # Cut off: no more bytes, and the connection goes.
                    self.wfile.flush()
                    self.connection.shutdown(socket.SHUT_RDWR)
                    self.close_connection = True
                    return
                self.wfile.write(b"\0" * n)
                self.wfile.flush()
                sent += n
                if secs:
                    time.sleep(secs / steps)
        except (BrokenPipeError, ConnectionResetError, OSError):
            self.close_connection = True


class Server:
    def __init__(self):
        self.httpd = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.httpd.daemon_threads = True
        self.port = self.httpd.server_address[1]
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()

    def url(self, path):
        return f"http://127.0.0.1:{self.port}{path}"

    def stop(self):
        self.httpd.shutdown()


# --- Ermine ---------------------------------------------------------------------------------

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
    def __init__(self, bundle, d, start_url):
        self.dir = d
        if bundle.endswith(".app"):
            self.exe = os.path.join(bundle, "Contents/MacOS/ermine")
            self.cli = os.path.join(bundle, "Contents/MacOS/ermine-cli")
        else:
            self.exe = os.path.join(bundle, "ermine")
            self.cli = os.path.join(bundle, "ermine-cli")
        self.env = dict(os.environ)
        for k in ("ERMINE_RPC_SOCKET", "RUST_LOG"):
            self.env.pop(k, None)
        self.env.update({
            "ERMINE_DIR": d, "ERMINE_NEW_INSTANCE": "1", "ERMINE_FOREGROUND": "1",
            "ERMINE_TEST_BACKGROUND": "1", "ERMINE_TEST_INVISIBLE": "1",
            "ERMINE_TEST_KEY": secrets.token_hex(32),
            "RUST_LOG": "ermine=debug,ermine_perf=trace",
        })
        self.log = os.path.join(d, "test.log")
        with open(self.log, "w") as f:
            self.proc = subprocess.Popen([self.exe, start_url], env=self.env,
                                         stdin=subprocess.DEVNULL, stdout=f, stderr=f,
                                         start_new_session=True)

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
            if tabs and not tabs[0].get("loading") and tabs[0].get("title") == "dl":
                return tabs
            if self.proc.poll() is not None:
                return None
            time.sleep(0.3)
        return None

    def run(self, command):
        return self.call("command.run", {"command": command})

    def height(self):
        h, _ = self.call("js.eval", {"code": "innerHeight"}, wait=5)
        return h

    def settled(self, want=None, secs=6):
        """innerHeight once two reads agree (or once it equals `want`)."""
        last = None
        deadline = time.time() + secs
        while time.time() < deadline:
            time.sleep(0.15)
            h = self.height()
            if want is not None and h == want:
                return h
            if want is None and h is not None and h == last:
                return h
            last = h
        return last

    def text(self):
        with open(self.log, errors="replace") as f:
            return f.read()

    def bar_lines(self):
        """`(time, rows, px, hidden running)` for every `downloads bar:` line."""
        return [(stamp(m[1]), int(m[2]), int(m[3]), int(m[4]))
                for m in (BAR_LINE.match(l) for l in self.text().splitlines()) if m]

    def finished(self):
        """`(time, state)` of every `download finished` line."""
        out = []
        for line in self.text().splitlines():
            if "download finished" not in line:
                continue
            m = re.search(r"state=(\w+)", line)
            out.append((stamp(line.split()[0]), m[1] if m else "?"))
        return out

    def wait_log(self, fn, secs):
        """Read the log (no request to Ermine) until `fn()` is true."""
        deadline = time.time() + secs
        while time.time() < deadline:
            v = fn()
            if v:
                return v
            time.sleep(0.1)
        return None

    def quit(self, secs=40):
        subprocess.run([self.cli, "--timeout", "10", ":quit"], env=self.env,
                       capture_output=True, timeout=20)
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


def bar(n):
    return 0 if n == 0 else n * ROW + PAD


# --- cases ----------------------------------------------------------------------------------

class Ctx:
    def __init__(self, e, server, dl, h0, probe):
        self.e, self.server, self.dl, self.h0, self.probe = e, server, dl, h0, probe

    def url(self, name, **q):
        return self.server.url(f"/file/{name}?" + urllib.parse.urlencode(q))

    def download(self, name, **q):
        return self.e.run(f"download {self.url(name, **q)}")

    def n_finished(self):
        return len(self.e.finished())

    def wait_finished(self, n, secs=30):
        """Wait (reading the log only) until `n` downloads have finished; their lines."""
        return self.e.wait_log(lambda: (f := self.e.finished()) and len(f) >= n and f, secs)

    def quiet_until_gone(self, since, secs):
        """No requests for `secs`; then the time the bar's height went to 0 after `since`."""
        time.sleep(secs)
        lines = self.e.bar_lines()
        for t, rows, px, _ in lines:
            if t >= since and px == 0:
                return t
        if self.probe and not lines:
            # A build without the `downloads bar:` line: the bar's own refresh after the
            # finish (its redraw request, `ermine_perf=trace`).
            for line in self.e.text().splitlines():
                if "redraw asked" in line and "downloads.rs" in line:
                    t = stamp(line.split()[0])
                    if t > since + 0.5:
                        return t
        return None


def timeline(c, name, start, end, step=0.25):
    """innerHeight sampled from now until `end()` is true or 40 s: (seconds, bar px)."""
    out = []
    t0 = time.time()
    while time.time() - t0 < 40:
        h = c.e.height()
        if h is not None:
            px = c.h0 - h
            if not out or out[-1][1] != px:
                out.append((round(time.time() - start, 2), px))
        if end(out):
            break
        time.sleep(step)
    print(f"     {name}: bar px over time (s after start): {out}")
    return out


def case_one(c):
    n = c.n_finished()
    t_start = time.time()
    c.download("one.bin", size=200_000)
    fin = c.wait_finished(n + 1)
    if not check(bool(fin), "one: the download finished"):
        return
    t_fin = fin[-1][0]
    check(fin[-1][1] == "Done", "one: it finished done", fin[-1][1])
    gone_at = c.quiet_until_gone(t_fin, DONE_SECS + 3)
    if c.probe:
        print(f"     one: finished {t_fin - t_start:.2f} s after the start; bar line at 0 px "
              f"{'never' if gone_at is None else f'{gone_at - t_fin:.2f} s after it'}")
    else:
        check(gone_at is not None and DONE_SECS - 0.3 <= gone_at - t_fin <= DONE_SECS + 1.5,
              "one: with no input, the bar's height went to 0 about 4 s after it finished",
              f"{None if gone_at is None else round(gone_at - t_fin, 2)}")
    h = c.e.settled(c.h0)
    check(h == c.h0, "one: the page has all of its height back", f"{c.h0} -> {h}")


def case_several(c):
    n = c.n_finished()
    start = time.time()
    for i in range(3):
        c.download(f"several-{i}.bin", size=150_000, secs=1 + i)
    tl = timeline(c, "several", start, lambda o: len(o) > 1 and o[-1][1] == 0 and
                  max(p for _, p in o) > 0)
    check(max((p for _, p in tl), default=0) == bar(3), "several: three rows at once",
          f"{tl}")
    check(tl and tl[-1][1] == 0, "several: the bar went once every row had left", f"{tl}")
    fin = c.e.finished()[n:]
    if len(fin) >= 3 and tl and tl[-1][1] == 0:
        last = fin[-1][0] - start
        took = tl[-1][0] - last
        check(DONE_SECS - 0.5 <= took <= DONE_SECS + 1.5,
              "several: the last row left about 4 s after the last finish", f"{took:.2f}")


def case_failed(c):
    n = c.n_finished()
    c.download("failed.bin", size=2_000_000, secs=2, cut=0.3)
    fin = c.wait_finished(n + 1)
    if not check(bool(fin), "failed: the download ended"):
        return
    t_fin, state = fin[-1]
    print(f"     failed: state {state}")
    check(state.startswith("Error"), "failed: it ended in an error", state)
    gone_at = c.quiet_until_gone(t_fin, FAILED_SECS + 3)
    if c.probe:
        print(f"     failed: bar at 0 px {'never' if gone_at is None else f'{gone_at - t_fin:.2f} s'} "
              "after it ended")
    else:
        check(gone_at is not None and FAILED_SECS - 0.3 <= gone_at - t_fin <= FAILED_SECS + 1.5,
              "failed: the red row stayed about 12 s, then the bar went with no input",
              f"{None if gone_at is None else round(gone_at - t_fin, 2)}")
    check(c.e.settled(c.h0) == c.h0, "failed: the page has its height back")


def case_canceled(c):
    c.download("canceled.bin", size=5_000_000, secs=30)
    time.sleep(1.5)
    # `download-cancel` marks it canceled at once (no `download finished` line): its row's
    # time starts with the command.
    t_fin = time.time()
    _, err = c.e.run("download-cancel")
    check(err is None, "canceled: download-cancel runs", f"{err}")
    gone_at = c.quiet_until_gone(t_fin, FAILED_SECS + 3)
    if c.probe:
        print(f"     canceled: bar at 0 px {'never' if gone_at is None else f'{gone_at - t_fin:.2f} s'} "
              "after the cancel")
    else:
        check(gone_at is not None and FAILED_SECS - 0.3 <= gone_at - t_fin <= FAILED_SECS + 1.5,
              "canceled: the row stayed about 12 s, then the bar went with no input",
              f"{None if gone_at is None else round(gone_at - t_fin, 2)}")
    check(c.e.settled(c.h0) == c.h0, "canceled: the page has its height back")


def case_tab(c):
    n = c.n_finished()
    c.download("tab.bin", size=300_000, secs=2)
    time.sleep(0.5)
    c.e.run(f"open -t {c.server.url('/other')}")
    fin = c.wait_finished(n + 1)
    if not check(bool(fin), "tab: the download finished while another tab showed"):
        return
    gone_at = c.quiet_until_gone(fin[-1][0], DONE_SECS + 3)
    if c.probe:
        print(f"     tab: bar at 0 px {'never' if gone_at is None else f'{gone_at - fin[-1][0]:.2f} s'} "
              "after it finished")
    else:
        check(gone_at is not None, "tab: the bar went by itself on the other tab")
    check(c.e.settled(c.h0) == c.h0, "tab: the other tab's page has all of its height")
    c.e.run("tab-close")
    c.e.settled(c.h0)


def case_long(c):
    n = c.n_finished()
    start = time.time()
    c.download("long.bin", size=4_000_000, secs=8)
    samples = []
    while time.time() - start < 7:
        h = c.e.height()
        if h is not None:
            samples.append(c.h0 - h)
        time.sleep(0.5)
    check(samples and all(p == bar(1) for p in samples[2:]),
          "long: the row is in the bar the whole time it runs", f"{samples}")
    c.wait_finished(n + 1)
    c.e.settled(c.h0, secs=DONE_SECS + 3)


def case_dismiss(c):
    n = c.n_finished()
    name = "dismiss.bin"
    size = 3_000_000
    c.download(name, size=size, secs=6)
    check(c.e.settled(c.h0 - bar(1)) == c.h0 - bar(1), "dismiss: the row is in the bar")
    t = time.time()
    _, err = c.e.run("download-bar-toggle")
    check(err is None, "dismiss: download-bar-toggle runs", f"{err}")
    h = c.e.settled(c.h0, secs=3)
    check(h == c.h0, "dismiss: the bar is gone at once, the page has all of its height",
          f"{c.h0} -> {h}")
    lines = [l for l in c.e.bar_lines() if l[0] >= t - 0.5]
    check(any(l[2] == 0 and l[3] == 1 for l in lines),
          "dismiss: the statusbar's indicator shows the one running download", f"{lines}")
    fin = c.wait_finished(n + 1)
    check(bool(fin) and fin[-1][1] == "Done", "dismiss: the hidden download went on to the end",
          f"{fin[-1] if fin else None}")
    path = os.path.join(c.dl, name)
    got = os.path.getsize(path) if os.path.exists(path) else -1
    check(got == size, "dismiss: the file is whole", f"{got} of {size}")
    time.sleep(1)
    later = [l for l in c.e.bar_lines() if l[0] >= t]
    check(all(l[2] == 0 for l in later), "dismiss: the bar did not come back when it finished",
          f"{later}")
    check(later and later[-1][3] == 0, "dismiss: the indicator went when it finished",
          f"{later}")
    check(c.e.settled() == c.h0, "dismiss: the page keeps all of its height")


def escape_line():
    """The command line Escape runs in normal mode (the default binding; normal mode's
    table comes first in defaults.rs)."""
    src = open(os.path.join(ROOT, "crates/ermine-core/src/defaults.rs")).read()
    m = re.search(r'\(\s*"<Escape>",\s*"([^"]*)",?\s*\)', src)
    return m[1]


def case_esc(c):
    n = c.n_finished()
    line = escape_line()
    check("download-bar-toggle --hide" in line, "esc: Escape's line hides the bar", line)
    c.download("esc.bin", size=2_000_000, secs=4)
    check(c.e.settled(c.h0 - bar(1)) == c.h0 - bar(1), "esc: the row is in the bar")
    _, err = c.e.run(line)
    check(err is None, "esc: Escape's line runs", f"{err}")
    check(c.e.settled(c.h0, secs=3) == c.h0, "esc: the bar is gone")
    # A second Escape with the bar hidden changes nothing (no toggle back).
    c.e.run(line)
    check(c.e.settled() == c.h0, "esc: a second Escape leaves it hidden")
    c.wait_finished(n + 1)


def case_failure(c):
    n = c.n_finished()
    c.download("failure.bin", size=3_000_000, secs=4, cut=0.5)
    c.e.settled(c.h0 - bar(1))
    c.e.run("download-bar-toggle --hide")
    check(c.e.settled(c.h0, secs=3) == c.h0, "failure: the bar is hidden")
    fin = c.wait_finished(n + 1)
    check(bool(fin) and fin[-1][1].startswith("Error"), "failure: the download failed",
          f"{fin[-1] if fin else None}")
    h = c.e.settled(c.h0 - bar(1), secs=3)
    check(h == c.h0 - bar(1), "failure: the bar came back with its red row", f"{c.h0} -> {h}")
    if fin:
        gone_at = c.quiet_until_gone(fin[-1][0], FAILED_SECS + 3)
        check(gone_at is not None, "failure: and left by itself")
    c.e.settled(c.h0)


def case_new(c):
    n = c.n_finished()
    c.download("new-a.bin", size=3_000_000, secs=6)
    c.e.settled(c.h0 - bar(1))
    c.e.run("download-bar-toggle --hide")
    check(c.e.settled(c.h0, secs=3) == c.h0, "new: the bar is hidden")
    c.download("new-b.bin", size=200_000, secs=1)
    h = c.e.settled(c.h0 - bar(1), secs=3)
    check(h == c.h0 - bar(1), "new: a new download brings the bar back with its own row only",
          f"{c.h0} -> {h}")
    c.wait_finished(n + 2)
    c.e.settled(c.h0, secs=DONE_SECS + 3)


def case_toggle(c):
    n = c.n_finished()
    c.download("toggle.bin", size=3_000_000, secs=5)
    c.e.settled(c.h0 - bar(1))
    c.e.run("download-bar-toggle")
    check(c.e.settled(c.h0, secs=3) == c.h0, "toggle: the first toggle hides the bar")
    c.e.run("download-bar-toggle")
    h = c.e.settled(c.h0 - bar(1), secs=3)
    check(h == c.h0 - bar(1), "toggle: the second shows the running row again", f"{h}")
    c.wait_finished(n + 1)
    c.e.settled(c.h0, secs=DONE_SECS + 3)
    _, err = c.e.run("download-bar-toggle")
    check(err is None, "toggle: with nothing to show it says so and does nothing", f"{err}")
    check(c.e.settled() == c.h0, "toggle: no empty bar")


def case_prompt(c):
    n = c.n_finished()
    c.e.call("config.set", {"name": "downloads.location.prompt", "value": True, "temp": True})
    c.download("prompt.bin", size=600_000, secs=2)
    time.sleep(1)
    _, err = c.e.run("prompt-open-download true")
    check(err is None, "prompt: prompt-open-download runs", f"{err}")
    fin = c.wait_finished(n + 1)
    check(bool(fin) and fin[-1][1] == "Done", "prompt: the download finished",
          f"{fin[-1] if fin else None}")
    if fin:
        gone_at = c.e.wait_log(lambda: next((t for t, _, px, _ in c.e.bar_lines()
                                             if t >= fin[-1][0] - 0.05 and px == 0), None), 3)
        check(gone_at is not None and gone_at - fin[-1][0] < 1,
              "prompt: opened when done, its row left at once",
              f"{None if gone_at is None else round(gone_at - fin[-1][0], 2)}")
    c.e.call("config.set", {"name": "downloads.location.prompt", "value": False, "temp": True})
    c.e.settled(c.h0)


def case_resume(c):
    """Cut once with validators: Chromium resumes it by itself; the row stays a running
    row while it does, and leaves like a done one."""
    n = c.n_finished()
    start = time.time()
    c.download("resume.bin", size=2_000_000, secs=3, cut=0.4, resume=1)
    tl = timeline(c, "resume", start, lambda o: len(o) > 1 and o[-1][1] == 0, step=0.5)
    fin = c.e.finished()[n:]
    print(f"     resume: finished {[(round(t - start, 2), s) for t, s in fin]}")
    check(bool(fin) and fin[-1][1] == "Done", "resume: the download resumed and finished",
          f"{fin}")
    check(tl and tl[-1][1] == 0, "resume: the bar went by itself", f"{tl}")


def case_askcancel(c):
    """The location prompt dismissed: the row is a canceled one."""
    c.e.call("config.set", {"name": "downloads.location.prompt", "value": True, "temp": True})
    start = time.time()
    c.download("ask.bin", size=600_000, secs=2)
    time.sleep(1)
    c.e.run("mode-leave")
    tl = timeline(c, "askcancel", start, lambda o: len(o) > 1 and o[-1][1] == 0, step=0.5)
    check(tl and tl[-1][1] == 0, "askcancel: the bar went by itself", f"{tl}")
    c.e.call("config.set", {"name": "downloads.location.prompt", "value": False, "temp": True})


CASES = {
    "one": case_one,
    "several": case_several,
    "failed": case_failed,
    "canceled": case_canceled,
    "tab": case_tab,
    "long": case_long,
    "resume": case_resume,
    "askcancel": case_askcancel,
    "dismiss": case_dismiss,
    "esc": case_esc,
    "failure": case_failure,
    "new": case_new,
    "toggle": case_toggle,
    "prompt": case_prompt,
}
PROBE = ["one", "several", "failed", "canceled", "tab", "long"]


def main():
    ap = argparse.ArgumentParser()
    default = "bundle/Ermine.app" if sys.platform == "darwin" else "bundle"
    ap.add_argument("--bundle", default=os.path.join(ROOT, default))
    ap.add_argument("--probe", action="store_true",
                    help="timelines only, for a build before 3.17")
    ap.add_argument("cases", nargs="*")
    a = ap.parse_args()
    names = a.cases or (PROBE if a.probe else list(CASES))
    os.makedirs(os.path.join(ROOT, "target"), exist_ok=True)
    d = tempfile.mkdtemp(prefix="downloads-bar-", dir=os.path.join(ROOT, "target"))
    dl = os.path.join(d, "dl")
    os.makedirs(dl)
    with open(os.path.join(d, "config.toml"), "w") as f:
        f.write('"downloads.location.prompt" = false\n')
        f.write(f'"downloads.location.directory" = "{dl}"\n')
        f.write('"content.https_upgrade" = false\n')
    server = Server()
    e = Ermine(a.bundle, d, server.url("/"))
    try:
        if check(e.wait_ready() is not None, "Ermine starts"):
            h0 = e.settled()
            print(f"     page height without the bar: {h0}")
            c = Ctx(e, server, dl, h0, a.probe)
            for name in names:
                print(f"--- {name}")
                CASES[name](c)
    finally:
        check(e.quit(), "Ermine quits")
        server.stop()
        if not gone(d):
            e.kill_all()
            check(False, "no process of the scratch directory is left")
        elif not FAILED:
            shutil.rmtree(d, ignore_errors=True)
        else:
            print(f"     log: {e.log}")
    print("FAILED: " + ", ".join(FAILED) if FAILED else "all passed")
    return 1 if FAILED else 0


if __name__ == "__main__":
    sys.exit(main())
