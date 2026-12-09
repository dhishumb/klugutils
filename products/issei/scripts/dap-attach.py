#!/usr/bin/env python3
"""Attach to a listening debugpy the way VS Code does, and prove a breakpoint.

Standard library only. For each --target it connects to the debug port,
speaks the Debug Adapter Protocol exactly as VS Code's Python debugger
does for an attach config with `connect` (initialize, attach with
`connect` / `pathMappings` / `justMyCode`, then on `initialized`:
setBreakpoints and configurationDone), makes one HTTP request to the
app, waits for the `stopped` event, reads the top frame's source path
and line, continues, and reads the HTTP response. Several targets run
at once, one thread each (VS Code's compound / multi-target case).

--second-client: after the first client of the first target is
attached, a second client connects to the same port and sends
`initialize`; what debugpy does with it is reported (debugpy serves
one client at a time).

Prints one JSON object on stdout:
  {"targets": [{"port", "attached", "stopped": {"reason", "path",
   "line"}, "response", "error"}], "second_client": {...}}
Exit 0 when every target stopped at the asked line and answered.

  dap-attach.py --file app.py --line 15 \
      --target PORT,CWD,URL [--target ...] [--remote-root .] \
      [--second-client [--second-at stopped|attached]] [--timeout 30]

Used by tests/dap_attach.rs; also by hand against `issei launch
<slug> --mode debug`. It never starts or stops anything but its own
sockets.
"""

import argparse
import json
import os
import socket
import sys
import threading
import time
import urllib.error
import urllib.request


class Dap:
    """One DAP connection: Content-Length framed JSON both ways."""

    def __init__(self, port, timeout):
        self.sock = socket.create_connection(("127.0.0.1", port), timeout=timeout)
        self.sock.settimeout(timeout)
        self.buf = b""
        self.seq = 0
        self.pending = []  # messages read while waiting for another

    def send(self, command, arguments=None):
        self.seq += 1
        msg = {"seq": self.seq, "type": "request", "command": command}
        if arguments is not None:
            msg["arguments"] = arguments
        body = json.dumps(msg).encode()
        self.sock.sendall(b"Content-Length: %d\r\n\r\n" % len(body) + body)
        return self.seq

    def _read_one(self):
        while b"\r\n\r\n" not in self.buf:
            chunk = self.sock.recv(65536)
            if not chunk:
                raise ConnectionError("the debug adapter closed the connection")
            self.buf += chunk
        head, rest = self.buf.split(b"\r\n\r\n", 1)
        length = 0
        for line in head.split(b"\r\n"):
            k, _, v = line.partition(b":")
            if k.strip().lower() == b"content-length":
                length = int(v.strip())
        while len(rest) < length:
            chunk = self.sock.recv(65536)
            if not chunk:
                raise ConnectionError("the debug adapter closed the connection")
            rest += chunk
        self.buf = rest[length:]
        return json.loads(rest[:length])

    def wait(self, pred, what, deadline):
        """The first message `pred` accepts (earlier ones are kept)."""
        for i, m in enumerate(self.pending):
            if pred(m):
                return self.pending.pop(i)
        while True:
            if time.monotonic() > deadline:
                raise TimeoutError(f"no {what}")
            m = self._read_one()
            if pred(m):
                return m
            self.pending.append(m)

    def response(self, seq, deadline):
        m = self.wait(
            lambda m: m.get("type") == "response" and m.get("request_seq") == seq,
            f"response to request {seq}",
            deadline,
        )
        if not m.get("success"):
            raise RuntimeError(f"{m.get('command')} failed: {m.get('message')}")
        return m

    def event(self, name, deadline):
        return self.wait(
            lambda m: m.get("type") == "event" and m.get("event") == name,
            f"{name} event",
            deadline,
        )

    def close(self):
        try:
            self.sock.close()
        except OSError:
            pass


def attach_args(port, cwd, remote_root):
    """What VS Code's Python debugger sends for a `connect` attach."""
    return {
        "name": f"attach {port}",
        "type": "debugpy",
        "request": "attach",
        "connect": {"host": "127.0.0.1", "port": port},
        "pathMappings": [{"localRoot": cwd, "remoteRoot": remote_root or cwd}],
        "justMyCode": True,
        "__sessionId": f"dap-attach-{port}",
    }


def run_target(port, cwd, url, src, line, remote_root, timeout, attached_evt, out, hold=None,
               hold_at="stopped"):
    """One attach session. `attached_evt` is set once it is attached.
    With `hold` (the second-client case) it is set at `hold_at` instead
    (`attached`: attached, the app running; `stopped`: stopped at the
    breakpoint), and the session waits there for `hold`."""
    out.update({"port": port, "attached": False})
    deadline = time.monotonic() + timeout
    dap = None
    try:
        dap = Dap(port, timeout)
        init = dap.send(
            "initialize",
            {
                "clientID": "vscode",
                "clientName": "Visual Studio Code",
                "adapterID": "debugpy",
                "pathFormat": "path",
                "linesStartAt1": True,
                "columnsStartAt1": True,
                "supportsVariableType": True,
                "supportsRunInTerminalRequest": False,
                "locale": "en",
            },
        )
        dap.response(init, deadline)
        attach = dap.send("attach", attach_args(port, cwd, remote_root))
        dap.event("initialized", deadline)
        bp = dap.send(
            "setBreakpoints",
            {"source": {"path": src}, "breakpoints": [{"line": line}], "lines": [line]},
        )
        r = dap.response(bp, deadline)
        out["breakpoints"] = [
            {"verified": b.get("verified"), "line": b.get("line")}
            for b in r.get("body", {}).get("breakpoints", [])
        ]
        done = dap.send("configurationDone")
        dap.response(done, deadline)
        dap.response(attach, deadline)
        out["attached"] = True
        if hold is None:
            attached_evt.set()
        elif hold_at == "attached":
            attached_evt.set()
            hold.wait(timeout)

        result = {}

        def fetch():
            # Under --debug-wait the app only starts once attached: its
            # port may open a moment after configurationDone.
            while True:
                try:
                    with urllib.request.urlopen(url, timeout=timeout) as resp:
                        result["status"] = resp.status
                        result["body"] = resp.read().decode()
                    return
                except urllib.error.URLError as e:
                    refused = isinstance(e.reason, ConnectionRefusedError)
                    if not refused or time.monotonic() > deadline:
                        result["error"] = repr(e)
                        return
                    time.sleep(0.1)
                except Exception as e:  # noqa: BLE001 - reported, not raised
                    result["error"] = repr(e)
                    return

        t = threading.Thread(target=fetch, daemon=True)
        t.start()
        stopped = dap.event("stopped", deadline)
        tid = stopped["body"].get("threadId")
        st = dap.send("stackTrace", {"threadId": tid, "startFrame": 0, "levels": 1})
        frame = dap.response(st, deadline)["body"]["stackFrames"][0]
        out["stopped"] = {
            "reason": stopped["body"].get("reason"),
            "path": frame.get("source", {}).get("path"),
            "line": frame.get("line"),
            "name": frame.get("name"),
        }
        if hold is not None and hold_at == "stopped":
            attached_evt.set()
            hold.wait(timeout)
        c = dap.send("continue", {"threadId": tid})
        dap.response(c, deadline)
        t.join(timeout)
        out["response"] = result
        # VS Code's Disconnect on an attach session: the app keeps running.
        d = dap.send("disconnect", {"restart": False, "terminateDebuggee": False})
        try:
            dap.response(d, deadline)
        except (ConnectionError, TimeoutError, OSError):
            pass
    except Exception as e:  # noqa: BLE001 - reported, not raised
        out["error"] = f"{type(e).__name__}: {e}"
        attached_evt.set()
    finally:
        if dap:
            dap.close()


def second_client(port, timeout, out):
    """Connect again while the first client is attached; say what happens."""
    deadline = time.monotonic() + timeout
    try:
        dap = Dap(port, timeout)
    except OSError as e:
        out["connect"] = f"refused: {e}"
        return
    out["connect"] = "accepted"
    try:
        seq = dap.send(
            "initialize",
            {"clientID": "vscode", "adapterID": "debugpy", "pathFormat": "path",
             "linesStartAt1": True, "columnsStartAt1": True},
        )
        m = dap.response(seq, deadline)
        out["initialize"] = "answered"
        out["capabilities"] = bool(m.get("body"))
        dap.send("attach", attach_args(port, "/", None))
        # Everything debugpy says to it for a few seconds (or until it
        # closes the connection): what a second editor would see.
        seen = []
        until = time.monotonic() + 5
        dap.sock.settimeout(1)
        while time.monotonic() < until:
            try:
                m = dap._read_one()
            except socket.timeout:
                continue
            except (ConnectionError, OSError) as e:
                seen.append(f"closed: {e}")
                break
            body = m.get("body") or {}
            seen.append({
                k: v for k, v in {
                    "type": m.get("type"),
                    "event": m.get("event"),
                    "command": m.get("command"),
                    "success": m.get("success"),
                    "message": m.get("message"),
                    "category": body.get("category"),
                    "output": (body.get("output") or "")[:200] or None,
                    "reason": body.get("reason"),
                }.items() if v is not None
            })
        out["after_attach"] = seen
    except (ConnectionError, TimeoutError, RuntimeError, OSError) as e:
        out["initialize"] = f"{type(e).__name__}: {e}"
    finally:
        dap.close()


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--file", required=True, help="the source file to break in")
    ap.add_argument("--line", type=int, required=True)
    ap.add_argument("--target", action="append", required=True, help="PORT,CWD,URL")
    ap.add_argument("--remote-root", default=None,
                    help="pathMappings remoteRoot (default: the cwd; Issei's launch.json says .)")
    ap.add_argument("--second-client", action="store_true")
    ap.add_argument("--second-at", choices=["stopped", "attached"], default="stopped",
                    help="when the second client comes: the first stopped at the breakpoint, "
                    "or only attached with the app running")
    ap.add_argument("--timeout", type=float, default=30.0)
    a = ap.parse_args()

    results, threads, events = [], [], []
    for spec in a.target:
        port, cwd, url = spec.split(",", 2)
        cwd = os.path.realpath(cwd)
        src = os.path.join(cwd, a.file) if not os.path.isabs(a.file) else a.file
        out, ev = {}, threading.Event()
        t = threading.Thread(
            target=run_target,
            args=(int(port), cwd, url, src, a.line, a.remote_root, a.timeout, ev, out),
        )
        results.append(out)
        events.append(ev)
        threads.append(t)

    second = {}
    if a.second_client:
        # The first client attaches and holds at the breakpoint; the
        # second connects while it is stopped there; then the first
        # continues (or finds its connection gone).
        hold = threading.Event()
        port, cwd, url = a.target[0].split(",", 2)
        cwd = os.path.realpath(cwd)
        src = os.path.join(cwd, a.file) if not os.path.isabs(a.file) else a.file
        threads[0] = threading.Thread(
            target=run_target,
            args=(int(port), cwd, url, src, a.line, a.remote_root, a.timeout, events[0],
                  results[0], hold, a.second_at),
        )
        threads[0].start()
        events[0].wait(a.timeout)
        second_client(int(port), min(a.timeout, 10.0), second)
        hold.set()
        for t in threads[1:]:
            t.start()
    else:
        for t in threads:
            t.start()
    for t in threads:
        t.join(a.timeout * 2)

    report = {"targets": results}
    if a.second_client:
        report["second_client"] = second
    print(json.dumps(report))
    ok = all(
        r.get("stopped", {}).get("line") == a.line
        and r.get("response", {}).get("status") == 200
        for r in results
    )
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
