#!/usr/bin/env python3
"""Ermine's own performance numbers, on local pages only (method: docs/PERFORMANCE.md).

    python3 -I tools/perf.py [--app PATH] [--runs N] [--only SECTIONS] [--json OUT]
                             [--compare PREV.json] [--adblock-cache DIR] [--idle-secs S]
                             [--config TOML] [--ab OTHER --rounds N]

Sections (default all): startup, session (memory, processes and threads, new tab, idle CPU,
heavy page, busy background tabs), latency (keys -> screen), pages (ermine:// pages),
models (process model and low-end mode: renderers and memory for 10 tabs of two sites).

Every instance runs with a throwaway ERMINE_DIR (seeded with 5000 history entries) and
its own RPC socket, against a threaded server on 127.0.0.1 that this script runs; it is
ended with RPC `quit`, never killed. `localhost` and `127.0.0.1` are two sites. With
`--adblock-cache DIR` the block lists in DIR (`adblock-cache.dat`, `blocked-hosts`, and the
phishing lists' `safety-lists.dat`) are copied into every profile; when DIR has no
`adblock-cache.dat`, the first session runs `:adblock-update` (network) and saves them
there. Without `safety-lists.dat` (or with one downloaded more than a day ago) each
instance downloads the phishing lists after its first page loads; `--config
'"content.safety.lists" = []'` turns them off.

Latencies are measured from Ermine's own log: `ermine_perf` debug lines (`key in`, `frame`,
`completion`, `loading`, `address`) and page-side wall-clock stamps (scroll and visibility
events, hint labels, navigation start), on the same clock. Keys are posted with
`cargo xtask keys --pid` (macOS) or xdotool (Linux). A release older than these log lines
reports `-` for them.

The table prints the median, min and max of the runs; `--json` saves it and `--compare`
adds the previous file's medians and the change. `--ab OTHER` measures --app (A) and OTHER
(B) in turn, `--rounds` times, and prints the median of the round medians of both: the way
to compare two bundles, since one bundle's runs minutes apart differ by up to 2x.
"""

import argparse
import atexit
import datetime as dt
import http.server
import json
import os
import platform
import re
import shutil
import socket
import socketserver
import sqlite3
import statistics
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(REPO, "sdks", "python"))
import ermine  # noqa: E402  (the SDK, dependency-free)

MAC = platform.system() == "Darwin"

# --- pages ------------------------------------------------------------------------------

PERF_JS = """
<script>
window.__perf = {ev: []};
function __wall() { return performance.timeOrigin + performance.now(); }
function __rec(kind, extra) {
  const e = Object.assign({kind: kind, t: __wall()}, extra || {});
  __perf.ev.push(e);
  requestAnimationFrame(() => { e.raf = __wall(); });
}
function __beacon(kind) {
  const n = performance.getEntriesByType('navigation')[0];
  const q = new URLSearchParams({kind: kind, k: KEY, origin: performance.timeOrigin,
    load: n ? n.loadEventEnd - n.startTime : 0, now: __wall()});
  fetch('/beacon?' + q, {cache: 'no-store'}).catch(() => {});
}
addEventListener('load', () => setTimeout(() => __beacon('load'), 0));
addEventListener('scroll', () => __rec('scroll', {y: scrollY}), {passive: true});
document.addEventListener('visibilitychange',
  () => __rec('vis', {s: document.visibilityState}));
new MutationObserver((ms) => {
  for (const m of ms) for (const n of m.addedNodes)
    if (n.nodeType === 1 && (n.hasAttribute('data-ermine-hint') || n.id === 'ermine-hints')) {
      __rec('hints'); return;
    }
}).observe(document.documentElement, {childList: true, subtree: true});
new MutationObserver((ms) => {
  for (const m of ms) if (m.target.id === 'ermine-caret') { __rec('caret'); return; }
}).observe(document.documentElement, {attributes: true, attributeFilter: ['style'], subtree: true});
</script>
"""

TEXT = "<p>" + ("Lorem ipsum dolor sit amet, consectetur adipiscing elit. " * 12) + "</p>"


def page(key, title, body, head=""):
    return (
        "<!doctype html><html><head><meta charset=utf-8><title>%s</title>"
        "<script>const KEY=%s;</script>%s%s</head><body>%s</body></html>"
        % (title, json.dumps(key), PERF_JS, head, body)
    )


def render(path, q):
    key = q.get("k", "x")
    if path == "/p":
        return page(key, q.get("t", "page " + key), "<h1>%s</h1>%s" % (key, TEXT * 4))
    if path == "/long":
        body = "".join("<h2>section %d</h2>%s" % (i, TEXT) for i in range(400))
        return page(key, "long " + key, body)
    if path == "/links":
        n = int(q.get("n", "500"))
        body = " ".join('<a href="/p?k=landed-%s-%d">link %d</a>' % (key, i, i) for i in range(n))
        return page(key, "links " + key, "<p style='line-height:2'>%s</p>" % body)
    if path == "/heavy":
        n, s, c = int(q.get("n", "300")), int(q.get("s", "60")), int(q.get("c", "20"))
        head = "".join('<link rel=stylesheet href="/r/css?i=%d&k=%s">' % (i, key) for i in range(c))
        body = "".join('<script src="/r/js?i=%d&k=%s"></script>' % (i, key) for i in range(s))
        # Five requests EasyList blocks (`/prebid.js`): the server counts what arrives.
        body += "".join('<script src="/r/prebid.js?i=%d&k=%s"></script>' % (i, key)
                        for i in range(5))
        body += "".join('<img width=16 height=16 src="/r/img?i=%d&k=%s">' % (i, key)
                        for i in range(n))
        return page(key, "heavy " + key, body + TEXT, head)
    if path == "/busy":
        body = """<div id=box style="position:relative;width:40px;height:40px;background:#c33"></div>
<p id=t></p><script>
let x = 0, frames = 0;
setInterval(() => { x = (x + 3) % 600; box.style.left = x + 'px';
  t.textContent = 'tick ' + x; }, 16);
(function f() { frames++; requestAnimationFrame(f); })();
</script>"""
        return page(key, "busy " + key, body)
    if path == "/frame":
        other = q.get("other", "")
        return page(key, "frame " + key, "<iframe src='%s/p?k=inner-%s'></iframe>" % (other, key))
    return None


GIF = bytes.fromhex(
    "47494638396101000100800000000000ffffff21f90401000000002c00000000010001000002024401003b"
)


class Server:
    def __init__(self):
        self.beacons = []
        self.hits = {}
        self.cond = threading.Condition()
        server = self

        class Handler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"
            # Headers and body go out in two writes: with Nagle on, Linux's delayed ACK
            # held every keep-alive response 40 ms (a heavy page took 2.6 s instead of 0.2).
            disable_nagle_algorithm = True

            def log_message(self, *a):
                pass

            def reply(self, body, ctype):
                self.send_response(200)
                self.send_header("Content-Type", ctype)
                self.send_header("Content-Length", str(len(body)))
                self.send_header("Cache-Control", "no-store")
                self.end_headers()
                self.wfile.write(body)

            def do_GET(self):
                u = urllib.parse.urlsplit(self.path)
                q = dict(urllib.parse.parse_qsl(u.query))
                if u.path == "/beacon":
                    q["recv"] = time.time() * 1000
                    with server.cond:
                        server.beacons.append(q)
                        server.cond.notify_all()
                    return self.reply(b"", "text/plain")
                if u.path == "/r/img":
                    return self.reply(GIF, "image/gif")
                if u.path == "/r/prebid.js":
                    with server.cond:
                        server.hits[q.get("k")] = server.hits.get(q.get("k"), 0) + 1
                    return self.reply(b"//", "text/javascript")
                if u.path == "/r/js":
                    return self.reply(b"window.__n=(window.__n||0)+1;" + b"//" * 500,
                                      "text/javascript")
                if u.path == "/r/css":
                    return self.reply((".c%s{color:#123}" % q.get("i")).encode() * 40, "text/css")
                html = render(u.path, q)
                if html is None:
                    self.send_response(404)
                    self.send_header("Content-Length", "0")
                    self.end_headers()
                    return
                self.reply(html.encode(), "text/html; charset=utf-8")

        class Threaded(socketserver.ThreadingMixIn, http.server.HTTPServer):
            daemon_threads = True

        self.httpd = Threaded(("127.0.0.1", 0), Handler)
        self.port = self.httpd.server_address[1]
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()

    def url(self, path, host="127.0.0.1"):
        return "http://%s:%d%s" % (host, self.port, path)

    def wait(self, key, kind="load", timeout=30):
        deadline = time.time() + timeout
        with self.cond:
            while True:
                for b in self.beacons:
                    if b.get("k") == key and b.get("kind") == kind:
                        return b
                left = deadline - time.time()
                if left <= 0:
                    return None
                self.cond.wait(left)


# --- the instance -----------------------------------------------------------------------

LOG_RE = re.compile(r"^(\d{4}-\d\d-\d\dT[\d:.]+)Z\s+(\w+)\s+([\w:]+):\s*(.*)$")
ANSI = re.compile(r"\x1b\[[0-9;]*m")


def log_time(stamp):
    return dt.datetime.fromisoformat(stamp).replace(tzinfo=dt.timezone.utc).timestamp() * 1000


def exe_of(app):
    if app.endswith(".app"):
        return os.path.join(app, "Contents", "MacOS", "ermine")
    return os.path.join(app, "ermine") if os.path.isdir(app) else app


def seed_history(path, n=5000):
    db = sqlite3.connect(path)
    db.executescript(
        "CREATE TABLE IF NOT EXISTS History (url TEXT NOT NULL, title TEXT NOT NULL, "
        "atime INTEGER NOT NULL, redirect BOOLEAN NOT NULL);"
        "CREATE TABLE IF NOT EXISTS CompletionHistory (url TEXT PRIMARY KEY, "
        "title TEXT NOT NULL, last_atime INTEGER NOT NULL);"
    )
    now = int(time.time())
    rows = [("https://site%d.example.org/path/%d?q=%d" % (i % 300, i, i * 7),
             "Example page number %d about topic %d" % (i, i % 97), now - i * 60)
            for i in range(n)]
    db.executemany("INSERT INTO History VALUES (?, ?, ?, 0)", rows)
    db.executemany("INSERT OR REPLACE INTO CompletionHistory VALUES (?, ?, ?)", rows)
    db.commit()
    db.close()


# Instances still running: quit (never killed) when the script ends early.
LIVE = []
atexit.register(lambda: [i.quit() for i in list(LIVE)])


class Instance:
    def __init__(self, opts, home=None, config=""):
        self.opts = opts
        self.home = home or tempfile.mkdtemp(prefix="home-", dir=opts.workdir)
        fresh = not os.path.exists(os.path.join(self.home, "config.toml"))
        if fresh:
            with open(os.path.join(self.home, "config.toml"), "w") as f:
                # --config first: its top-level keys must precede the section's tables.
                f.write((getattr(opts, "config", "") or "") + "\n" + config)
            seed_history(os.path.join(self.home, "history.sqlite"))
            if opts.adblock_cache:
                for name in ("adblock-cache.dat", "blocked-hosts", "safety-lists.dat"):
                    src = os.path.join(opts.adblock_cache, name)
                    if os.path.exists(src):
                        shutil.copy(src, self.home)
        # sun_path is ~104 bytes: the socket lives in a short temporary directory.
        self.sockdir = tempfile.mkdtemp(prefix="ep")
        self.sock = os.path.join(self.sockdir, "s")
        self.logpath = os.path.join(self.home, "perf-%d.log" % int(time.time() * 1000))
        self.proc = None
        self.rpc = None
        self.log_pos = 0

    def start(self, url):
        env = dict(os.environ)
        # ERMINE_TEST_MOCK_KEYCHAIN: the throwaway profile's cookie key is Chromium's mock
        # one, not a new item in the login Keychain per run (2.0.0 on; older builds always
        # used the mock key).
        env.update(ERMINE_DIR=self.home, ERMINE_RPC_SOCKET=self.sock, ERMINE_FOREGROUND="1",
                   ERMINE_NEW_INSTANCE="1", ERMINE_TEST_MOCK_KEYCHAIN="1",
                   RUST_LOG=self.opts.log)
        log = open(self.logpath, "w")
        t0 = time.time() * 1000
        argv = [exe_of(self.opts.app), url, ":later 600000 quit"]
        argv += (getattr(self.opts, "chromium_args", "") or "").split()
        self.proc = subprocess.Popen(argv,
                                     env=env, stdout=log, stderr=log, stdin=subprocess.DEVNULL,
                                     start_new_session=True)
        deadline = time.time() + 30
        while time.time() < deadline:
            try:
                self.rpc = ermine.Ermine(self.sock)
                break
            except OSError:
                time.sleep(0.02)
        if self.rpc is None:
            raise SystemExit("perf: no RPC socket from %s" % self.opts.app)
        LIVE.append(self)
        return t0

    def quit(self):
        if self in LIVE:
            LIVE.remove(self)
        try:
            self.rpc.call("quit")
        except Exception:
            pass
        try:
            self.proc.wait(timeout=20)
        except subprocess.TimeoutExpired:
            print("perf: pid %d did not quit in 20 s (left running)" % self.proc.pid,
                  file=sys.stderr)
        shutil.rmtree(self.sockdir, ignore_errors=True)

    def discard(self):
        if not self.opts.keep:
            shutil.rmtree(self.home, ignore_errors=True)

    def run(self, command):
        return self.rpc.run(command)

    def eval(self, code):
        return self.rpc.eval(code)

    def log_lines(self, since=0):
        """(ms, target, message) of the log lines after byte offset `since`."""
        with open(self.logpath, errors="replace") as f:
            f.seek(since)
            text = f.read()
        out = []
        for line in text.splitlines():
            m = LOG_RE.match(ANSI.sub("", line))
            if m:
                out.append((log_time(m.group(1)), m.group(3), m.group(4)))
        return out

    def mark(self):
        return os.path.getsize(self.logpath)

    def pids(self):
        table = subprocess.run(["ps", "-A", "-o", "pid=,ppid=,time="], capture_output=True,
                               text=True).stdout
        rows = [r.split() for r in table.splitlines() if r.strip()]
        kids = {}
        times = {}
        for pid, ppid, t in rows:
            kids.setdefault(int(ppid), []).append(int(pid))
            times[int(pid)] = proc_cpu_seconds(int(pid)) if not MAC else cpu_seconds(t)
        tree = [self.proc.pid]
        for p in tree:
            tree.extend(kids.get(p, []))
        return tree, times

    def cpu(self):
        """(main process, whole tree) CPU seconds so far."""
        tree, times = self.pids()
        return times.get(self.proc.pid, 0.0), sum(times.get(p, 0.0) for p in tree)

    def memory(self):
        """{kind: (processes, footprint MiB, threads)} plus 'total' and 'main', from
        tools/memstat.sh (a release before its threads column reports 0 threads)."""
        out = subprocess.run([os.path.join(REPO, "tools", "memstat.sh"), str(self.proc.pid)],
                             capture_output=True, text=True).stdout
        kinds = {}
        threads_col = "threads" in out.splitlines()[0] if out else False
        for line in out.splitlines()[1:]:
            parts = line.split()
            if len(parts) < 4 or not parts[0].isdigit():
                continue
            n, mib, t = kinds.get(parts[1], (0, 0, 0))
            kinds[parts[1]] = (n + 1, mib + int(parts[-1]),
                               t + (int(parts[2]) if threads_col else 0))
        kinds["total"] = tuple(sum(v[i] for v in kinds.values()) for i in range(3))
        return kinds


def proc_cpu_seconds(pid):
    """Linux: user + system time from /proc (ps rounds TIME to whole seconds there)."""
    try:
        with open("/proc/%d/stat" % pid) as f:
            fields = f.read().rsplit(")", 1)[1].split()
        return (int(fields[11]) + int(fields[12])) / os.sysconf("SC_CLK_TCK")
    except (OSError, IndexError, ValueError):
        return 0.0


def cpu_seconds(t):
    # ps TIME: [[dd-]hh:]mm:ss[.cc]
    days = 0
    if "-" in t:
        d, t = t.split("-", 1)
        days = int(d)
    parts = [float(p) for p in t.split(":")]
    secs = 0.0
    for p in parts:
        secs = secs * 60 + p
    return days * 86400 + secs


# --- results ----------------------------------------------------------------------------

class Results:
    def __init__(self):
        self.rows = {}  # name -> (unit, [values])
        self.order = []

    def add(self, name, unit, value):
        if name not in self.rows:
            self.rows[name] = (unit, [])
            self.order.append(name)
        if value is not None:
            self.rows[name][1].append(value)

    def table(self, prev=None):
        prev = prev or {}
        head = "%-34s %7s %9s %9s %9s %3s" % ("metric", "unit", "median", "min", "max", "n")
        if prev:
            head += " %9s %7s" % ("previous", "change")
        lines = [head, "-" * len(head)]
        for name in self.order:
            unit, vals = self.rows[name]
            if vals:
                med = statistics.median(vals)
                line = "%-34s %7s %9s %9s %9s %3d" % (name, unit, fmt(med), fmt(min(vals)),
                                                     fmt(max(vals)), len(vals))
            else:
                med = None
                line = "%-34s %7s %9s %9s %9s %3d" % (name, unit, "-", "-", "-", 0)
            p = prev.get(name)
            if prev:
                if p is not None and med is not None:
                    change = "%+.0f%%" % ((med - p) / p * 100) if p else "-"
                    line += " %9s %7s" % (fmt(p), change)
                else:
                    line += " %9s %7s" % ("-", "-")
            lines.append(line)
        return "\n".join(lines)

    def medians(self):
        return {n: (statistics.median(v) if v else None) for n, (_, v) in self.rows.items()}


def fmt(v):
    if v is None:
        return "-"
    if abs(v) >= 100:
        return "%.0f" % v
    if abs(v) >= 10:
        return "%.1f" % v
    return "%.2f" % v


# --- sections ---------------------------------------------------------------------------

def section_startup(opts, srv, res):
    # Not measured: macOS scans a newly built executable at its first launch (2 s), and
    # the first start after a build pages the CEF framework in.
    inst = Instance(opts)
    inst.start(srv.url("/p?k=warmup"))
    srv.wait("warmup", timeout=60)
    time.sleep(1)
    inst.quit()
    inst.discard()
    for i in range(opts.runs):
        inst = Instance(opts)
        for temp in ("cold", "warm"):
            key = "start-%s-%d-%d" % (temp, i, time.time_ns())
            t0 = inst.start(srv.url("/p?k=" + key))
            b = srv.wait(key, timeout=60)
            res.add("startup %s (to load end)" % temp, "ms",
                    float(b["now"]) - t0 if b else None)
            time.sleep(2)
            inst.quit()
        inst.discard()


def settle(secs):
    time.sleep(secs)


def section_session(opts, srv, res):
    inst = Instance(opts)
    inst.start(srv.url("/p?k=first"))
    srv.wait("first", timeout=60)
    if opts.adblock_cache and not os.path.exists(
            os.path.join(opts.adblock_cache, "adblock-cache.dat")):
        update_lists(inst, opts)
    settle(8)
    mem = inst.memory()
    res.add("memory 1 tab: total", "MiB", mem["total"][1])
    res.add("memory 1 tab: main process", "MiB", mem.get("main", (0, 0))[1])
    processes_threads(res, "1 tab", mem)
    # The shape of a report from a user: two tabs, the first split into two panes (three
    # pages, two sites), then back to one tab for the rest.
    first = inst.rpc.current()["id"]
    k1, k2 = "shape-pane-%d" % time.time_ns(), "shape-tab-%d" % time.time_ns()
    pane = inst.rpc.pane_open(url=srv.url("/p?k=" + k1, "localhost"))
    srv.wait(k1)
    inst.run("open -t " + srv.url("/p?k=" + k2))
    srv.wait(k2)
    settle(8)
    processes_threads(res, "2 tabs, 3 panes", inst.memory())
    inst.run("tab-close")
    inst.rpc.pane_close(pane["id"])
    inst.rpc.focus(id=first)
    settle(3)
    # New tabs, five on each site.
    for i in range(9):
        host = "localhost" if i % 2 else "127.0.0.1"
        key = "nt-%d-%d" % (i, time.time_ns())
        t0 = time.time() * 1000
        inst.run("open -t " + srv.url("/p?k=" + key, host))
        b = srv.wait(key)
        res.add("new tab (to load end)", "ms", float(b["now"]) - t0 if b else None)
        time.sleep(0.5)
    settle(10)
    mem = inst.memory()
    res.add("memory 10 tabs: total", "MiB", mem["total"][1])
    for kind in ("main", "renderer", "gpu", "network", "storage", "utility"):
        if kind in mem:
            res.add("memory 10 tabs: %s" % kind, "MiB", mem[kind][1])
    res.add("memory 10 tabs: renderers", "count", mem.get("renderer", (0, 0))[0])
    processes_threads(res, "10 tabs", mem)
    # Idle CPU with the 10 tabs.
    m0 = inst.mark()
    main0, tree0 = inst.cpu()
    time.sleep(opts.idle_secs)
    main1, tree1 = inst.cpu()
    res.add("idle CPU 10 tabs: main process", "%", (main1 - main0) / opts.idle_secs * 100)
    res.add("idle CPU 10 tabs: all processes", "%", (tree1 - tree0) / opts.idle_secs * 100)
    pumps = redraws = secs = 0.0
    for _, target, msg in inst.log_lines(m0):
        m = re.search(r"last ([\d.]+)s: (\d+) cef pumps, (\d+) redraws", msg)
        if m:
            secs += float(m.group(1))
            pumps += int(m.group(2))
            redraws += int(m.group(3))
    res.add("idle CEF pumps", "1/s", pumps / secs if secs else None)
    res.add("idle chrome redraws", "1/s", redraws / secs if secs else None)
    # The heavy page, blocking off and on, alternating.
    for i in range(opts.runs):
        for on in ((False, True) if i % 2 == 0 else (True, False)):
            inst.run("set -t content.blocking.enabled %s" % ("true" if on else "false"))
            key = "heavy-%s-%d-%d" % (on, i, time.time_ns())
            t0 = time.time() * 1000
            inst.run("open " + srv.url("/heavy?k=" + key))
            b = srv.wait(key, timeout=60)
            name = "heavy page, blocking %s" % ("on" if on else "off")
            res.add(name + " (page load)", "ms", float(b["load"]) if b else None)
            res.add(name + " (from command)", "ms", float(b["now"]) - t0 if b else None)
            res.add(name + ": of 5 ad requests, sent", "count", srv.hits.get(key, 0))
            time.sleep(1)
    # Ten busy background tabs, the current one static.
    for i in range(10):
        inst.run("open -b " + srv.url("/busy?k=busy-%d" % i))
    inst.run("open -t " + srv.url("/p?k=quiet"))
    settle(10)
    main0, tree0 = inst.cpu()
    time.sleep(opts.idle_secs / 2)
    main1, tree1 = inst.cpu()
    secs = opts.idle_secs / 2
    res.add("10 busy background tabs: main", "%", (main1 - main0) / secs * 100)
    res.add("10 busy background tabs: all", "%", (tree1 - tree0) / secs * 100)
    # For scale: the same page visible (what hidden-tab throttling saves, per tab).
    inst.run("open " + srv.url("/busy?k=busy-visible"))
    settle(5)
    main0, tree0 = inst.cpu()
    time.sleep(secs)
    main1, tree1 = inst.cpu()
    res.add("1 busy tab visible (+10 background): main", "%", (main1 - main0) / secs * 100)
    res.add("1 busy tab visible (+10 background): all", "%", (tree1 - tree0) / secs * 100)
    inst.quit()
    inst.discard()


def processes_threads(res, label, mem):
    """Process and thread counts, all processes and per kind (`Instance.memory`)."""
    res.add("processes %s" % label, "count", mem["total"][0])
    res.add("threads %s: total" % label, "count", mem["total"][2] or None)
    for kind in ("main", "renderer", "gpu", "network", "storage", "ermine-extras"):
        if kind in mem and mem["total"][2]:
            res.add("threads %s: %s" % (label, kind), "count", mem[kind][2])


def update_lists(inst, opts):
    print("perf: downloading block lists (:adblock-update)", file=sys.stderr)
    inst.run("adblock-update")
    path = os.path.join(inst.home, "adblock-cache.dat")
    deadline = time.time() + 180
    while time.time() < deadline and not os.path.exists(path):
        time.sleep(1)
    time.sleep(3)
    os.makedirs(opts.adblock_cache, exist_ok=True)
    for name in ("adblock-cache.dat", "blocked-hosts", "safety-lists.dat"):
        src = os.path.join(inst.home, name)
        if os.path.exists(src):
            shutil.copy(src, opts.adblock_cache)


# Keys --------------------------------------------------------------------------------------

def xtask():
    built = os.path.join(REPO, "target", "debug", "xtask")
    return [built] if os.path.exists(built) else ["cargo", "xtask"]


XDO = {":": "colon", "<Down>": "Down", "<Escape>": "Escape", "<Return>": "Return", "<Ctrl-d>": "ctrl+d",
       "<Alt-1>": "alt+1", " ": "space", "/": "slash", ".": "period", "?": "question",
       "=": "equal", "&": "ampersand", "-": "minus"}


def send_keys(inst, keys, delay=60):
    if MAC:
        subprocess.run(xtask() + ["keys", "--pid", str(inst.proc.pid), "--delay", str(delay)]
                       + keys, capture_output=True, cwd=REPO)
    else:
        for k in keys:
            subprocess.run(["xdotool", "key", XDO.get(k, k)])
            time.sleep(delay / 1000)


def key_times(lines):
    return [t for t, target, msg in lines if target == "ermine_perf" and msg.startswith("key in")]


def first_after(lines, t, prefix, target="ermine_perf"):
    for lt, tg, msg in lines:
        if lt >= t and tg == target and msg.startswith(prefix):
            return lt
    return None


def page_events(inst):
    try:
        return json.loads(inst.eval("JSON.stringify(__perf.ev.splice(0))") or "[]")
    except Exception:
        return []


def section_latency(opts, srv, res):
    inst = Instance(opts)
    inst.start(srv.url("/long?k=lat0"))
    srv.wait("lat0", timeout=60)
    settle(3)
    ok = True
    for _ in range(opts.runs):
        ok &= latency_round(inst, srv, res)
    if not ok:
        print("perf: some latency probes found no log lines (a release without "
              "ermine_perf logging, or keys did not arrive)", file=sys.stderr)
    inst.quit()
    inst.discard()


def latency_round(inst, srv, res):
    found = True

    def chrome(name, keys, frames=1, after="frame"):
        nonlocal found
        m = inst.mark()
        send_keys(inst, keys)
        time.sleep(0.4)
        lines = inst.log_lines(m)
        ks = key_times(lines)
        if not ks:
            found = False
            res.add(name, "ms", None)
            return lines, ks
        t = first_after(lines, ks[-1], after) if after != "frame" else ks[-1]
        f = first_after(lines, t, "frame") if t is not None else None
        res.add(name, "ms", f - ks[-1] if f is not None else None)
        return lines, ks

    def page(name, keys, kind, settle_s=0.4):
        nonlocal found
        page_events(inst)
        m = inst.mark()
        send_keys(inst, keys)
        time.sleep(settle_s)
        ks = key_times(inst.log_lines(m))
        ev = [e for e in page_events(inst) if e["kind"] == kind]
        if not ks or not ev:
            found = False
            res.add(name + " (event)", "ms", None)
            res.add(name + " (next frame)", "ms", None)
            return None
        res.add(name + " (event)", "ms", ev[0]["t"] - ks[-1])
        res.add(name + " (next frame)", "ms", ev[0]["raf"] - ks[-1] if "raf" in ev[0] else None)
        return ev

    key = "lat-%d" % time.time_ns()
    inst.run("open " + srv.url("/long?k=" + key))
    srv.wait(key)
    time.sleep(0.5)
    send_keys(inst, ["<Escape>"])
    # Command line: open, type, completion.
    chrome("key -> command line shown", [":"])
    m = inst.mark()
    send_keys(inst, list("open ex"), delay=150)
    time.sleep(0.5)
    lines = inst.log_lines(m)
    for k in key_times(lines):
        f = first_after(lines, k, "frame")
        res.add("typed character shown", "ms", f - k if f else None)
        c = first_after(lines, k, "completion")
        fc = first_after(lines, c, "frame") if c else None
        res.add("completion filtered and shown", "ms", fc - k if fc else None)
    for _, tg, msg in lines:
        mm = re.match(r"completion us=(\d+)", msg)
        if tg == "ermine_perf" and mm:
            res.add("completion rebuild (CPU)", "ms", int(mm.group(1)) / 1000)
    send_keys(inst, ["<Escape>"])
    time.sleep(0.3)
    # Scrolling.
    for keys, name in ((["j"], "j"), (["k"], "k"), (["<Ctrl-d>"], "<Ctrl-d>"), (["G"], "G"),
                       (["g", "g"], "gg")):
        page("scroll %s" % name, keys, "scroll")
    # An unbound key Chromium scrolls by itself: animated unless smooth scrolling is off.
    ev = page("scroll <Down> (Chromium)", ["<Down>"], "scroll", settle_s=0.8)
    res.add("scroll <Down> animation (first to last event)", "ms",
            ev[-1]["t"] - ev[0]["t"] if ev else None)
    # Caret mode: one move, then a held key (the keyboard's repeat, 30 ms apart).
    send_keys(inst, ["v"])
    time.sleep(0.5)
    for keys, name in ((["l"], "l"), (["j"], "j"), (["w"], "w"), (["k"], "k")):
        page("caret %s" % name, keys, "caret")
    page_events(inst)
    m = inst.mark()
    send_keys(inst, ["j"] * 20, delay=30)
    time.sleep(1.0)
    ks = key_times(inst.log_lines(m))
    ev = [e for e in page_events(inst) if e["kind"] == "caret"]
    res.add("caret j held, 20 keys: moves drawn", "", len(ev) if ks else None)
    res.add("caret j held: last key -> last move", "ms",
            ev[-1]["t"] - ks[-1] if ks and ev else None)
    send_keys(inst, ["<Escape>"])
    time.sleep(0.3)
    # Key handling time inside Ermine (synchronous, in on_pre_key_event).
    for _, tg, msg in inst.log_lines(0):
        mm = re.match(r"key done us=(\d+)", msg)
        if tg == "ermine_perf" and mm:
            res.add("key handled in Ermine (CPU)", "ms", int(mm.group(1)) / 1000)
    # Keyhint: shown after keyhint.delay; what counts is the frame after it.
    m = inst.mark()
    send_keys(inst, ["g"])
    time.sleep(1.0)
    lines = inst.log_lines(m)
    ks = key_times(lines)
    shown = first_after(lines, ks[-1], "keyhint shown", "ermine::shell::chrome") if ks else None
    f = first_after(lines, shown, "frame") if shown else None
    res.add("keyhint shown after its delay", "ms", f - shown if f else None)
    send_keys(inst, ["<Escape>"])
    time.sleep(0.3)
    # Hints on a 500-link page, then following one.
    key = "links-%d" % time.time_ns()
    inst.run("open " + srv.url("/links?k=%s&n=500" % key))
    srv.wait(key)
    time.sleep(0.5)
    page("hints shown (f, 500 links)", ["f"], "hints", settle_s=0.8)
    labels = inst.eval("[...document.querySelectorAll('[data-ermine-hint]')]"
                       ".filter(s => s.style.display != 'none').map(s => s.textContent)") or []
    if labels:
        label = labels[0]
        m = inst.mark()
        send_keys(inst, list(label))
        b = srv.wait("landed-%s-0" % key, timeout=10)
        ks = key_times(inst.log_lines(m))
        res.add("hint key -> navigation start", "ms",
                float(b["origin"]) - ks[-1] if b and ks else None)
    else:
        send_keys(inst, ["<Escape>"])
        res.add("hint key -> navigation start", "ms", None)
    time.sleep(0.5)
    # `o URL<Return>` to navigation start; the statusbar URL after Chromium reports it.
    key = "o-%d" % time.time_ns()
    url = srv.url("/p?k=" + key)
    send_keys(inst, ["o"], delay=100)
    time.sleep(0.3)
    inst.run("cmd-set-text :open " + url)
    m = inst.mark()
    send_keys(inst, ["<Return>"])
    b = srv.wait(key, timeout=10)
    time.sleep(0.5)
    lines = inst.log_lines(m)
    ks = key_times(lines)
    res.add("o URL <Return> -> navigation start", "ms",
            float(b["origin"]) - ks[-1] if b and ks else None)
    a = first_after(lines, ks[-1], "address") if ks else None
    f = first_after(lines, a, "frame") if a else None
    res.add("URL change -> statusbar frame", "ms", f - a if f else None)
    # Tab switching: J / K / tab-focus 1 to the new page's next frame.
    inst.run("tab-only")
    for i in range(2):
        key = "tab-%d-%d" % (i, time.time_ns())
        inst.run("open -t " + srv.url("/long?k=" + key))
        srv.wait(key)
    time.sleep(0.5)
    inst.run("tab-focus 1")
    time.sleep(0.5)
    for keys, name in ((["J"], "J"), (["K"], "K"),
                       ((["<Meta-3>"] if MAC else ["<Alt-3>"]), "tab-focus N")):
        tab_switch(inst, res, "tab switch %s" % name, keys)
    return found


def tab_switch(inst, res, name, keys):
    """Visibility events land in the newly shown page: drain every tab first."""
    tabs = inst.rpc.tabs()
    for t in tabs:
        try:
            inst.rpc.eval("__perf.ev.splice(0).length", id=t["id"])
        except Exception:
            pass
    m = inst.mark()
    send_keys(inst, keys)
    time.sleep(0.5)
    ks = key_times(inst.log_lines(m))
    cur = inst.rpc.current()
    ev = []
    try:
        ev = json.loads(inst.rpc.eval("JSON.stringify(__perf.ev.splice(0))", id=cur["id"]))
    except Exception:
        pass
    vis = [e for e in ev if e["kind"] == "vis" and e.get("s") == "visible"]
    if ks and vis:
        res.add(name + " (visible)", "ms", vis[0]["t"] - ks[-1])
        res.add(name + " (next frame)", "ms", vis[0].get("raf", vis[0]["t"]) - ks[-1])
    else:
        res.add(name + " (visible)", "ms", None)
        res.add(name + " (next frame)", "ms", None)


def section_pages(opts, srv, res):
    inst = Instance(opts)
    inst.start(srv.url("/p?k=pages0"))
    srv.wait("pages0", timeout=60)
    settle(3)
    for _ in range(opts.runs):
        for url in ("ermine://start", "ermine://keys", "ermine://bookmarks",
                    srv.url("/p?k=ref-%d" % time.time_ns())):
            m = inst.mark()
            t0 = time.time() * 1000
            inst.run("open " + url)
            time.sleep(1.5)
            lines = inst.log_lines(m)
            end = first_after(lines, t0, "loading is_loading=0")
            name = url if url.startswith("ermine://") else "local http page"
            res.add("open %s (to load end)" % name, "ms", end - t0 if end else None)
        # What a script waits for a trivial answer from the page (RPC + DevTools).
        for _ in range(5):
            t0 = time.time() * 1000
            inst.eval("1")
            res.add("RPC js.eval round trip", "ms", time.time() * 1000 - t0)
            time.sleep(0.05)
    inst.quit()
    inst.discard()


def section_models(opts, srv, res):
    configs = [
        ("process-per-site-instance",
         '"qt.chromium.process_model" = "process-per-site-instance"\n'),
        ("process-per-site", '"qt.chromium.process_model" = "process-per-site"\n'),
        ("low-end mode on", '"qt.chromium.process_model" = "process-per-site-instance"\n'
                            '"qt.chromium.low_end_device_mode" = "always"\n'),
        ("per-site + low-end", '"qt.chromium.process_model" = "process-per-site"\n'
                               '"qt.chromium.low_end_device_mode" = "always"\n'),
    ]
    for name, config in configs:
        # The reference for the isolation check: one plain tab (Chromium keeps a spare
        # renderer besides it).
        inst = Instance(opts, config=config)
        key = "plain-%d" % time.time_ns()
        inst.start(srv.url("/p?k=" + key))
        srv.wait(key, timeout=60)
        settle(4)
        res.add("%s: renderers, 1 tab" % name, "count",
                inst.memory().get("renderer", (0, 0))[0])
        inst.quit()
        inst.discard()
        for _ in range(max(1, opts.runs // 2)):
            # Isolation check first: one tab whose iframe is the other site.
            inst = Instance(opts, config=config)
            key = "iso-%d" % time.time_ns()
            inst.start(srv.url("/frame?k=%s&other=%s" % (key, srv.url("", "localhost"))))
            srv.wait(key, timeout=60)
            srv.wait("inner-" + key, timeout=10)
            settle(4)
            mem = inst.memory()
            res.add("%s: renderers, 1 tab + cross-site iframe" % name, "count",
                    mem.get("renderer", (0, 0))[0])
            for i in range(9):
                host = "localhost" if i % 2 else "127.0.0.1"
                k = "m-%d-%d" % (i, time.time_ns())
                inst.run("open -t " + srv.url("/p?k=" + k, host))
                srv.wait(k)
            settle(10)
            mem = inst.memory()
            res.add("%s: renderers, 10 tabs" % name, "count", mem.get("renderer", (0, 0))[0])
            res.add("%s: memory, 10 tabs" % name, "MiB", mem["total"][1])
            iso = [msg for _, tg, msg in inst.log_lines(0) if "site isolation:" in msg]
            if iso:
                print("perf: %s: %s" % (name, iso[-1]), file=sys.stderr)
            inst.quit()
            inst.discard()


SECTIONS = {"startup": section_startup, "session": section_session,
            "latency": section_latency, "pages": section_pages, "models": section_models}


def version_of(app):
    return subprocess.run([exe_of(app), "--version"], capture_output=True,
                          text=True).stdout.strip()


def load_avg():
    return os.getloadavg()[0] if hasattr(os, "getloadavg") else 0


def main_ab(opts, srv):
    """--ab: the sections for A (--app) then B, `--rounds` times; one round's medians are
    one sample, and the table shows the median of the rounds per bundle. Two runs of one
    bundle minutes apart differed by 2x, so a comparison with an old file proves little."""
    apps = [opts.app, os.path.abspath(opts.ab)]
    rounds = {app: [] for app in apps}
    loads = []
    order = []
    started = time.time()
    for r in range(opts.rounds):
        for app in apps:
            print("perf: round %d/%d, %s" % (r + 1, opts.rounds, app), file=sys.stderr)
            opts.app = app
            res = Results()
            for name in opts.only.split(","):
                SECTIONS[name](opts, srv, res)
            order += [n for n in res.order if n not in order]
            rounds[app].append(res.medians())
            loads.append(load_avg())

    def median_of(app, name):
        vals = [m[name] for m in rounds[app] if m.get(name) is not None]
        return statistics.median(vals) if vals else None

    a, b = apps
    print("A %s\nB %s" % (version_of(a), version_of(b)))
    print("%s %s, %d rounds of %d runs, %.0f s, load %s, adblock lists %s" % (
        platform.system(), platform.machine(), opts.rounds, opts.runs, time.time() - started,
        " ".join("%.1f" % x for x in loads), "yes" if opts.adblock_cache else "no"))
    head = "%-40s %9s %9s %7s" % ("metric (median of round medians)", "A", "B", "change")
    print(head + "\n" + "-" * len(head))
    medians = {app: {} for app in apps}
    for name in order:
        ma, mb = median_of(a, name), median_of(b, name)
        medians[a][name], medians[b][name] = ma, mb
        change = "%+.0f%%" % ((mb - ma) / ma * 100) if ma and mb is not None else "-"
        print("%-40s %9s %9s %7s" % (name, fmt(ma), fmt(mb), change))
    if opts.json:
        with open(opts.json, "w") as f:
            json.dump({"date": dt.date.today().isoformat(), "rounds": opts.rounds,
                       "runs": opts.runs, "loads": loads,
                       "system": "%s %s" % (platform.system(), platform.machine()),
                       "bundles": {app: {"version": version_of(app), "medians": medians[app],
                                         "rounds": rounds[app]} for app in apps}}, f, indent=1)


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    default_app = os.path.join(REPO, "bundle", "Ermine.app" if MAC else "")
    ap.add_argument("--app", default=default_app, help="bundle to measure (default bundle/)")
    ap.add_argument("--runs", type=int, default=5)
    ap.add_argument("--only", default=",".join(SECTIONS))
    ap.add_argument("--idle-secs", type=float, default=60)
    ap.add_argument("--adblock-cache", help="directory with adblock-cache.dat/blocked-hosts")
    ap.add_argument("--workdir", help="where the throwaway ERMINE_DIRs go (default: temp)")
    ap.add_argument("--chromium-args", default="",
                    help="extra Chromium switches for every instance (experiments)")
    ap.add_argument("--config", default="",
                    help="TOML added to every instance's config.toml (experiments), e.g. "
                    "'\"content.retention.forget_after\" = 30'")
    ap.add_argument("--keep", action="store_true", help="keep the profiles and their logs")
    ap.add_argument("--log", default="ermine=info,ermine_perf=debug,ermine::shell::chrome=debug",
                    help="RUST_LOG for the instances")
    ap.add_argument("--json", help="save the results here")
    ap.add_argument("--compare", help="a previous --json file to compare with")
    ap.add_argument("--ab", metavar="OTHER", help="also measure bundle OTHER, alternating "
                    "with --app (A B A B ...), and compare the medians of the round medians")
    ap.add_argument("--rounds", type=int, default=4, help="--ab rounds (default 4)")
    opts = ap.parse_args()
    opts.app = os.path.abspath(opts.app)
    # 2.0's store key: every throwaway profile would add a login Keychain item (a scratch
    # account per ERMINE_DIR). A throwaway keychain file (or a debug build's fixed key)
    # keeps the measurement out of the user's Keychain.
    if MAC and not (os.environ.get("ERMINE_TEST_KEYCHAIN") or os.environ.get("ERMINE_TEST_KEY")):
        sys.exit("perf: set ERMINE_TEST_KEYCHAIN to a throwaway keychain file (or ERMINE_TEST_KEY "
                 "for a debug build), so the store keys of the throwaway profiles stay out of "
                 "the login Keychain (docs/dev/TESTING.md)")
    if opts.workdir:
        os.makedirs(opts.workdir, exist_ok=True)
    srv = Server()
    if opts.ab:
        return main_ab(opts, srv)
    res = Results()
    started = time.time()
    for name in opts.only.split(","):
        print("perf: %s" % name, file=sys.stderr)
        SECTIONS[name](opts, srv, res)
    version = version_of(opts.app)
    load = load_avg()
    print("%s on %s %s, %d runs, %.0f s, load %.1f, adblock lists %s" % (
        version, platform.system(), platform.machine(), opts.runs, time.time() - started, load,
        "yes" if opts.adblock_cache else "no"))
    prev = None
    if opts.compare:
        with open(opts.compare) as f:
            prev = json.load(f)["medians"]
    print(res.table(prev))
    if opts.json:
        with open(opts.json, "w") as f:
            json.dump({"version": version, "date": dt.date.today().isoformat(),
                       "system": "%s %s" % (platform.system(), platform.machine()),
                       "runs": opts.runs, "medians": res.medians(),
                       "values": {n: v for n, (_, v) in res.rows.items()}}, f, indent=1)


if __name__ == "__main__":
    main()
