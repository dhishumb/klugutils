"""earwig's Python agent (standard library only, Python 3.8+).

Started by earwig's sitecustomize when EARWIG_AGENT_SOCK names earwig's
socket. It connects once, says hello, and then waits for requests on one
daemon thread that is blocked in recv: idle, it costs nothing. On request
it samples every thread's Python stack (sys._current_frames) for a while,
or takes a tracemalloc snapshot. If earwig is not there, or goes away, it
does nothing at all.

Protocol: newline-delimited JSON both ways (see earwig_core::inproc::agent).
"""

import gc
import json
import os
import socket
import sys
import threading
import time

PROTOCOL = 1
_lock = threading.Lock()
_state = {"sock": None, "thread": None, "prev_heap": None, "heap_since": None}

# The standard library's directories, to tell its frames from the app's.
try:
    import sysconfig

    _STDLIB = tuple(
        os.path.normcase(os.path.realpath(p)) + os.sep
        for p in {sysconfig.get_paths().get("stdlib"), sysconfig.get_paths().get("platstdlib")}
        if p
    )
except Exception:  # pragma: no cover
    _STDLIB = ()

_ROOT = os.environ.get("EARWIG_PROJECT_ROOT") or ""
_ROOT = os.path.normcase(os.path.realpath(_ROOT)) + os.sep if _ROOT else ""
_AGENT_FILES = (os.path.normcase(os.path.realpath(__file__)),)
_origins = {}


def _origin(filename):
    """app, library, stdlib or runtime."""
    o = _origins.get(filename)
    if o is not None:
        return o
    if not filename or filename.startswith("<"):
        o = "runtime"
    else:
        try:
            f = os.path.normcase(os.path.realpath(filename))
        except Exception:
            f = filename
        if os.sep + "site-packages" + os.sep in f or os.sep + "dist-packages" + os.sep in f:
            o = "library"
        elif _STDLIB and f.startswith(_STDLIB):
            o = "stdlib"
        elif f in _AGENT_FILES:
            o = "runtime"
        else:
            o = "app"
    if len(_origins) < 50000:
        _origins[filename] = o
    return o


def _short(filename, origin):
    """A readable path: relative to the project, site-packages or stdlib."""
    if not filename or filename.startswith("<"):
        return filename or "?"
    try:
        f = os.path.realpath(filename)
    except Exception:
        return filename
    nf = os.path.normcase(f)
    if origin == "app" and _ROOT and nf.startswith(_ROOT):
        return f[len(_ROOT):]
    for marker in (os.sep + "site-packages" + os.sep, os.sep + "dist-packages" + os.sep):
        i = f.find(marker)
        if i >= 0:
            return f[i + len(marker):]
    for s in _STDLIB:
        if nf.startswith(s):
            return f[len(s):]
    return f


def _send(obj):
    s = _state["sock"]
    if s is None:
        return False
    data = (json.dumps(obj, separators=(",", ":")) + "\n").encode("utf-8", "replace")
    try:
        with _lock:
            s.sendall(data)
        return True
    except Exception:
        _drop()
        return False


def _drop():
    s = _state["sock"]
    _state["sock"] = None
    _state["prev_heap"] = None
    if s is not None:
        try:
            s.close()
        except Exception:
            pass


def _hello():
    return {
        "t": "hello",
        "v": PROTOCOL,
        "pid": os.getpid(),
        "ppid": os.getppid(),
        "python": "%d.%d.%d" % sys.version_info[:3],
        "implementation": sys.implementation.name,
        "executable": sys.executable,
        "argv": list(getattr(sys, "orig_argv", None) or sys.argv or []),
        "cwd": os.getcwd(),
        "prefix": sys.prefix,
        "base_prefix": getattr(sys, "base_prefix", sys.prefix),
        "interposer": bool(os.environ.get("EARWIG_IP_DYLIB"))
        and os.environ.get("EARWIG_IP_DYLIB") in os.environ.get("DYLD_INSERT_LIBRARIES", "").split(":"),
    }


# ---- profiling ----------------------------------------------------------


def _profile(req):
    interval = max(0.001, float(req.get("interval_ms", 5)) / 1000.0)
    seconds = min(600.0, max(0.05, float(req.get("seconds", 3))))
    me = threading.get_ident()
    codes = {}  # code -> index
    frames = []  # [qualname, module, file, firstline, origin, hotline]
    lines = []  # per index: {line: samples}
    stacks = {}  # (thread id, tuple of indexes) -> samples
    modname = {}
    # With "times": when each round was taken and which stacks it saw, so
    # earwig can cut one call's stretch out of the window. Code locations
    # only: no argument or variable is read, except the locals the user
    # named ("labels", profile_step_labels in earwig's config), read once
    # when a function is newly called, strings and integers only.
    timed = {
        "on": bool(req.get("times")),
        "order": {},
        "at": [],
        "ids": [],
        "fresh": [],
        "cut": False,
        "gc": [],
        "names": _label_names(req.get("labels")) if req.get("times") else (),
        "labels": [],
    }
    started = time.time()
    t0 = time.perf_counter()
    end = t0 + seconds
    rounds = 0
    current_frames = sys._current_frames
    # With times: each garbage collection's start and end (gc.callbacks),
    # for this window only: nothing runs when no window does.
    on_gc = _gc_watcher(timed, t0) if timed["on"] else None
    # This thread needs the GIL to look. With the default 5 ms switch
    # interval, a request handler shorter than that finishes before the
    # GIL is handed over, so it would never be seen: hand it over sooner
    # for the window only.
    old_switch = sys.getswitchinterval()
    try:
        sys.setswitchinterval(min(old_switch, max(0.0002, interval / 5.0)))
    except Exception:
        old_switch = None
    try:
        rounds = _sample_loop(current_frames, me, codes, frames, lines, stacks, modname, t0, end, interval, timed)
    finally:
        if old_switch is not None:
            try:
                sys.setswitchinterval(old_switch)
            except Exception:
                pass
        if on_gc is not None:
            try:
                gc.callbacks.remove(on_gc)
            except Exception:
                pass
    elapsed = time.perf_counter() - t0
    return _profile_reply(req, started, elapsed, rounds, interval, frames, lines, stacks, timed)


# The most sampling rounds one window keeps the times of: past it the
# window's totals stay whole, but its later rounds have no time ("cut").
MAX_TIMED_ROUNDS = 100000
# The most garbage collections one window keeps.
MAX_GC_EVENTS = 10000
# Step labels: the most names asked for, labels one window keeps, and
# characters of a value.
MAX_LABEL_NAMES = 8
MAX_LABELS = 10000
MAX_LABEL_CHARS = 80
_SECRET_WORDS = ("pass", "secret", "token", "key", "auth", "cred", "cookie", "session", "sign", "private")


def _label_names(names):
    """The names earwig asked for that may be read: identifiers that do
    not look like a secret."""
    out = []
    for n in names or ():
        if not isinstance(n, str) or not n.isidentifier() or len(out) >= MAX_LABEL_NAMES:
            continue
        low = n.lower()
        if any(w in low for w in _SECRET_WORDS) or low == "sid":
            continue
        out.append(n)
    return tuple(out)


def _labels_of(frame, names, cache):
    """`name=value` for the asked-for names this frame's code has (a
    local, an argument or a closure variable) whose value is a string or
    an integer; the value cut at MAX_LABEL_CHARS."""
    co = frame.f_code
    has = cache.get(co)
    if has is None:
        known = set(co.co_varnames) | set(co.co_freevars) | set(co.co_cellvars)
        has = tuple(n for n in names if n in known)
        cache[co] = has
    if not has:
        return None
    try:
        local = frame.f_locals
    except Exception:
        return None
    out = []
    for n in has:
        try:
            v = local[n]
        except Exception:
            continue
        if type(v) is int or type(v) is str:
            v = str(v)[:MAX_LABEL_CHARS]
            v = "".join(c if c.isprintable() else " " for c in v)
            out.append("%s=%s" % (n, v))
    return ", ".join(out) or None


def _gc_watcher(timed, t0):
    """Record each collection's start, end, generation and objects freed
    (offsets from t0, as the rounds' times) while the window runs."""
    events = timed["gc"]
    started = [None]
    clock = time.perf_counter

    def on_gc(phase, info):
        if phase == "start":
            started[0] = clock()
            return
        s = started[0]
        started[0] = None
        if s is None or len(events) >= MAX_GC_EVENTS:
            return
        events.append(
            [
                int((s - t0) * 1e6),
                int((clock() - t0) * 1e6),
                int(info.get("generation", 0)),
                int(info.get("collected", 0)),
            ]
        )

    try:
        gc.callbacks.append(on_gc)
    except Exception:
        return None
    return on_gc


def _sample_loop(current_frames, me, codes, frames, lines, stacks, modname, t0, end, interval, timed):
    rounds = 0
    record = timed["on"]
    order = timed["order"]
    # With times: each thread's frames at the round before, to tell a new
    # call of a function from the same call still running (a workflow's
    # steps are often one function called again and again). Held only
    # for one round, and let go when the window ends.
    before = {}
    names = timed.get("names") or ()
    label_cache = {}
    while True:
        now = time.perf_counter()
        if now >= end:
            break
        ids = [] if record else None
        fresh = [] if record else None
        seen = {} if record else None
        for tid, f in current_frames().items():
            if tid == me:
                continue
            # Named as it runs now: a request's thread has often ended by
            # the time the window replies, and its id is reused.
            thread = _distinct_name(tid, _thread_name(tid))
            path = []
            objs = [] if record else None
            depth = 0
            while f is not None and depth < 512:
                co = f.f_code
                i = codes.get(co)
                if i is None:
                    i = len(frames)
                    codes[co] = i
                    mod = modname.get(id(f.f_globals))
                    if mod is None:
                        mod = f.f_globals.get("__name__") or "?"
                        modname[id(f.f_globals)] = mod
                    qual = getattr(co, "co_qualname", None) or co.co_name
                    origin = _origin(co.co_filename)
                    frames.append([qual, mod, co.co_filename, co.co_firstlineno, origin, 0])
                    lines.append({})
                ln = f.f_lineno
                lc = lines[i]
                lc[ln] = lc.get(ln, 0) + 1
                path.append(i)
                if record:
                    objs.append(f)
                f = f.f_back
                depth += 1
            path.reverse()
            key = (thread, tuple(path))
            stacks[key] = stacks.get(key, 0) + 1
            if record:
                k = order.get(key)
                if k is None:
                    k = len(order)
                    order[key] = k
                ids.append(k)
                # The outermost frame that was not there (the same frame
                # object) at this thread's round before: 65535 when the
                # thread is new to the window.
                objs.reverse()
                prev = before.get(tid)
                if prev is None:
                    d = 65535
                else:
                    d = 0
                    n = min(len(prev), len(objs))
                    while d < n and prev[d] is objs[d]:
                        d += 1
                fresh.append(d)
                seen[tid] = objs
                # The asked-for locals of each newly called frame (only
                # when the user named some).
                if names and len(timed["labels"]) < MAX_LABELS:
                    r = len(timed["at"])
                    for j in range(0 if d == 65535 else d, len(objs)):
                        text = _labels_of(objs[j], names, label_cache)
                        if text is not None and len(timed["labels"]) < MAX_LABELS:
                            timed["labels"].append([r, len(ids) - 1, j, text])
        if record:
            before = seen
            if len(timed["at"]) < MAX_TIMED_ROUNDS:
                timed["at"].append(int((now - t0) * 1e6))
                timed["ids"].append(ids)
                timed["fresh"].append(fresh)
            else:
                record = False
                before = {}
                timed["cut"] = True
        rounds += 1
        left = end - time.perf_counter()
        if left <= 0:
            break
        time.sleep(min(interval, left))
    return rounds


# Threads that share a name (a pool's workers: "AnyIO worker thread") are
# told apart: "AnyIO worker thread #2", the same in every window while the
# thread lives. A call is one thread's story; one name for the pool would
# mix two calls in flight. Bounded: past MAX_THREAD_NAMES, ended threads go.
MAX_THREAD_NAMES = 1000
_tid_names = {}
_name_uses = {}


def _distinct_name(tid, base):
    known = _tid_names.get(tid)
    if known is not None and known[0] == base:
        return known[1]
    if len(_tid_names) >= MAX_THREAD_NAMES:
        live = sys._current_frames()
        for t in [t for t in _tid_names if t not in live]:
            del _tid_names[t]
        if len(_tid_names) >= MAX_THREAD_NAMES:
            return base
    if len(_name_uses) >= MAX_THREAD_NAMES and base not in _name_uses:
        return base
    n = _name_uses.get(base, 0) + 1
    _name_uses[base] = n
    name = base if n == 1 else "%s #%d" % (base, n)
    _tid_names[tid] = (base, name)
    return name


def _thread_name(tid):
    try:
        t = threading._active.get(tid)
        if t is not None:
            return t.name
    except Exception:
        pass
    return "thread %d" % tid


def _profile_reply(req, started, elapsed, rounds, interval, frames, lines, stacks, timed):
    for i, fr in enumerate(frames):
        lc = lines[i]
        if lc:
            fr[5] = max(lc, key=lc.get)
        fr[2] = _short(fr[2], fr[4])
    # The stacks the times name come first, in the order first seen, so a
    # round's ids index this list.
    order = timed["order"]
    keys = sorted(order, key=order.get) + [k for k in stacks if k not in order]
    out = []
    for key in keys:
        name, path = key
        out.append([name, list(path), stacks.get(key, 0)])
    reply = {
        "t": "profile",
        "id": req.get("id"),
        "pid": os.getpid(),
        "started_ms": int(started * 1000),
        "elapsed_ms": int(elapsed * 1000),
        "rounds": rounds,
        "interval_us": int(elapsed * 1e6 / rounds) if rounds else int(interval * 1e6),
        "frames": frames,
        "stacks": out,
    }
    if timed["on"]:
        reply["times"] = {
            "start_us": int(started * 1e6),
            "span_us": int(elapsed * 1e6),
            "at": timed["at"],
            "ids": timed["ids"],
            "fresh": timed["fresh"],
            "cut": timed["cut"],
            "gc": timed["gc"],
        }
        if timed["labels"]:
            reply["times"]["labels"] = timed["labels"]
    return reply


# ---- heap (tracemalloc) ---------------------------------------------------

_func_cache = {}


def _functions_of(filename):
    """(start, end, qualname) of every function in a source file."""
    got = _func_cache.get(filename)
    if got is not None:
        return got
    spans = []
    try:
        import ast

        # Read directly: linecache would keep every file's text in the
        # app's memory.
        src = b""
        if not filename.startswith("<") and os.path.getsize(filename) < 4000000:
            with open(filename, "rb") as f:
                src = f.read()
        if src:
            tree = ast.parse(src)

            def walk(node, prefix):
                for child in ast.iter_child_nodes(node):
                    if isinstance(child, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)):
                        name = prefix + child.name
                        end = getattr(child, "end_lineno", None) or child.lineno
                        if not isinstance(child, ast.ClassDef):
                            spans.append((child.lineno, end, name))
                            walk(child, name + ".<locals>.")
                        else:
                            walk(child, name + ".")
                    else:
                        walk(child, prefix)

            walk(tree, "")
    except Exception:
        spans = []
    if len(_func_cache) < 5000:
        _func_cache[filename] = spans
    return spans


def _function_at(filename, line):
    best = None
    for start, end, name in _functions_of(filename):
        if start <= line <= end and (best is None or start >= best[0]):
            best = (start, name)
    return best[1] if best else "<module>"


def _module_of(filename):
    for name, m in list(sys.modules.items()):
        f = getattr(m, "__file__", None)
        if f and f == filename:
            return name
    return os.path.splitext(os.path.basename(filename))[0]


def _frame(fr):
    origin = _origin(fr.filename)
    return [_function_at(fr.filename, fr.lineno), _module_of(fr.filename), _short(fr.filename, origin), fr.lineno, origin]


def _heap(req):
    import tracemalloc

    started_now = False
    if not tracemalloc.is_tracing():
        tracemalloc.start(int(req.get("frames", 10)))
        _state["heap_since"] = int(time.time() * 1000)
        _state["prev_heap"] = None
        started_now = True
    top = int(req.get("top", 40))
    if started_now and req.get("wait_ms"):
        # A one-off snapshot: let the program run a moment so there is
        # something to see.
        time.sleep(min(30.0, max(0.0, float(req.get("wait_ms")) / 1000.0)))
    snap = tracemalloc.take_snapshot()
    snap = snap.filter_traces(
        [
            tracemalloc.Filter(False, tracemalloc.__file__),
            # Anything earwig's agent allocated, wherever (ast, json...).
            tracemalloc.Filter(False, __file__, all_frames=True),
            tracemalloc.Filter(False, "<frozen importlib._bootstrap>"),
            tracemalloc.Filter(False, "<frozen importlib._bootstrap_external>"),
            tracemalloc.Filter(False, "<unknown>"),
        ]
    )
    by_line = snap.statistics("lineno")
    # Growth since the last snapshot, from per-line totals (keeping the
    # whole previous snapshot would hold megabytes inside the app).
    now_lines = {}
    for st in by_line:
        fr = st.traceback[0]
        now_lines[(fr.filename, fr.lineno)] = (st.size, st.count)
    prev = _state.get("prev_heap")
    diffs = {}
    if prev is not None:
        for k, (size, count) in now_lines.items():
            ps, pc = prev.get(k, (0, 0))
            diffs[k] = (size - ps, count - pc)
    # The biggest allocation path for each of the top sites.
    wanted = {}
    for st in by_line[:top]:
        fr = st.traceback[0]
        wanted[(fr.filename, fr.lineno)] = None
    for st in snap.statistics("traceback"):
        tb = st.traceback
        if not len(tb):
            continue
        last = tb[-1] if _oldest_first() else tb[0]
        k = (last.filename, last.lineno)
        if k in wanted and wanted[k] is None:
            wanted[k] = tb
    sites = []
    for st in by_line[:top]:
        fr = st.traceback[0]
        k = (fr.filename, fr.lineno)
        origin = _origin(fr.filename)
        tb = wanted.get(k)
        stack = []
        if tb is not None:
            seq = list(tb) if _oldest_first() else list(reversed(list(tb)))
            stack = [_frame(x) for x in seq]
        sd, cd = diffs.get(k, (None, None))
        sites.append(
            {
                "function": _function_at(fr.filename, fr.lineno),
                "module": _module_of(fr.filename),
                "file": _short(fr.filename, origin),
                "line": fr.lineno,
                "origin": origin,
                "size": st.size,
                "count": st.count,
                "size_diff": sd,
                "count_diff": cd,
                "stack": stack,
            }
        )
    _current, peak = tracemalloc.get_traced_memory()
    _state["prev_heap"] = now_lines
    # The app's own memory: without earwig's agent and tracemalloc's
    # snapshot copies.
    current = sum(s.size for s in by_line)
    total_count = sum(s.count for s in by_line)
    del snap
    overhead = tracemalloc.get_tracemalloc_memory()
    since = _state.get("heap_since")
    if req.get("stop_after"):
        _heap_stop()
    return {
        "t": "heap",
        "id": req.get("id"),
        "pid": os.getpid(),
        "ts_ms": int(time.time() * 1000),
        "since_ms": since,
        "started_now": started_now,
        "traced_bytes": current,
        "peak_bytes": peak,
        "traced_count": total_count,
        "overhead_bytes": overhead,
        "sites": sites,
    }


def _oldest_first():
    # Python 3.7+ orders traceback frames oldest first.
    return sys.version_info >= (3, 7)


def _heap_stop():
    try:
        import tracemalloc

        if tracemalloc.is_tracing():
            tracemalloc.stop()
    except Exception:
        pass
    _state["prev_heap"] = None
    _state["heap_since"] = None


# ---- the connection -------------------------------------------------------


def _serve(sock):
    buf = b""
    while _state["sock"] is sock:
        try:
            chunk = sock.recv(65536)
        except Exception:
            break
        if not chunk:
            break
        buf += chunk
        while b"\n" in buf:
            line, buf = buf.split(b"\n", 1)
            try:
                req = json.loads(line.decode("utf-8"))
            except Exception:
                continue
            t = req.get("t")
            try:
                if t == "profile":
                    _send(_profile(req))
                elif t == "heap":
                    _send(_heap(req))
                elif t == "heap_stop":
                    _heap_stop()
                    _send({"t": "heap_stop", "id": req.get("id"), "pid": os.getpid()})
                elif t == "ping":
                    _send({"t": "pong", "id": req.get("id"), "pid": os.getpid()})
            except Exception as e:
                _send({"t": "error", "id": req.get("id"), "pid": os.getpid(), "error": "%s: %s" % (type(e).__name__, e)})
    if _state["sock"] is sock:
        _drop()
        _heap_stop()


def _connect():
    path = os.environ.get("EARWIG_AGENT_SOCK")
    if not path or not hasattr(socket, "AF_UNIX"):
        return
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    try:
        s.settimeout(1.0)
        s.connect(path)
        s.settimeout(None)
    except Exception:
        try:
            s.close()
        except Exception:
            pass
        return
    try:
        os.set_inheritable(s.fileno(), False)
    except Exception:
        pass
    _state["sock"] = s
    if not _send(_hello()):
        return
    t = threading.Thread(target=_serve, args=(s,), name="earwig-agent", daemon=True)
    _state["thread"] = t
    t.start()


def _after_fork_child():
    # The parent's connection is the parent's: open our own.
    s = _state["sock"]
    _state["sock"] = None
    _state["prev_heap"] = None
    if s is not None:
        try:
            # Closes this process's descriptor only; the parent's
            # connection stays open.
            s.close()
        except Exception:
            pass
    try:
        _connect()
    except Exception:
        pass


def start():
    try:
        _connect()
        if hasattr(os, "register_at_fork"):
            os.register_at_fork(after_in_child=_after_fork_child)
    except Exception:
        pass
