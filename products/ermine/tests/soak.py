#!/usr/bin/env python3
"""Soak: an Ermine with idle tabs, checked now and then for a fresh page load and an
answer from JavaScript, for as long as asked (3.13.0; the stall a user saw came after
days of idle tabs).

    python3 -I tests/soak.py [--bundle PATH] [--minutes 15] [--tabs 8] [--every 60]

Same isolation as tests/stall.py (scratch ERMINE_DIR under target/, scratch store key,
mock keychain, no window on screen, tools/testpages/serve.py on 127.0.0.1, `:quit` at
the end and no process of the scratch dir left). Every `--every` seconds a new tab opens
`/land/soak-N`, which must load within 10 s, `eval` must answer within 20 s, and the tab
closes again. One line per round (load and eval times); at the end the watch's lines in
the log (stalls, stranded pumps) and the main process's CPU time.
"""
import argparse
import json
import os
import secrets
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import stall  # noqa: E402  (the harness: Server, Ermine, gone)


def cpu_seconds(pid):
    out = subprocess.run(["ps", "-o", "time=", "-p", str(pid)], capture_output=True,
                         text=True).stdout.strip()
    if not out:
        return None
    parts = out.replace("-", ":").split(":")
    secs = 0.0
    for p in parts:
        secs = secs * 60 + float(p)
    return secs


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--bundle", default=os.path.join(stall.ROOT, "bundle/Ermine.app"))
    ap.add_argument("--minutes", type=float, default=15)
    ap.add_argument("--tabs", type=int, default=8)
    ap.add_argument("--every", type=float, default=60)
    a = ap.parse_args()
    server = stall.Server()
    d = tempfile.mkdtemp(prefix="soak-", dir=os.path.join(stall.ROOT, "target"))
    e = stall.Ermine(a.bundle, d, secrets.token_hex(32), args=[server.url("/land/idle-0")])
    failures = 0
    rounds = 0
    try:
        if e.wait_ready() is None:
            print("FAIL soak: Ermine did not answer RPC")
            return 1
        for i in range(1, a.tabs):
            e.call("tab.open", {"url": server.url(f"/land/idle-{i}"), "background": True})
        time.sleep(5)
        cpu0, t_start = cpu_seconds(e.proc.pid), time.time()
        end = t_start + a.minutes * 60
        print(f"soak: {a.tabs} idle tabs, a check every {a.every:.0f} s for {a.minutes:.0f} min",
              flush=True)
        while time.time() < end:
            time.sleep(max(0.0, min(a.every, end - time.time())))
            if time.time() >= end:
                break
            rounds += 1
            title = f"landed /land/soak-{rounds}"
            t0 = time.time()
            tab, err = e.call("tab.open", {"url": server.url(f"/land/soak-{rounds}")}, wait=10)
            loaded = tab is not None and e.wait_title(title, 10)
            t_load = time.time() - t0
            t0 = time.time()
            code, out, err2 = e.cli_run("--timeout", "20", "eval", "document.title", timeout=40)
            t_eval = time.time() - t0
            ok = loaded and code == 0 and out == title
            if tab is not None:
                e.call("tab.close", {"id": tab["id"]}, wait=10)
            failures += 0 if ok else 1
            stamp = time.strftime("%H:%M:%S")
            print(f"{stamp} round {rounds}: {'PASS' if ok else 'FAIL'} load {t_load:.2f} s, "
                  f"eval {t_eval:.2f} s{'' if ok else f' ({err or err2 or out!r})'}", flush=True)
        cpu1 = cpu_seconds(e.proc.pid)
        if cpu0 is not None and cpu1 is not None:
            span = time.time() - t_start
            print(f"main process CPU: {cpu1 - cpu0:.1f} s over {span / 60:.1f} min "
                  f"({100 * (cpu1 - cpu0) / span:.2f}% incl. the checks)")
        lines = [l for l in e.log_text().splitlines() if "pump watch:" in l or "main thread:" in l]
        print(f"watch lines in the log: {len(lines)}")
        for l in lines[:20]:
            print("  " + l[:300])
        if not e.quit():
            print("FAIL soak: :quit did not end the process")
            failures += 1
    finally:
        if e.proc.poll() is None:
            e.kill_all()
        if not stall.gone(d):
            print("FAIL soak: processes of the scratch dir are left")
            failures += 1
        server.stop()
    print(f"soak: {rounds} rounds, {failures} failed")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
