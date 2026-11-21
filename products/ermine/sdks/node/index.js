// Ermine SDK for Node: drive a running Ermine over its RPC socket (JSON-RPC 2.0, one
// object per line, Unix socket). Reference: docs/RPC.md in the Ermine repository.
//
//   const { connect } = require("ermine-sdk");
//   const e = await connect();
//   await e.run(":open -t https://example.com");
//   console.log(await e.eval("document.title"));
//   e.command("hello", { args: ["name"] }, (inv) => `hello ${inv.args[0]}`);
//   e.on("tab.url", (data) => console.log("now at", data.url));
//   await e.bind(",h", "hello world");

"use strict";

const fs = require("fs");
const net = require("net");
const os = require("os");
const path = require("path");
const { EventEmitter } = require("events");

const PROTOCOL_VERSION = 1;
const ERR_COMMAND = -32000;
const ERR_NOT_READY = -32001;
const ERR_CANCELLED = -32002;
const ERR_NO_SUCH_TAB = -32003;

function fnv1a64(buf) {
  let h = 0xcbf29ce484222325n;
  for (const b of buf) {
    h ^= BigInt(b);
    h = (h * 0x100000001b3n) & 0xffffffffffffffffn;
  }
  return h;
}

/**
 * Ermine's home directory, by the browser's rule: $ERMINE_DIR, else
 * <root>/data/ermine once that folder exists (<root> is $KLUG_HOME, else
 * $HOME/.klugutils), else $HOME/.ermine.
 */
function ermineDir() {
  if (process.env.ERMINE_DIR) return process.env.ERMINE_DIR;
  const home = process.env.HOME || "";
  const root = process.env.KLUG_HOME || (home ? path.join(home, ".klugutils") : "");
  if (root) {
    const dir = path.join(root, "data", "ermine");
    try {
      if (fs.statSync(dir).isDirectory()) return dir;
    } catch (_) {
      // not migrated
    }
  }
  return path.join(home, ".ermine");
}

/** The socket for an Ermine home directory (default: this environment's). */
function socketPath(dir) {
  if (!dir && process.env.ERMINE_RPC_SOCKET) {
    return process.env.ERMINE_RPC_SOCKET;
  }
  dir = dir || ermineDir();
  const runtime = process.env.XDG_RUNTIME_DIR || process.env.TMPDIR || "/tmp";
  const hash = fnv1a64(Buffer.from(dir, "utf8")).toString(16).padStart(16, "0");
  return path.join(runtime, `ermine-${os.userInfo().uid}`, `${hash}.sock`);
}

class RpcError extends Error {
  constructor(code, message, data) {
    super(message);
    this.name = "RpcError";
    this.code = code;
    this.data = data;
  }
  /** Statusbar messages a failed command produced. */
  get messages() {
    return (this.data && this.data.messages) || [];
  }
}

const OWN_EVENTS = new Set(["close", "error", "newListener", "removeListener"]);

class Ermine extends EventEmitter {
  constructor(socket) {
    super();
    this._sock = socket;
    this._buf = "";
    this._nextId = 0;
    this._pending = new Map();
    this._commands = new Map();
    this._subscribed = null;
    this.closed = false;
    socket.setEncoding("utf8");
    socket.on("data", (chunk) => this._onData(chunk));
    socket.on("close", () => {
      this.closed = true;
      for (const [, p] of this._pending) {
        p.reject(new RpcError(-32603, "connection closed"));
      }
      this._pending.clear();
      super.emit("close");
    });
    socket.on("error", (e) => super.emit("error", e));
    // Subscribe to browser events lazily, when a listener for one is added.
    super.on("newListener", (type) => {
      if (!OWN_EVENTS.has(type)) {
        this._subscribe(type).catch((e) => super.emit("error", e));
      }
    });
  }

  /** Connect to the running Ermine. */
  static connect(socket) {
    return new Promise((resolve, reject) => {
      const sock = net.createConnection(socket || socketPath());
      sock.once("connect", () => resolve(new Ermine(sock)));
      sock.once("error", reject);
    });
  }

  _onData(chunk) {
    this._buf += chunk;
    let i;
    while ((i = this._buf.indexOf("\n")) >= 0) {
      const line = this._buf.slice(0, i).trim();
      this._buf = this._buf.slice(i + 1);
      if (!line) continue;
      let msg;
      try {
        msg = JSON.parse(line);
      } catch {
        continue;
      }
      if ("method" in msg) {
        this._onRequest(msg);
      } else {
        const p = this._pending.get(msg.id);
        if (p) {
          this._pending.delete(msg.id);
          if (msg.error) {
            p.reject(new RpcError(msg.error.code, msg.error.message, msg.error.data));
          } else {
            p.resolve(msg.result === undefined ? null : msg.result);
          }
        }
      }
    }
  }

  _send(obj) {
    this._sock.write(JSON.stringify(obj) + "\n");
  }

  async _onRequest(msg) {
    const params = msg.params || {};
    if (msg.method === "event") {
      super.emit(params.type, params.data || {});
      super.emit("*", params.type, params.data || {});
      return;
    }
    if (msg.method === "command.invoke" && msg.id !== undefined) {
      const fn = this._commands.get(params.name);
      if (!fn) {
        this._send({ jsonrpc: "2.0", id: msg.id, error: { code: -32601, message: `${params.name}: no handler` } });
        return;
      }
      const inv = {
        name: params.name,
        args: params.args || [],
        flags: params.flags || {},
        count: params.count ?? null,
        tab: params.tab || {},
        rawArgs: params.raw_args || [],
        flag(name, def) {
          return name in this.flags ? this.flags[name] : def;
        },
      };
      try {
        const result = await fn(inv);
        let messages = [];
        if (typeof result === "string") {
          messages = [{ level: "info", text: result }];
        } else if (Array.isArray(result)) {
          messages = result.map((m) => (typeof m === "string" ? { level: "info", text: m } : m));
        }
        this._send({ jsonrpc: "2.0", id: msg.id, result: { messages } });
      } catch (e) {
        this._send({ jsonrpc: "2.0", id: msg.id, error: { code: ERR_COMMAND, message: `${params.name}: ${e && e.message ? e.message : e}` } });
      }
    }
  }

  /** Send a request; resolves with the result, rejects with RpcError. */
  call(method, params = {}) {
    if (this.closed) {
      return Promise.reject(new RpcError(-32603, "connection closed"));
    }
    const id = ++this._nextId;
    return new Promise((resolve, reject) => {
      this._pending.set(id, { resolve, reject });
      this._send({ jsonrpc: "2.0", id, method, params });
    });
  }

  close() {
    this._sock.end();
    this._sock.destroy();
  }

  /** Resolves when the browser closes the connection. */
  wait() {
    return new Promise((resolve) => (this.closed ? resolve() : super.once("close", resolve)));
  }

  // --- methods ---------------------------------------------------------------------------

  version() {
    return this.call("version");
  }
  async run(command, count) {
    const params = { command };
    if (count !== undefined) params.count = count;
    return (await this.call("command.run", params)).messages || [];
  }
  tabs() {
    return this.call("tab.list");
  }
  current() {
    return this.call("tab.current");
  }
  open(url, opts = {}) {
    const { background = false, related = false, window = false } = opts;
    // `private` is the RPC parameter's name; `priv` is the older spelling, still accepted.
    const isPrivate = opts.private ?? opts.priv ?? false;
    // A private tab (Ermine 2.2, "private-tabs" in `version().features`; older builds
    // ignore `private` without `window`) needs no url.
    const params = { background, related };
    if (url != null) params.url = url;
    if (window) params.window = "new";
    if (window || isPrivate) params.private = isPrivate;
    return this.call("tab.open", params);
  }
  async closeTab(tab = {}, force = false) {
    return (await this.call("tab.close", { ...tab, force })).closed;
  }
  focus(tab) {
    return this.call("tab.focus", tab);
  }
  /** JavaScript in a page: `{pane}`, else the focused pane of the tab (`{id}`/`{index}`). */
  eval(code, tab = {}) {
    return this.call("js.eval", { code, ...tab });
  }
  text(tab = {}) {
    return this.call("page.text", tab);
  }
  html(tab = {}) {
    return this.call("page.html", tab);
  }
  selection(tab = {}) {
    return this.call("page.selection", tab);
  }
  // Panes: a tab holds one or more panes (one page each). `tab` is a tab id or {index}.
  _paneTab(tab) {
    if (tab === undefined || tab === null) return {};
    return typeof tab === "number" ? { tab } : { ...tab };
  }
  /** The panes of a tab (default the current one). */
  panes(tab) {
    return this.call("pane.list", this._paneTab(tab));
  }
  /** Open a pane in a tab (default the current one); it becomes that tab's focused pane. */
  paneOpen({ url, tab, position } = {}) {
    const params = this._paneTab(tab);
    if (url !== undefined) params.url = url;
    if (position !== undefined) params.position = position;
    return this.call("pane.open", params);
  }
  /** Close a pane; the last pane closes its tab. */
  async paneClose(pane, force = false) {
    return (await this.call("pane.close", { pane, force })).closed;
  }
  /** Focus a pane and its tab. */
  paneFocus(pane) {
    return this.call("pane.focus", { pane });
  }
  /** Move a pane into tab `tab` (an id) or "new"; resolves with the receiving tab. */
  paneMove(pane, tab) {
    return this.call("pane.move", { pane, tab });
  }
  /** Set a tab's layout: "tile", "monocle" or "toggle". */
  paneLayout(layout, tab) {
    return this.call("pane.layout", { ...this._paneTab(tab), layout });
  }
  async get(name, url) {
    const params = { name };
    if (url !== undefined) params.url = url;
    return (await this.call("config.get", params)).value;
  }
  async set(name, value, { temp = false, pattern } = {}) {
    const params = { name, value, temp };
    if (pattern !== undefined) params.pattern = pattern;
    return (await this.call("config.set", params)).value;
  }
  async unset(name, { temp = false, pattern } = {}) {
    const params = { name, temp };
    if (pattern !== undefined) params.pattern = pattern;
    return (await this.call("config.unset", params)).value;
  }
  message(text, level = "info") {
    return this.call("message.show", { text, level });
  }
  async ask(kind, title, def) {
    const params = { kind, title };
    if (def !== undefined) params.default = def;
    return (await this.call("prompt.ask", params)).answer;
  }
  /** Let the user pick one of `items`; resolves with the index (rejects when dismissed). */
  async choose(title, items, def = 0) {
    return (await this.call("prompt.ask", { kind: "choice", title, items, default: def })).answer;
  }
  /** Ask for text with `items` (strings or `{text, desc?, extra?}`) as suggestions the typed
   * answer filters; resolves with `{answer, index}`, `index` the item whose text the answer
   * is, else null (rejects when dismissed). */
  async pick(title, items, def) {
    const params = { kind: "text", title, items };
    if (def !== undefined) params.default = def;
    const r = await this.call("prompt.ask", params);
    return { answer: r.answer, index: r.index ?? null };
  }
  windows() {
    return this.call("window.list");
  }
  /** Bookmarks as `{url, title, folder, added}`; with `folder`, those in it and below. */
  bookmarks(folder) {
    return this.call("bookmark.list", folder === undefined ? {} : { folder });
  }
  /** Bookmark `url` (default: the current page) in `folder` (created if missing);
   * resolves with the bookmark, or null when `toggle` removed an existing one. */
  bookmarkAdd({ url, title, folder = "", toggle = false } = {}) {
    const params = { folder, toggle };
    if (url !== undefined) params.url = url;
    if (title !== undefined) params.title = title;
    return this.call("bookmark.add", params);
  }
  quit() {
    return this.call("quit");
  }

  // --- events ----------------------------------------------------------------------------

  async _subscribe(type) {
    if (this._subscribed !== null && (this._subscribed.size === 0 || this._subscribed.has(type))) {
      return;
    }
    if (type === "*") {
      this._subscribed = new Set();
    } else {
      this._subscribed = this._subscribed || new Set();
      this._subscribed.add(type);
    }
    await this.call("events.subscribe", { types: [...this._subscribed] });
  }

  // --- remote commands and keys ------------------------------------------------------------

  /**
   * Register `:name`. `spec`: {desc, args: [name | {name, kind, short, desc, choices}],
   * count, modes, maxsplit}. `handler(inv)` may return a string (shown as a message),
   * a list of messages, or a promise of either.
   */
  async command(name, spec, handler) {
    if (typeof spec === "function") {
      handler = spec;
      spec = {};
    }
    const params = {
      name,
      desc: spec.desc || "",
      args: (spec.args || []).map((a) => (typeof a === "string" ? { name: a } : a)),
      count: !!spec.count,
    };
    if (spec.modes) params.modes = spec.modes;
    if (spec.maxsplit !== undefined) params.maxsplit = spec.maxsplit;
    this._commands.set(name, handler);
    await this.call("command.register", params);
  }
  async unregister(name) {
    this._commands.delete(name);
    await this.call("command.unregister", { name });
  }
  /** Bind `key` to a command line for this session (gone when the script exits). */
  bind(key, command, mode = "normal") {
    return this.call("keys.bind", { key, command, mode });
  }
  unbind(key, mode = "normal") {
    return this.call("keys.unbind", { key, mode });
  }
}

function connect(socket) {
  return Ermine.connect(socket);
}

module.exports = { Ermine, RpcError, connect, socketPath, fnv1a64, PROTOCOL_VERSION,
  ERR_COMMAND, ERR_NOT_READY, ERR_CANCELLED, ERR_NO_SUCH_TAB };
