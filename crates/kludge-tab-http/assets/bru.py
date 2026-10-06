# kludge's Bruno shim for python3 (run as `python3 -c <this>`).
#
# stdin carries {"ctx": {...}, "segments": [[label, code], ...]}. Each
# segment is a user script run in order with Bruno's API in scope (bru,
# req, res, test, expect); names exist both camelCase (bru.setVar) and
# snake_case (bru.set_var). What the scripts change comes back as one
# stdout line: "__KLUDGE_SHIM__ " + JSON. Anything of Bruno's API not
# covered raises, naming the call.
#
# Start-up cost matters (a send waits on it): `json` and `re` cost ~12 ms
# to import here, so neither is imported unless a script needs it. The
# stdin payload is kludge's own serde_json output - JSON's literals are
# Python's once true / false / null are named, and its string escapes
# are Python's - so it is read with a builtins-free eval; the result line
# is written by `_dump`.
import builtins as _builtins
import os as _os
import sys as _sys

_JSON_NAMES = {"__builtins__": {}, "true": True, "false": False, "null": None}


def _load_payload(text):
    if not text.strip():
        return {}
    try:
        return eval(text, dict(_JSON_NAMES))
    except Exception:
        # Too deeply nested for the parser, say: the slow, sure way.
        import json

        return json.loads(text)


def _dump(v):
    if v is None:
        return "null"
    if v is True:
        return "true"
    if v is False:
        return "false"
    if isinstance(v, (int, float)):
        return repr(v)
    if isinstance(v, str):
        out = ['"']
        for ch in v:
            if ch == '"':
                out.append('\\"')
            elif ch == "\\":
                out.append("\\\\")
            elif ch < " ":
                out.append("\\u%04x" % ord(ch))
            else:
                out.append(ch)
        out.append('"')
        return "".join(out)
    if isinstance(v, dict):
        return "{" + ",".join(_dump(str(k)) + ":" + _dump(x) for k, x in v.items()) + "}"
    if isinstance(v, (list, tuple)):
        return "[" + ",".join(_dump(x) for x in v) + "]"
    return _dump(str(v))


def _kludge_main():
    try:
        data = _load_payload(_sys.stdin.read())
    except Exception:
        data = {}
    ctx = data.get("ctx") or {}
    segments = data.get("segments") or []
    out = {"set_vars": {}, "set_headers": {}, "remove_headers": [], "tests": []}
    state = {"touched": False}
    env = ctx.get("env") or {}
    vars_ = dict(env.get("vars") or {})
    raw = {}
    request = ctx.get("request") or {}
    response = ctx.get("response")

    def touch():
        state["touched"] = True

    def to_str(v):
        if isinstance(v, str):
            return v
        if v is None:
            return ""
        return _dump(v)

    def parsed(text):
        if not isinstance(text, str):
            return text
        import json

        try:
            return json.loads(text)
        except Exception:
            return text

    def snake(name):
        return "".join("_" + c.lower() if c.isupper() and i > 0 else c for i, c in enumerate(name))

    class Strict:
        """Attribute access that names what the shim does not cover."""

        _label = "bru"

        def __init__(self, label, **members):
            object.__setattr__(self, "_label", label)
            for k, v in members.items():
                object.__setattr__(self, k, v)
                s = snake(k)
                if s != k:
                    object.__setattr__(self, s, v)

        def __getattr__(self, name):
            if name.startswith("__"):
                raise AttributeError(name)
            raise AttributeError(
                "%s.%s is not supported by kludge's Bruno shim" % (self._label, name)
            )

    def set_var(k, v):
        touch()
        raw[k] = v
        vars_[k] = to_str(v)
        out["set_vars"][k] = to_str(v)

    def get_var(k):
        return raw[k] if k in raw else vars_.get(k)

    def interpolate(s):
        import re

        return re.sub(
            r"\{\{\s*([^{}\s]+)\s*\}\}",
            lambda m: vars_.get(m.group(1), m.group(0)),
            str(s),
        )

    def set_next_request(name):
        touch()
        if name is None:
            out["stop_run"] = True
        else:
            out["next_request"] = str(name)

    def stop_execution():
        touch()
        out["stop_run"] = True

    def skip_request():
        touch()
        out["skip_request"] = True

    runner = Strict(
        "bru.runner",
        setNextRequest=set_next_request,
        stopExecution=stop_execution,
        skipRequest=skip_request,
    )
    bru = Strict(
        "bru",
        setVar=set_var,
        getVar=get_var,
        hasVar=lambda k: k in vars_,
        setEnvVar=set_var,
        getEnvVar=get_var,
        hasEnvVar=lambda k: k in vars_,
        getCollectionVar=get_var,
        getFolderVar=get_var,
        getRequestVar=get_var,
        getEnvName=lambda: env.get("name") or "",
        getProcessEnv=lambda k: _os.environ.get(k),
        interpolate=interpolate,
        setNextRequest=set_next_request,
        runner=runner,
        sleep=lambda ms: __import__("time").sleep(ms / 1000.0),
        cwd=lambda: ctx.get("cwd") or _os.getcwd(),
    )

    def header_list():
        return [h for h in (request.get("headers") or []) if h.get("enabled", True) and h.get("key")]

    def req_headers():
        return {h["key"]: h.get("value", "") for h in header_list()}

    def get_header(name):
        for k, v in req_headers().items():
            if k.lower() == str(name).lower():
                return v
        return None

    def set_url(u):
        touch()
        request["url"] = str(u)
        out["set_url"] = str(u)

    def set_method(m):
        touch()
        request["method"] = str(m).upper()
        out["set_method"] = request["method"]

    def set_header(k, v):
        touch()
        request["headers"] = [h for h in header_list() if h["key"].lower() != str(k).lower()]
        request["headers"].append({"key": str(k), "value": to_str(v), "enabled": True})
        out["set_headers"][k] = to_str(v)

    def set_headers(o):
        for k, v in (o or {}).items():
            set_header(k, v)

    def delete_header(k):
        touch()
        request["headers"] = [h for h in header_list() if h["key"].lower() != str(k).lower()]
        out["set_headers"].pop(k, None)
        out["remove_headers"].append(str(k))

    def set_body(b):
        touch()
        request["body"] = to_str(b)
        out["set_body"] = request["body"]

    def set_timeout(ms):
        touch()
        request["timeout_ms"] = int(ms)
        out["set_timeout_ms"] = int(ms)

    req = Strict(
        "req",
        getUrl=lambda: request.get("url") or "",
        setUrl=set_url,
        getMethod=lambda: request.get("method") or "",
        setMethod=set_method,
        getHeader=get_header,
        getHeaders=req_headers,
        setHeader=set_header,
        setHeaders=set_headers,
        deleteHeader=delete_header,
        getBody=lambda: parsed(request.get("body") or ""),
        setBody=set_body,
        getName=lambda: request.get("name") or "",
        getTimeout=lambda: request.get("timeout_ms"),
        setTimeout=set_timeout,
    )

    if response is not None:
        res_headers = {}
        for pair in response.get("headers") or []:
            res_headers[str(pair[0]).lower()] = pair[1]
        body = response.get("json")
        if body is None:
            body = response.get("body")
        res = Strict(
            "res",
            getStatus=lambda: response.get("status"),
            getStatusText=lambda: response.get("status_text") or "",
            getHeader=lambda name: res_headers.get(str(name).lower()),
            getHeaders=lambda: res_headers,
            getBody=lambda: body,
            getResponseTime=lambda: response.get("time_ms"),
            status=response.get("status"),
            statusText=response.get("status_text") or "",
            headers=res_headers,
            body=body,
            responseTime=response.get("time_ms"),
        )
    else:

        class NoRes:
            def __getattr__(self, name):
                if name.startswith("__"):
                    raise AttributeError(name)
                raise AttributeError(
                    "res.%s: there is no response in a pre-request script" % name
                )

        res = NoRes()

    # A chai-flavoured `expect` (`not` is `not_` here: a keyword).
    def type_of(v):
        if v is None:
            return "null"
        if isinstance(v, bool):
            return "boolean"
        if isinstance(v, (int, float)):
            return "number"
        if isinstance(v, str):
            return "string"
        if isinstance(v, list):
            return "array"
        if isinstance(v, dict):
            return "object"
        if callable(v):
            return "function"
        return type(v).__name__

    def show(v):
        try:
            s = _dump(v)
        except Exception:
            s = repr(v)
        return s[:57] + "..." if len(s) > 60 else s

    class AssertionFailed(Exception):
        pass

    class Assertion:
        def __init__(self, v):
            self.v = v
            self.neg = False

        def _check(self, ok, msg, neg_msg):
            if (ok if self.neg else not ok):
                raise AssertionFailed(neg_msg if self.neg else msg)
            return self

        def __getattr__(self, name):
            if name in ("to", "be", "been", "is_", "that", "which", "and_", "has", "have", "with_", "at", "of", "does", "deep"):
                return self
            if name.startswith("__"):
                raise AttributeError(name)
            raise AttributeError("expect(...).%s is not supported by kludge's Bruno shim" % name)

        @_builtins.property
        def not_(self):
            self.neg = not self.neg
            return self

        def equal(self, e):
            return self._check(self.v == e, "expected %s to equal %s" % (show(self.v), show(e)), "expected %s to not equal %s" % (show(self.v), show(e)))

        equals = eq = eql = equal

        def a(self, t):
            t = str(t).lower()
            return self._check(type_of(self.v) == t, "expected %s to be a %s" % (show(self.v), t), "expected %s not to be a %s" % (show(self.v), t))

        an = a

        def property(self, name, *val):
            has = isinstance(self.v, dict) and name in self.v
            if not val:
                self._check(has, "expected %s to have property %s" % (show(self.v), show(name)), "expected %s to not have property %s" % (show(self.v), show(name)))
            else:
                got = self.v.get(name) if has else None
                self._check(has and got == val[0], "expected %s to have property %s of %s, got %s" % (show(self.v), show(name), show(val[0]), show(got)), "expected %s to not have property %s of %s" % (show(self.v), show(name), show(val[0])))
            if has and not self.neg:
                self.v = self.v[name]
            return self

        def include(self, x):
            v = self.v
            if isinstance(v, str):
                ok = str(x) in v
            elif isinstance(v, list):
                ok = x in v
            elif isinstance(v, dict):
                ok = all(v.get(k) == xv for k, xv in x.items()) if isinstance(x, dict) else x in v
            else:
                ok = False
            return self._check(ok, "expected %s to include %s" % (show(v), show(x)), "expected %s to not include %s" % (show(v), show(x)))

        includes = contain = contains = include

        def match(self, pattern):
            import re

            ok = re.search(pattern, str(self.v)) is not None
            return self._check(ok, "expected %s to match %s" % (show(self.v), pattern), "expected %s not to match %s" % (show(self.v), pattern))

        matches = match

        def oneOf(self, items):
            return self._check(self.v in (items or []), "expected %s to be one of %s" % (show(self.v), show(items)), "expected %s to not be one of %s" % (show(self.v), show(items)))

        one_of = oneOf

        def above(self, n):
            return self._check(self.v > n, "expected %s to be above %s" % (show(self.v), n), "expected %s to be at most %s" % (show(self.v), n))

        gt = greaterThan = greater_than = above

        def below(self, n):
            return self._check(self.v < n, "expected %s to be below %s" % (show(self.v), n), "expected %s to be at least %s" % (show(self.v), n))

        lt = lessThan = less_than = below

        def least(self, n):
            return self._check(self.v >= n, "expected %s to be at least %s" % (show(self.v), n), "expected %s to be below %s" % (show(self.v), n))

        gte = least

        def most(self, n):
            return self._check(self.v <= n, "expected %s to be at most %s" % (show(self.v), n), "expected %s to be above %s" % (show(self.v), n))

        lte = most

        def within(self, a, b):
            return self._check(a <= self.v <= b, "expected %s to be within %s..%s" % (show(self.v), a, b), "expected %s to not be within %s..%s" % (show(self.v), a, b))

        def lengthOf(self, n):
            got = len(self.v) if hasattr(self.v, "__len__") else None
            return self._check(got == n, "expected %s to have length %s, got %s" % (show(self.v), n, got), "expected %s to not have length %s" % (show(self.v), n))

        length_of = lengthOf

        @_builtins.property
        def true(self):
            return self._check(self.v is True, "expected %s to be true" % show(self.v), "expected true to be false")

        @_builtins.property
        def false(self):
            return self._check(self.v is False, "expected %s to be false" % show(self.v), "expected false to be true")

        @_builtins.property
        def null(self):
            return self._check(self.v is None, "expected %s to be null" % show(self.v), "expected null not to be null")

        undefined = null

        @_builtins.property
        def ok(self):
            return self._check(bool(self.v), "expected %s to be truthy" % show(self.v), "expected %s to be falsy" % show(self.v))

        @_builtins.property
        def exist(self):
            return self._check(self.v is not None, "expected a value, got %s" % show(self.v), "expected nothing, got %s" % show(self.v))

        @_builtins.property
        def empty(self):
            return self._check(self.v in ("", [], {}), "expected %s to be empty" % show(self.v), "expected %s not to be empty" % show(self.v))

    def expect(v):
        return Assertion(v)

    def test(name, fn=None):
        if fn is None:
            return lambda f: test(name, f)
        touch()
        entry = {"name": str(name), "pass": True, "message": ""}
        out["tests"].append(entry)
        try:
            fn()
        except Exception as e:
            entry["pass"] = False
            entry["message"] = str(e) or type(e).__name__
        return fn

    failed = False
    for label, code in segments:
        scope = {
            "__name__": "__kludge__",
            "bru": bru,
            "req": req,
            "res": res,
            "test": test,
            "expect": expect,
        }
        try:
            exec(compile(code, "<%s>" % label, "exec"), scope)
        except Exception:
            import traceback

            _sys.stderr.write("[%s] %s" % (label, traceback.format_exc()))
            failed = True
            break
    _sys.stdout.flush()
    if state["touched"]:
        _sys.stdout.write("\n__KLUDGE_SHIM__ " + _dump(out) + "\n")
    _sys.stdout.flush()
    if failed:
        _sys.exit(1)


_kludge_main()
