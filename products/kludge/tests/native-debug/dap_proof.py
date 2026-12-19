#!/usr/bin/env python3
"""Mixed Python + native debugging of one process: debugpy and lldb-dap at once.

A stdlib-only DAP client. Run it inside the container that
run-in-container.sh starts, never on a host: it attaches lldb to a pid.

  python3 dap_proof.py --root /work --pid-from-debugpy --port 5678 \
      --lldb-dap /usr/bin/lldb-dap-19 --app-log /work/app-early.log

Steps (each line of the transcript is PASS / FAIL / INFO):
  A  debugpy: initialize, attach {justMyCode: false}, configurationDone;
     the debuggee's pid from the `process` event (systemProcessId).
  B  lldb-dap (a child over stdio): initialize, attach {pid}, a source
     breakpoint on lib.rs's `// BREAK-RUST` line (verified now, or pending
     until the extension's .so loads), configurationDone.
  C  lldb-dap stops on it: stackTrace / scopes / variables; k, factor,
     total read and checked (5, 10, 60).
  E  while lldb holds the process stopped: debugpy `threads` sent, waited
     on for --frozen-timeout s; then lldb's breakpoint cleared and the
     process continued, and the time debugpy's answer arrives measured.
  D  debugpy: a breakpoint on main.py's `# BREAK-PY` line, the stop, its
     locals (total = 60).
  F  lldb-dap disconnect {terminateDebuggee: false} first, then debugpy
     continue + disconnect; the app must still be alive, untraced
     (TracerPid 0) and still printing ticks.
Exit 0 when every PASS-or-FAIL check passed.
"""

import argparse
import json
import os
import socket
import subprocess
import sys
import threading
import time

T0 = time.monotonic()
FAILS = []
TRACE = None


def now():
    return time.monotonic() - T0


def say(kind, step, text):
    line = f"[{now():6.2f}s] {kind:<4} {step}: {text}"
    print(line, flush=True)
    if kind == "FAIL":
        FAILS.append(line)


def check(ok, step, text):
    say("PASS" if ok else "FAIL", step, text)
    return ok


class Dap:
    """One DAP connection: Content-Length framed JSON over a byte stream."""

    def __init__(self, name, rfile, write, closer):
        self.name = name
        self.rfile = rfile
        self._write = write
        self._closer = closer
        self.seq = 0
        self.cond = threading.Condition()
        self.responses = {}
        self.events = []
        self.eof = False
        self.lock = threading.Lock()
        threading.Thread(
            target=self._read_loop, name=f"{name}-reader", daemon=True
        ).start()

    @classmethod
    def tcp(cls, name, host, port, timeout=20.0):
        deadline = time.monotonic() + timeout
        while True:
            try:
                sock = socket.create_connection((host, port), timeout=2)
                break
            except OSError:
                if time.monotonic() > deadline:
                    raise
                time.sleep(0.2)
        sock.settimeout(None)
        return cls(name, sock.makefile("rb"), sock.sendall, sock.close)

    @classmethod
    def stdio(cls, name, argv, stderr_path):
        err = open(stderr_path, "wb")
        proc = subprocess.Popen(
            argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=err
        )

        def write(data):
            proc.stdin.write(data)
            proc.stdin.flush()

        dap = cls(name, proc.stdout, write, lambda: None)
        dap.proc = proc
        return dap

    def _trace(self, direction, msg):
        if TRACE:
            TRACE.write(f"{now():8.3f} {self.name} {direction} {json.dumps(msg)}\n")
            TRACE.flush()

    def _read_loop(self):
        try:
            while True:
                length = None
                while True:
                    line = self.rfile.readline()
                    if not line:
                        raise EOFError
                    line = line.strip()
                    if not line:
                        break
                    key, _, value = line.decode("ascii", "replace").partition(":")
                    if key.lower() == "content-length":
                        length = int(value.strip())
                body = self.rfile.read(length)
                msg = json.loads(body)
                msg["_t"] = now()
                self._trace("<-", msg)
                with self.cond:
                    if msg.get("type") == "response":
                        self.responses[msg["request_seq"]] = msg
                    elif msg.get("type") == "event":
                        self.events.append(msg)
                    else:
                        self.events.append(
                            {
                                "type": "event",
                                "event": "_reverse_request",
                                "body": msg,
                                "_t": msg["_t"],
                            }
                        )
                    self.cond.notify_all()
        except (EOFError, OSError, ValueError):
            with self.cond:
                self.eof = True
                self.cond.notify_all()

    def send(self, command, arguments=None):
        with self.lock:
            self.seq += 1
            msg = {"seq": self.seq, "type": "request", "command": command}
            if arguments is not None:
                msg["arguments"] = arguments
            self._trace("->", msg)
            body = json.dumps(msg).encode()
            self._write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
            return self.seq

    def wait_response(self, seq, timeout):
        deadline = time.monotonic() + timeout
        with self.cond:
            while seq not in self.responses:
                left = deadline - time.monotonic()
                if left <= 0 or self.eof:
                    return None
                self.cond.wait(left)
            return self.responses[seq]

    def request(self, command, arguments=None, timeout=15.0):
        seq = self.send(command, arguments)
        resp = self.wait_response(seq, timeout)
        if resp is None:
            raise TimeoutError(f"{self.name}: no response to {command} in {timeout}s")
        return resp

    def mark(self):
        with self.cond:
            return len(self.events)

    def wait_event(self, name, timeout, after=0, pred=None):
        deadline = time.monotonic() + timeout
        with self.cond:
            i = after
            while True:
                while i < len(self.events):
                    ev = self.events[i]
                    i += 1
                    if ev.get("event") == name and (pred is None or pred(ev)):
                        return ev
                left = deadline - time.monotonic()
                if left <= 0 or self.eof:
                    return None
                self.cond.wait(left)

    def events_named(self, name, after=0):
        with self.cond:
            return [e for e in self.events[after:] if e.get("event") == name]

    def close(self):
        try:
            self._closer()
        except OSError:
            pass


def marker_line(path, marker):
    with open(path) as f:
        for n, line in enumerate(f, 1):
            if marker in line:
                return n
    raise SystemExit(f"no {marker} in {path}")


def locals_of(dap, thread_id, step):
    st = dap.request(
        "stackTrace", {"threadId": thread_id, "startFrame": 0, "levels": 6}
    )
    frames = st.get("body", {}).get("stackFrames", [])
    for f in frames[:4]:
        src = (
            (f.get("source") or {}).get("path")
            or (f.get("source") or {}).get("name")
            or "?"
        )
        say("INFO", step, f"frame {f.get('name')}  {src}:{f.get('line')}")
    if not frames:
        return None, {}
    top = frames[0]
    sc = dap.request("scopes", {"frameId": top["id"]})
    scopes = sc.get("body", {}).get("scopes", [])
    say("INFO", step, "scopes: " + ", ".join(s.get("name", "?") for s in scopes))
    loc = next(
        (s for s in scopes if "local" in s.get("name", "").lower()),
        scopes[0] if scopes else None,
    )
    values = {}
    if loc:
        vr = dap.request("variables", {"variablesReference": loc["variablesReference"]})
        for v in vr.get("body", {}).get("variables", []):
            values[v.get("name")] = v.get("value")
            ref = v.get("variablesReference") or 0
            if ref and v.get("name") == "xs":
                kids = (
                    dap.request("variables", {"variablesReference": ref})
                    .get("body", {})
                    .get("variables", [])
                )
                say(
                    "INFO",
                    step,
                    "xs expanded: "
                    + ", ".join(f"{k.get('name')}={k.get('value')}" for k in kids[:8]),
                )
    return top, values


def proc_status(pid):
    try:
        with open(f"/proc/{pid}/status") as f:
            return dict(
                line.rstrip("\n").split(":\t", 1) for line in f if ":\t" in line
            )
    except OSError:
        return None


def ticks(path):
    try:
        with open(path, errors="replace") as f:
            return [line for line in f if line.startswith("tick ")]
    except OSError:
        return []


def main():
    global TRACE
    ap = argparse.ArgumentParser()
    ap.add_argument("--root", required=True, help="folder holding app/ and nativedemo/")
    ap.add_argument("--host", default="127.0.0.1")
    ap.add_argument("--port", type=int, default=5678)
    ap.add_argument(
        "--lldb-dap", required=True, help="the lldb-dap (or lldb-vscode) binary"
    )
    ap.add_argument("--app-log", required=True, help="the app's stdout file")
    ap.add_argument("--label", default="run")
    ap.add_argument("--frozen-timeout", type=float, default=3.0)
    ap.add_argument("--stop-timeout", type=float, default=60.0)
    ap.add_argument("--trace", help="write every DAP message here")
    ap.add_argument(
        "--rust-etc",
        help="$(rustc --print sysroot)/lib/rustlib/etc: load its LLDB formatters",
    )
    args = ap.parse_args()
    if args.trace:
        TRACE = open(args.trace, "w")

    rs_path = os.path.join(args.root, "nativedemo", "src", "lib.rs")
    py_path = os.path.join(args.root, "app", "main.py")
    rs_line = marker_line(rs_path, "// BREAK-RUST")
    py_line = marker_line(py_path, "# BREAK-PY")
    say(
        "INFO",
        "setup",
        f"[{args.label}] rust break {rs_path}:{rs_line}, python break {py_path}:{py_line}",
    )

    # ---- A: debugpy -------------------------------------------------------
    py = Dap.tcp("debugpy", args.host, args.port)
    r = py.request(
        "initialize",
        {
            "clientID": "kludge-native-proof",
            "adapterID": "debugpy",
            "pathFormat": "path",
            "linesStartAt1": True,
            "columnsStartAt1": True,
        },
    )
    check(r.get("success"), "A debugpy", "initialize answered")
    attach_seq = py.send("attach", {"justMyCode": False, "name": "app"})
    check(
        py.wait_event("initialized", 20) is not None, "A debugpy", "initialized event"
    )
    py.request("setExceptionBreakpoints", {"filters": []})
    r = py.request("configurationDone")
    check(r.get("success"), "A debugpy", "configurationDone")
    r = py.wait_response(attach_seq, 20)
    check(r is not None and r.get("success"), "A debugpy", "attach answered")
    pe = py.wait_event("process", 20)
    pid = (pe or {}).get("body", {}).get("systemProcessId")
    if not check(
        isinstance(pid, int), "A debugpy", f"process event systemProcessId = {pid}"
    ):
        return finish()
    st = proc_status(pid) or {}
    say(
        "INFO",
        "A debugpy",
        f"pid {pid} is {st.get('Name')!r}, TracerPid {st.get('TracerPid')}",
    )

    # ---- B: lldb-dap ------------------------------------------------------
    trace_dir = os.path.dirname(args.trace) if args.trace else "/tmp"
    ll = Dap.stdio(
        "lldb-dap",
        [args.lldb_dap],
        os.path.join(trace_dir, f"lldb-dap-{args.label}.stderr"),
    )
    r = ll.request(
        "initialize",
        {
            "clientID": "kludge-native-proof",
            "adapterID": "lldb-dap",
            "pathFormat": "path",
            "linesStartAt1": True,
            "columnsStartAt1": True,
        },
    )
    check(r.get("success"), "B lldb-dap", "initialize answered")
    t_attach = now()
    attach_args = {"pid": pid}
    if args.rust_etc:
        # rustc's own LLDB formatters, exactly what rust-lldb loads (Vec,
        # String...); lldb_lookup.py registers them in __lldb_init_module.
        attach_args["initCommands"] = [
            f'command script import "{args.rust_etc}/lldb_lookup.py"'
        ]
        say(
            "INFO",
            "B lldb-dap",
            f"initCommands load rustc's formatters from {args.rust_etc}",
        )
    attach_seq = ll.send("attach", attach_args)
    ev = ll.wait_event("initialized", 60)
    check(
        ev is not None,
        "B lldb-dap",
        f"initialized event ({now() - t_attach:.2f}s after attach was sent)",
    )
    bp_mark = ll.mark()
    r = ll.request(
        "setBreakpoints",
        {
            "source": {"path": rs_path, "name": "lib.rs"},
            "breakpoints": [{"line": rs_line}],
        },
        timeout=30,
    )
    bps = r.get("body", {}).get("breakpoints", [])
    first = bps[0] if bps else {}
    rs_bp_id = first.get("id")
    check(r.get("success") and bps, "B lldb-dap", "setBreakpoints answered")
    say(
        "INFO",
        "B lldb-dap",
        f"lib.rs:{rs_line} at first: verified={first.get('verified')} "
        f"line={first.get('line')} message={first.get('message')!r} id={rs_bp_id}",
    )
    r = ll.request("configurationDone", timeout=30)
    check(r.get("success"), "B lldb-dap", "configurationDone")
    r = ll.wait_response(attach_seq, 60)
    check(
        r is not None and r.get("success"),
        "B lldb-dap",
        f"attach to pid {pid} answered ({now() - t_attach:.2f}s)"
        + ("" if r is None or r.get("success") else f": {r.get('message')}"),
    )
    st = proc_status(pid) or {}
    say("INFO", "B lldb-dap", f"pid {pid} TracerPid now {st.get('TracerPid')}")
    if args.rust_etc:
        for e in ll.events_named("output"):
            text = e.get("body", {}).get("output", "").strip()
            if text and ("rror" in text or "lldb_lookup" in text):
                say("INFO", "B lldb-dap", f"console: {text[:300]}")

    # ---- C: the Rust stop -------------------------------------------------
    after = ll.mark()
    stop = None
    deadline = time.monotonic() + args.stop_timeout
    while time.monotonic() < deadline:
        ev = ll.wait_event("stopped", deadline - time.monotonic(), after=after)
        if ev is None:
            break
        after = ll.events.index(ev) + 1
        reason = ev.get("body", {}).get("reason")
        if reason == "breakpoint":
            stop = ev
            break
        say(
            "INFO",
            "C rust",
            f"stopped with reason {reason!r} ({ev.get('body', {}).get('description')!r}); continuing",
        )
        ll.request("continue", {"threadId": ev.get("body", {}).get("threadId", 0)})
    changed = [
        e
        for e in ll.events_named("breakpoint", bp_mark)
        if e.get("body", {}).get("breakpoint", {}).get("id") == rs_bp_id
    ]
    for e in changed:
        b = e["body"]["breakpoint"]
        say(
            "INFO",
            "B lldb-dap",
            f"breakpoint event at {e['_t']:.2f}s: reason={e['body'].get('reason')} "
            f"verified={b.get('verified')} line={b.get('line')}",
        )
    if first.get("verified"):
        say(
            "INFO",
            "B lldb-dap",
            "the .rs breakpoint was verified at once (the .so was already loaded)",
        )
    elif any(e["body"]["breakpoint"].get("verified") for e in changed):
        say(
            "INFO",
            "B lldb-dap",
            "the .rs breakpoint was pending, then resolved by a breakpoint event",
        )
    else:
        say(
            "INFO",
            "B lldb-dap",
            "the .rs breakpoint was pending and no event marked it verified",
        )
    if not check(
        stop is not None, "C rust", "lldb-dap stopped on the lib.rs breakpoint"
    ):
        return finish(py, ll)
    rust_tid = stop["body"].get("threadId")
    say(
        "INFO",
        "C rust",
        f"stopped event: {json.dumps({k: v for k, v in stop['body'].items()})}",
    )
    top, values = locals_of(ll, rust_tid, "C rust")
    check(
        top is not None and top.get("line") == rs_line,
        "C rust",
        f"top frame line {top and top.get('line')} == {rs_line}",
    )
    say("INFO", "C rust", "locals: " + ", ".join(f"{k}={v}" for k, v in values.items()))
    for name, want in (("k", "5"), ("factor", "10"), ("total", "60")):
        check(
            values.get(name) == want,
            "C rust",
            f"{name} = {values.get(name)!r} (want {want})",
        )

    # ---- E: debugpy while lldb holds the process stopped ------------------
    t_sent = now()
    frozen_seq = py.send("threads")
    resp = py.wait_response(frozen_seq, args.frozen_timeout)
    if resp is None:
        say(
            "INFO",
            "E frozen",
            f"debugpy `threads` sent while lldb holds the process: NO answer in {args.frozen_timeout:.0f}s",
        )
    else:
        say(
            "INFO",
            "E frozen",
            f"debugpy `threads` answered in {resp['_t'] - t_sent:.2f}s while lldb held the "
            f"process: success={resp.get('success')} {resp.get('message') or ''}",
        )
    still = proc_status(pid) or {}
    say("INFO", "E frozen", f"debuggee state while stopped: {still.get('State')}")
    r = ll.request(
        "setBreakpoints",
        {"source": {"path": rs_path, "name": "lib.rs"}, "breakpoints": []},
    )
    check(r.get("success"), "E frozen", "lldb breakpoint cleared")
    t_cont = now()
    r = ll.request("continue", {"threadId": rust_tid})
    check(r.get("success"), "E frozen", "lldb continue")
    if resp is None:
        resp = py.wait_response(frozen_seq, 20)
        if check(
            resp is not None,
            "E frozen",
            "debugpy answered the held `threads` after lldb continued",
        ):
            n = len(resp.get("body", {}).get("threads", []))
            say(
                "INFO",
                "E frozen",
                f"answer {resp['_t'] - t_cont:.2f}s after continue, "
                f"{resp['_t'] - t_sent:.2f}s after it was sent; {n} threads; success={resp.get('success')}",
            )

    # ---- D: the Python stop -----------------------------------------------
    after = py.mark()
    r = py.request(
        "setBreakpoints",
        {"source": {"path": py_path}, "breakpoints": [{"line": py_line}]},
    )
    pb = (r.get("body", {}).get("breakpoints") or [{}])[0]
    check(
        r.get("success"),
        "D python",
        f"setBreakpoints main.py:{py_line} verified={pb.get('verified')}",
    )
    ev = py.wait_event(
        "stopped",
        20,
        after=after,
        pred=lambda e: e.get("body", {}).get("reason") == "breakpoint",
    )
    if check(ev is not None, "D python", "debugpy stopped on the main.py breakpoint"):
        py_tid = ev["body"]["threadId"]
        top, values = locals_of(py, py_tid, "D python")
        check(
            top is not None and top.get("line") == py_line,
            "D python",
            f"top frame line {top and top.get('line')} == {py_line}",
        )
        say(
            "INFO",
            "D python",
            "locals: "
            + ", ".join(
                f"{k}={v}" for k, v in values.items() if not k.startswith("special")
            ),
        )
        check(
            values.get("total") == "60",
            "D python",
            f"total = {values.get('total')!r} (want '60')",
        )
        t = now()
        r = ll.request("threads", timeout=5)
        say(
            "INFO",
            "D python",
            f"lldb-dap `threads` while debugpy holds the main thread: answered in {now() - t:.2f}s, "
            f"{len(r.get('body', {}).get('threads', []))} threads",
        )
    else:
        py_tid = None

    # ---- F: detach lldb first, then debugpy -------------------------------
    t = now()
    r = ll.request("disconnect", {"terminateDebuggee": False}, timeout=20)
    check(
        r.get("success"),
        "F detach",
        f"lldb-dap disconnect (terminateDebuggee false) in {now() - t:.2f}s",
    )
    try:
        ll.proc.wait(10)
        say("INFO", "F detach", f"lldb-dap exited with {ll.proc.returncode}")
    except subprocess.TimeoutExpired:
        say(
            "INFO",
            "F detach",
            "lldb-dap still running 10s after disconnect; terminating it",
        )
        ll.proc.terminate()
    st = proc_status(pid)
    check(
        st is not None and st.get("TracerPid") == "0",
        "F detach",
        f"app alive and untraced after lldb detach (TracerPid {st and st.get('TracerPid')})",
    )
    py.request("setBreakpoints", {"source": {"path": py_path}, "breakpoints": []})
    if py_tid is not None:
        py.request("continue", {"threadId": py_tid})
    r = py.request("disconnect", {"terminateDebuggee": False}, timeout=20)
    check(r.get("success"), "F detach", "debugpy disconnect (terminateDebuggee false)")
    py.close()
    before = len(ticks(args.app_log))
    time.sleep(3.5)
    after_ticks = ticks(args.app_log)
    alive = proc_status(pid) is not None
    check(alive, "F detach", f"app pid {pid} still alive")
    check(
        len(after_ticks) > before,
        "F detach",
        f"app still printing: {len(after_ticks) - before} new ticks in 3.5s, last {after_ticks[-1].strip() if after_ticks else None!r}",
    )
    return finish()


def finish(*daps):
    for d in daps:
        proc = getattr(d, "proc", None)
        if proc and proc.poll() is None:
            proc.terminate()
        d.close()
    print(flush=True)
    if FAILS:
        print(f"RESULT: FAIL ({len(FAILS)} failed)")
        for f in FAILS:
            print("  " + f)
        return 1
    print("RESULT: PASS")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (TimeoutError, OSError) as e:
        say("FAIL", "abort", str(e))
        sys.exit(finish())
