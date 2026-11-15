// kludge's Bruno shim for node (run as `node -e <this>`).
//
// stdin carries {"ctx": {...}, "segments": [[label, code], ...]}. Each
// segment is a user script (collection / folder / request, pre or post,
// or a tests block) run in order as an async function with Bruno's API
// in scope: bru, req, res, test, expect. What the scripts change comes
// back as one stdout line: "__KLUDGE_SHIM__ " + JSON (set_vars,
// set_headers, set_url, set_method, set_body, set_timeout_ms,
// remove_headers, tests, next_request, stop_run, skip_request).
// Anything of Bruno's API not covered throws, naming the call.
const __kludge = (() => {
  const fs = require('fs');
  let input = {};
  try {
    input = JSON.parse(fs.readFileSync(0, 'utf8') || '{}');
  } catch (e) {
    input = {};
  }
  const ctx = input.ctx || {};
  const segments = input.segments || [];
  const out = {
    set_vars: {},
    set_headers: {},
    remove_headers: [],
    tests: [],
  };
  let touched = false;
  const env = ctx.env || {};
  const vars = Object.assign({}, env.vars || {});
  const raw = {};
  const request = ctx.request || {};
  const response = ctx.response;
  const pending = [];

  const str = (v) => (typeof v === 'string' ? v : v === undefined ? '' : JSON.stringify(v));
  const parsed = (text) => {
    if (typeof text !== 'string') return text;
    try {
      return JSON.parse(text);
    } catch (e) {
      return text;
    }
  };
  const IGNORED = new Set(['then', 'toJSON', 'inspect', 'constructor', 'asymmetricMatch', 'nodeType']);
  const strict = (obj, label) =>
    new Proxy(obj, {
      get(t, p, r) {
        if (typeof p === 'symbol' || p in t) return Reflect.get(t, p, r);
        if (IGNORED.has(p)) return undefined;
        throw new Error(`${label}.${p} is not supported by kludge's Bruno shim`);
      },
    });

  const setVar = (k, v) => {
    touched = true;
    raw[k] = v;
    vars[k] = str(v);
    out.set_vars[k] = str(v);
  };
  const getVar = (k) => (k in raw ? raw[k] : vars[k]);
  const interpolate = (s) =>
    String(s).replace(/\{\{\s*([^{}\s]+)\s*\}\}/g, (m, k) => (k in vars ? vars[k] : m));
  const runner = strict(
    {
      setNextRequest(name) {
        touched = true;
        if (name === null || name === undefined) out.stop_run = true;
        else out.next_request = String(name);
      },
      stopExecution() {
        touched = true;
        out.stop_run = true;
      },
      skipRequest() {
        touched = true;
        out.skip_request = true;
      },
    },
    'bru.runner'
  );
  const bru = strict(
    {
      setVar,
      getVar,
      hasVar: (k) => k in vars,
      setEnvVar: (k, v) => setVar(k, v),
      getEnvVar: getVar,
      hasEnvVar: (k) => k in vars,
      getCollectionVar: getVar,
      getFolderVar: getVar,
      getRequestVar: getVar,
      getEnvName: () => env.name || '',
      getProcessEnv: (k) => process.env[k],
      interpolate,
      setNextRequest: (name) => runner.setNextRequest(name),
      runner,
      sleep: (ms) => new Promise((r) => setTimeout(r, ms)),
      cwd: () => ctx.cwd || process.cwd(),
    },
    'bru'
  );

  const headerList = () =>
    (request.headers || []).filter((h) => h.enabled !== false && h.key);
  const reqHeaders = () => {
    const o = {};
    for (const h of headerList()) o[h.key] = h.value;
    return o;
  };
  const findKey = (o, name) =>
    Object.keys(o).find((k) => k.toLowerCase() === String(name).toLowerCase());
  const reqObj = {
    getUrl: () => request.url || '',
    setUrl(u) {
      touched = true;
      request.url = String(u);
      out.set_url = String(u);
    },
    getMethod: () => request.method || '',
    setMethod(m) {
      touched = true;
      request.method = String(m).toUpperCase();
      out.set_method = request.method;
    },
    getHeader(name) {
      const o = reqHeaders();
      const k = findKey(o, name);
      return k === undefined ? undefined : o[k];
    },
    getHeaders: reqHeaders,
    setHeader(k, v) {
      touched = true;
      request.headers = headerList().filter((h) => h.key.toLowerCase() !== String(k).toLowerCase());
      request.headers.push({ key: String(k), value: str(v), enabled: true });
      out.set_headers[k] = str(v);
    },
    setHeaders(o) {
      for (const k of Object.keys(o || {})) reqObj.setHeader(k, o[k]);
    },
    deleteHeader(k) {
      touched = true;
      request.headers = headerList().filter((h) => h.key.toLowerCase() !== String(k).toLowerCase());
      delete out.set_headers[k];
      out.remove_headers.push(String(k));
    },
    getBody: () => parsed(request.body || ''),
    setBody(b) {
      touched = true;
      request.body = str(b);
      out.set_body = request.body;
    },
    getName: () => request.name || '',
    getTimeout: () => request.timeout_ms,
    setTimeout(ms) {
      touched = true;
      request.timeout_ms = Number(ms);
      out.set_timeout_ms = Number(ms);
    },
  };
  Object.defineProperties(reqObj, {
    url: { get: () => request.url || '' },
    method: { get: () => request.method || '' },
    headers: { get: reqHeaders },
    body: { get: () => parsed(request.body || '') },
  });
  const req = strict(reqObj, 'req');

  let res;
  if (response) {
    const resHeaders = {};
    for (const [k, v] of response.headers || []) resHeaders[String(k).toLowerCase()] = v;
    const body = response.json !== undefined && response.json !== null ? response.json : response.body;
    const resObj = {
      getStatus: () => response.status,
      getStatusText: () => response.status_text || '',
      getHeader: (name) => resHeaders[String(name).toLowerCase()],
      getHeaders: () => resHeaders,
      getBody: () => body,
      getResponseTime: () => response.time_ms,
      status: response.status,
      statusText: response.status_text || '',
      headers: resHeaders,
      body,
      responseTime: response.time_ms,
    };
    res = strict(resObj, 'res');
  } else {
    res = new Proxy(
      {},
      {
        get(t, p) {
          if (typeof p === 'symbol' || IGNORED.has(p)) return undefined;
          throw new Error(`res.${p}: there is no response in a pre-request script`);
        },
      }
    );
  }

  // A chai-flavoured `expect`: the chains Bruno collections use.
  class AssertionError extends Error {}
  const typeOf = (v) => (v === null ? 'null' : Array.isArray(v) ? 'array' : typeof v);
  const show = (v) => {
    try {
      const s = typeof v === 'string' ? JSON.stringify(v) : v === undefined ? 'undefined' : JSON.stringify(v);
      return s.length > 60 ? s.slice(0, 57) + '...' : s;
    } catch (e) {
      return String(v);
    }
  };
  const deepEq = (a, b) => {
    if (a === b) return true;
    if (typeof a !== 'object' || typeof b !== 'object' || a === null || b === null) return false;
    if (Array.isArray(a) !== Array.isArray(b)) return false;
    const ka = Object.keys(a);
    const kb = Object.keys(b);
    if (ka.length !== kb.length) return false;
    return ka.every((k) => deepEq(a[k], b[k]));
  };
  class Assertion {
    constructor(v) {
      this.v = v;
      this.neg = false;
      this.deepFlag = false;
    }
    check(ok, msg, negMsg) {
      if (this.neg ? ok : !ok) throw new AssertionError(this.neg ? negMsg : msg);
      return this;
    }
    same(a, b) {
      return this.deepFlag ? deepEq(a, b) : a === b;
    }
    get to() { return this; }
    get be() { return this; }
    get been() { return this; }
    get is() { return this; }
    get that() { return this; }
    get which() { return this; }
    get and() { return this; }
    get has() { return this; }
    get have() { return this; }
    get with() { return this; }
    get at() { return this; }
    get of() { return this; }
    get does() { return this; }
    get not() {
      this.neg = !this.neg;
      return this;
    }
    get deep() {
      this.deepFlag = true;
      return this;
    }
    equal(e) {
      return this.check(this.same(this.v, e), `expected ${show(this.v)} to equal ${show(e)}`, `expected ${show(this.v)} to not equal ${show(e)}`);
    }
    equals(e) { return this.equal(e); }
    eq(e) { return this.equal(e); }
    eql(e) {
      return this.check(deepEq(this.v, e), `expected ${show(this.v)} to deeply equal ${show(e)}`, `expected ${show(this.v)} to not deeply equal ${show(e)}`);
    }
    a(type) {
      const t = String(type).toLowerCase();
      return this.check(typeOf(this.v) === t, `expected ${show(this.v)} to be a ${t}`, `expected ${show(this.v)} not to be a ${t}`);
    }
    an(type) { return this.a(type); }
    property(name, ...val) {
      const has = this.v !== null && this.v !== undefined && name in Object(this.v);
      if (val.length === 0) {
        this.check(has, `expected ${show(this.v)} to have property ${show(name)}`, `expected ${show(this.v)} to not have property ${show(name)}`);
      } else {
        const got = has ? this.v[name] : undefined;
        this.check(has && this.same(got, val[0]), `expected ${show(this.v)} to have property ${show(name)} of ${show(val[0])}, got ${show(got)}`, `expected ${show(this.v)} to not have property ${show(name)} of ${show(val[0])}`);
      }
      if (has && !this.neg) this.v = this.v[name];
      return this;
    }
    include(x) {
      let ok;
      if (typeof this.v === 'string') ok = this.v.includes(String(x));
      else if (Array.isArray(this.v)) ok = this.v.some((e) => (typeof x === 'object' ? deepEq(e, x) : this.same(e, x)));
      else if (this.v && typeof this.v === 'object')
        ok = typeof x === 'object' && x !== null ? Object.keys(x).every((k) => this.same(this.v[k], x[k])) : String(x) in this.v;
      else ok = false;
      return this.check(ok, `expected ${show(this.v)} to include ${show(x)}`, `expected ${show(this.v)} to not include ${show(x)}`);
    }
    includes(x) { return this.include(x); }
    contain(x) { return this.include(x); }
    contains(x) { return this.include(x); }
    match(re) {
      const r = re instanceof RegExp ? re : new RegExp(re);
      return this.check(r.test(String(this.v)), `expected ${show(this.v)} to match ${r}`, `expected ${show(this.v)} not to match ${r}`);
    }
    matches(re) { return this.match(re); }
    oneOf(list) {
      const ok = (list || []).some((e) => this.same(e, this.v));
      return this.check(ok, `expected ${show(this.v)} to be one of ${show(list)}`, `expected ${show(this.v)} to not be one of ${show(list)}`);
    }
    above(n) {
      return this.check(this.v > n, `expected ${show(this.v)} to be above ${n}`, `expected ${show(this.v)} to be at most ${n}`);
    }
    gt(n) { return this.above(n); }
    greaterThan(n) { return this.above(n); }
    below(n) {
      return this.check(this.v < n, `expected ${show(this.v)} to be below ${n}`, `expected ${show(this.v)} to be at least ${n}`);
    }
    lt(n) { return this.below(n); }
    lessThan(n) { return this.below(n); }
    least(n) {
      return this.check(this.v >= n, `expected ${show(this.v)} to be at least ${n}`, `expected ${show(this.v)} to be below ${n}`);
    }
    gte(n) { return this.least(n); }
    most(n) {
      return this.check(this.v <= n, `expected ${show(this.v)} to be at most ${n}`, `expected ${show(this.v)} to be above ${n}`);
    }
    lte(n) { return this.most(n); }
    within(a, b) {
      return this.check(this.v >= a && this.v <= b, `expected ${show(this.v)} to be within ${a}..${b}`, `expected ${show(this.v)} to not be within ${a}..${b}`);
    }
    lengthOf(n) {
      const len = this.v === null || this.v === undefined ? undefined : this.v.length;
      return this.check(len === n, `expected ${show(this.v)} to have length ${n}, got ${len}`, `expected ${show(this.v)} to not have length ${n}`);
    }
    get true() { return this.check(this.v === true, `expected ${show(this.v)} to be true`, 'expected true to be false'); }
    get false() { return this.check(this.v === false, `expected ${show(this.v)} to be false`, 'expected false to be true'); }
    get null() { return this.check(this.v === null, `expected ${show(this.v)} to be null`, 'expected null not to be null'); }
    get undefined() { return this.check(this.v === undefined, `expected ${show(this.v)} to be undefined`, 'expected a value, got undefined'); }
    get ok() { return this.check(!!this.v, `expected ${show(this.v)} to be truthy`, `expected ${show(this.v)} to be falsy`); }
    get exist() { return this.check(this.v !== null && this.v !== undefined, `expected a value, got ${show(this.v)}`, `expected nothing, got ${show(this.v)}`); }
    get empty() {
      const v = this.v;
      const isEmpty =
        v === '' || (Array.isArray(v) && v.length === 0) || (v && typeof v === 'object' && Object.keys(v).length === 0);
      return this.check(!!isEmpty, `expected ${show(v)} to be empty`, `expected ${show(v)} not to be empty`);
    }
  }
  const expect = (v) => new Proxy(new Assertion(v), {
    get(t, p, r) {
      if (typeof p === 'symbol' || p in t) return Reflect.get(t, p, r);
      if (IGNORED.has(p)) return undefined;
      throw new Error(`expect(...).${p} is not supported by kludge's Bruno shim`);
    },
  });

  const test = (name, fn) => {
    touched = true;
    const entry = { name: String(name), pass: true, message: '' };
    out.tests.push(entry);
    const fail = (e) => {
      entry.pass = false;
      entry.message = e && e.message ? e.message : String(e);
    };
    try {
      const r = fn();
      if (r && typeof r.then === 'function') pending.push(r.then(() => {}, fail));
    } catch (e) {
      fail(e);
    }
  };

  const AsyncFunction = (async () => {}).constructor;
  const run = async () => {
    let failed = false;
    for (const [label, code] of segments) {
      let f;
      try {
        f = new AsyncFunction('bru', 'req', 'res', 'test', 'expect', 'require', 'console', 'process', code);
      } catch (e) {
        console.error(`[${label}] ${e && e.stack ? e.stack : e}`);
        failed = true;
        break;
      }
      try {
        await f(bru, req, res, test, expect, require, console, process);
      } catch (e) {
        console.error(`[${label}] ${e && e.stack ? e.stack : e}`);
        failed = true;
        break;
      }
    }
    await Promise.all(pending);
    if (touched) process.stdout.write('\n__KLUDGE_SHIM__ ' + JSON.stringify(out) + '\n');
    if (failed) process.exitCode = 1;
  };
  return { run };
})();
__kludge.run();
