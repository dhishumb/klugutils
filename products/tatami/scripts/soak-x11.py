#!/usr/bin/env python3
"""Soak test of the X11 backend: a headless server (one monitor: Xvfb
cannot fake two), a
debug tatamid on tatami's default config, and a seeded stream of random
commands, key chords, windows opening, closing and dying. The windows are
ply terminals when ply is installed (its own daemon, in a scratch home, so
no real session is touched), else st. Every few
steps it checks that the daemon is the same live process, that it and
the X server agree on which windows exist and which are on screen, and
that the log holds no error. Touches nothing of the real session.

    scripts/soak-x11.py [seconds=120] [seed=random]

A failure prints the seed and the last actions; the same seed replays
the same choices.
"""

import json
import os
import random
import shutil
import signal
import subprocess
import sys
import tempfile
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SECONDS = int(sys.argv[1]) if len(sys.argv) > 1 else 120
SEED = int(sys.argv[2]) if len(sys.argv) > 2 else random.randrange(1 << 30)
W, H, MAX_WINDOWS = 2560, 1440, 9

subprocess.run(["cargo", "build", "-q", "-p", "tatamid", "-p", "tatami"], cwd=ROOT, check=True)
B = os.path.join(ROOT, "target", "debug")
T = os.path.join(B, "tatami")
TMP = tempfile.mkdtemp(prefix="tt-soak.", dir="/tmp")
os.mkdir(os.path.join(TMP, "cfg"))
CONFIG = os.path.join(TMP, "cfg", "config.toml")
LOG = os.path.join(TMP, "log")
open(CONFIG, "w").write('[info]\ncommand = "%s/scripts/sysinfo.sh"\n' % ROOT)
os.environ.update(
    DISPLAY=":95",
    TATAMI_SOCK=os.path.join(TMP, "sock"),
    TATAMI_STATE_DIR=os.path.join(TMP, "state"),
    TATAMI_CONFIG=CONFIG,
)
NULL = subprocess.DEVNULL
# What the terminals run: nothing, so the random keys land nowhere.
IDLE = os.path.join(TMP, "idle")
open(IDLE, "w").write("#!/bin/sh\nexec sleep 3600\n")
os.chmod(IDLE, 0o755)
PLY = shutil.which("ply")
PLY_HOME = os.path.join(TMP, "home")
PLY_ENV = dict(os.environ, HOME=PLY_HOME, XDG_RUNTIME_DIR=os.path.join(TMP, "run"), SHELL=IDLE)
os.mkdir(PLY_HOME)
os.mkdir(PLY_ENV["XDG_RUNTIME_DIR"], 0o700)
opened = 0
rng = random.Random(SEED)
history, terms = [], []


def sh(*argv, timeout=10):
    try:
        r = subprocess.run(argv, capture_output=True, text=True, timeout=timeout)
        return r.returncode, r.stdout
    except subprocess.TimeoutExpired:
        return 124, ""


def tatami(line):
    return sh(T, *line.split())


def key(*keys):
    sh("xdotool", "key", *keys)


xvfb = subprocess.Popen(["Xvfb", ":95", "-screen", "0", f"{W}x{H}x24"], stdout=NULL, stderr=NULL)
time.sleep(0.8)
daemon = subprocess.Popen([os.path.join(B, "tatamid")], stdout=open(LOG, "a"), stderr=subprocess.STDOUT)
for _ in range(50):
    if tatami("ping")[0] == 0:
        break
    time.sleep(0.1)


def spawn():
    global opened
    if len(terms) >= MAX_WINDOWS:
        return
    opened += 1
    if PLY:
        argv, env = [PLY, "-f", "attach", f"soak{opened}"], PLY_ENV
    else:
        argv, env = ["st", "-e", IDLE], None
    terms.append(subprocess.Popen(argv, env=env, stdout=NULL, stderr=NULL))
    for _ in range(40 if PLY else 3):  # ply takes a second or two to draw
        time.sleep(0.1)
        if len(json.loads(tatami("list-windows --all --json")[1] or "[]")) >= len(terms):
            break


def die():
    if terms:
        terms.pop(rng.randrange(len(terms))).kill()


def mode():
    key("alt+" + rng.choice("wmrs"))
    for _ in range(rng.randrange(4)):
        key(rng.choice(list("hjklnp123=-+bf") + ["H", "L"]))
    key("Escape")


def sheet(chord):
    key(chord)
    time.sleep(0.2)
    for _ in range(rng.randrange(3)):
        key(rng.choice(["j", "k", "Down", "Up", "slash", "a", "BackSpace"]))
    key("Escape")
    key("Escape")


def swap():
    tatami("hot-swap")
    time.sleep(1.5)


DIRS = ["left", "right", "up", "down"]
COMMANDS = (
    [f"focus {d}" for d in DIRS] * 3
    + [f"move {d}" for d in DIRS] * 2
    + [f"workspace {n}" for n in range(1, 6)] * 2
    + [f"move-node-to-workspace {n}" for n in range(1, 6)]
    + [f"resize {a} {s}100" for a in ("width", "height", "smart") for s in "+-"]
    + ["focus dfs-next", "focus dfs-prev", "swap dfs-next", "fullscreen", "flip"]
    + ["layout floating tiling", "layout tiles horizontal vertical"]
    + ["layout accordion horizontal vertical", "layout master horizontal", "layout master vertical"]
    + ["split vertical", "split horizontal", "balance-sizes", "flatten-workspace-tree"]
    + ["workspace-back-and-forth", "workspace next", "workspace prev", "focus-monitor next"]
    + ["move-node-to-monitor next --focus-follows-window", "move-workspace-to-monitor next"]
    + ["close", "reload-config", "info", "help"]
)
CHORDS = ["alt+h", "alt+l", "alt+j", "alt+k", "alt+n", "alt+p", "alt+Tab", "alt+f", "alt+t", "alt+e"]
CHORDS += ["alt+d", "alt+a", "alt+v", "alt+b", "alt+1", "alt+2", "alt+3", "alt+shift+1", "alt+shift+3"]
CHORDS += ["alt+shift+h", "alt+shift+l", "alt+Left", "alt+Down", "Escape", "Return", "x"]


def step():
    r = rng.random()
    if r < 0.12:
        history.append("spawn")
        spawn()
    elif r < 0.15:
        history.append("kill -9 a terminal")
        die()
    elif r < 0.20:
        history.append("a mode and some keys")
        mode()
    elif r < 0.24:
        chord = rng.choice(["alt+o", "alt+slash", "alt+i"])
        history.append(f"sheet {chord}")
        sheet(chord)
    elif r < 0.25:
        history.append("hot-swap")
        swap()
    elif r < 0.50:
        chord = rng.choice(CHORDS)
        history.append(f"key {chord}")
        key(chord)
    else:
        line = rng.choice(COMMANDS)
        history.append(line)
        tatami(line)


def viewable(handle):
    return "IsViewable" in sh("xwininfo", "-id", str(handle))[1]


def problems():
    if daemon.poll() is not None:
        return [f"tatamid exited with {daemon.returncode}"]
    out = []
    # Leave whatever a random key left open, then let things settle.
    key("Escape")
    tatami("normal")
    time.sleep(0.6)
    terms[:] = [t for t in terms if t.poll() is None]
    code, text = tatami("list-windows --all --json")
    if code != 0:
        return [f"list-windows failed ({code})"]
    windows = json.loads(text)
    if len(windows) != len(terms):
        time.sleep(1.0)  # a close or a death still on its way
        terms[:] = [t for t in terms if t.poll() is None]
        windows = json.loads(tatami("list-windows --all --json")[1])
    if len(windows) != len(terms):
        out.append(f"tatami lists {len(windows)} windows, {len(terms)} terminals are running")
    if sum(w["focused"] for w in windows) > 1:
        out.append("more than one window is focused")
    showing = {w["name"] for w in json.loads(tatami("list-workspaces --all --json")[1]) if w["visible"]}
    seen = set()
    for w in windows:
        shown = viewable(w["handle"])
        if shown:
            seen.add(w["workspace"])
        if shown and w["workspace"] not in showing:
            out.append(f"window {w['handle']} is on screen, but its workspace {w['workspace']} is not showing")
        if w["focused"] and not shown:
            out.append(f"the focused window {w['handle']} (ws {w['workspace']}) is not on screen")
        f = w["frame"]
        if shown and (f["w"] < 20 or f["h"] < 20 or f["x"] >= W or f["y"] >= H or f["x"] + f["w"] <= 0):
            out.append(f"window {w['handle']} shows at an unusable frame {f}")
    # (a fullscreen window may hide its neighbours, so one on screen is enough)
    for name in showing & {w["workspace"] for w in windows} - seen:
        out.append(f"workspace {name} is showing, but none of its windows is on screen")
    bad = [l for l in open(LOG, errors="replace") if "ERROR" in l or "panicked" in l]
    if bad:
        out.append("log: " + bad[-1].strip())
    return out


failed = []
steps = 0
deadline = time.time() + SECONDS
try:
    for _ in range(3):
        spawn()
    while time.time() < deadline and not failed:
        step()
        steps += 1
        time.sleep(0.03)
        if sh("xset", "q", timeout=3)[0] == 124:
            failed = ["the X server stopped answering"]
            break
        if steps % 15 == 0:
            failed = problems()
    failed = failed or problems()
finally:
    if failed and os.environ.get("KEEP"):  # leave the patient on the table
        print(f"kept: tatamid pid {daemon.pid}, DISPLAY=:95, TATAMI_SOCK={os.environ['TATAMI_SOCK']}")
        print("  " + " | ".join(failed) + f"\n  log: {LOG}")
        print("  last actions: " + " | ".join(history[-12:]), flush=True)
        os._exit(1)
    for t in terms:
        t.kill()
    tatami("quit")
    time.sleep(0.2)
    daemon.kill()
    xvfb.kill()
    # ply's daemon and its shells outlive the windows: end what runs in the scratch home.
    mark = f"HOME={PLY_HOME}".encode()
    for pid in filter(str.isdigit, os.listdir("/proc")):
        try:
            if mark in open(f"/proc/{pid}/environ", "rb").read().split(b"\0"):
                os.kill(int(pid), signal.SIGKILL)
        except OSError:
            pass

if failed:
    print(f"FAIL  seed {SEED}, after {steps} steps")
    for p in failed:
        print("  " + p)
    print("  last actions: " + " | ".join(history[-25:]))
    print(f"  log: {LOG}")
    sys.exit(1)
print(f"ok    {steps} random steps in {SECONDS}s, seed {SEED}")
