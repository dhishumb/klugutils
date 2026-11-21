"""Ermine SDK for Python: drive a running Ermine over its RPC socket.

Pure standard library. The protocol is JSON-RPC 2.0, one object per line, over a Unix
socket; the reference is docs/RPC.md in the Ermine repository.

    import ermine
    e = ermine.connect()
    e.run(":open -t https://example.com")
    print(e.eval("document.title"))

    @e.command("hello", args=["name"])
    def hello(inv):
        return f"hello {inv.args[0]}"         # shown in the statusbar

    @e.on("tab.url")
    def changed(data):
        print("now at", data["url"])

    e.bind(",h", "hello world")
    e.wait()                                   # serve commands and events until closed
"""

from __future__ import annotations

import json
import os
import queue
import socket
import threading
from dataclasses import dataclass, field
from typing import Any, Callable, Iterable

PROTOCOL_VERSION = 1

ERR_COMMAND = -32000
ERR_NOT_READY = -32001
ERR_CANCELLED = -32002
ERR_NO_SUCH_TAB = -32003


def fnv1a64(data: bytes) -> int:
    h = 0xCBF29CE484222325
    for b in data:
        h ^= b
        h = (h * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return h


def ermine_dir() -> str:
    """Ermine's home directory, by the browser's rule: $ERMINE_DIR, else
    <root>/data/ermine once that folder exists (<root> is $KLUG_HOME, else
    $HOME/.klugutils), else $HOME/.ermine."""
    if os.environ.get("ERMINE_DIR"):
        return os.environ["ERMINE_DIR"]
    home = os.environ.get("HOME", "")
    root = os.environ.get("KLUG_HOME") or (os.path.join(home, ".klugutils") if home else "")
    if root:
        new = os.path.join(root, "data", "ermine")
        if os.path.isdir(new):
            return new
    return os.path.join(home, ".ermine")


def socket_path(directory: str | None = None) -> str:
    """The socket for an Ermine home directory (default: this environment's)."""
    if directory is None and os.environ.get("ERMINE_RPC_SOCKET"):
        return os.environ["ERMINE_RPC_SOCKET"]
    directory = directory or ermine_dir()
    runtime = os.environ.get("XDG_RUNTIME_DIR") or os.environ.get("TMPDIR") or "/tmp"
    return os.path.join(
        runtime, f"ermine-{os.getuid()}", f"{fnv1a64(directory.encode()):016x}.sock"
    )


class RpcError(Exception):
    """The browser answered with an error."""

    def __init__(self, code: int, message: str, data: Any = None):
        super().__init__(message)
        self.code = code
        self.message = message
        self.data = data

    @property
    def messages(self) -> list[dict]:
        if isinstance(self.data, dict):
            return list(self.data.get("messages", []))
        return []


@dataclass
class Invocation:
    """A remote command being invoked: positional `args`, `flags` (True or a value),
    the `count` prefix, the current `tab` and the raw split arguments."""

    name: str
    args: list[str]
    flags: dict[str, Any]
    count: int | None
    tab: dict
    raw_args: list[str] = field(default_factory=list)

    def flag(self, name: str, default: Any = None) -> Any:
        return self.flags.get(name, default)


class Ermine:
    def __init__(self, path: str | None = None):
        self.path = path or socket_path()
        self._sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self._sock.connect(self.path)
        self._file = self._sock.makefile("r", encoding="utf-8")
        self._wlock = threading.Lock()
        self._next_id = 0
        self._pending: dict[int, queue.Queue] = {}
        self._handlers: dict[str, list[Callable]] = {}
        self._commands: dict[str, Callable[[Invocation], Any]] = {}
        self._inbox: queue.Queue = queue.Queue()
        self._closed = threading.Event()
        self._subscribed: set[str] | None = None
        self._reader = threading.Thread(target=self._read_loop, daemon=True, name="ermine-read")
        self._worker = threading.Thread(target=self._work_loop, daemon=True, name="ermine-work")
        self._reader.start()
        self._worker.start()

    # --- plumbing ---------------------------------------------------------------------

    def _send(self, obj: dict) -> None:
        line = json.dumps(obj, ensure_ascii=False) + "\n"
        with self._wlock:
            self._sock.sendall(line.encode("utf-8"))

    def _read_loop(self) -> None:
        try:
            for line in self._file:
                line = line.strip()
                if not line:
                    continue
                try:
                    msg = json.loads(line)
                except ValueError:
                    continue
                if "method" in msg:
                    self._inbox.put(msg)
                else:
                    q = self._pending.pop(msg.get("id"), None)
                    if q is not None:
                        q.put(msg)
        finally:
            self._closed.set()
            self._inbox.put(None)
            for q in list(self._pending.values()):
                q.put({"error": {"code": -32603, "message": "connection closed"}})

    def _work_loop(self) -> None:
        while True:
            msg = self._inbox.get()
            if msg is None:
                return
            method = msg.get("method")
            params = msg.get("params") or {}
            if method == "event":
                for fn in self._handlers.get(params.get("type", ""), []) + self._handlers.get("*", []):
                    try:
                        fn(params.get("data", {}))
                    except Exception as e:  # noqa: BLE001 - a handler must not kill the loop
                        self._safe_message(f"{fn.__name__}: {e}", "error")
            elif method == "command.invoke" and "id" in msg:
                self._invoke(msg["id"], params)

    def _invoke(self, req_id: Any, params: dict) -> None:
        name = params.get("name", "")
        fn = self._commands.get(name)
        if fn is None:
            self._send({"jsonrpc": "2.0", "id": req_id,
                        "error": {"code": -32601, "message": f"{name}: no handler"}})
            return
        inv = Invocation(name, list(params.get("args", [])), dict(params.get("flags", {})),
                         params.get("count"), params.get("tab") or {}, list(params.get("raw_args", [])))
        try:
            result = fn(inv)
        except Exception as e:  # noqa: BLE001
            self._send({"jsonrpc": "2.0", "id": req_id,
                        "error": {"code": -32000, "message": f"{name}: {e}"}})
            return
        messages = []
        if isinstance(result, str):
            messages = [{"level": "info", "text": result}]
        elif isinstance(result, (list, tuple)):
            messages = [m if isinstance(m, dict) else {"level": "info", "text": str(m)} for m in result]
        self._send({"jsonrpc": "2.0", "id": req_id, "result": {"messages": messages}})

    def _safe_message(self, text: str, level: str) -> None:
        try:
            self.message(text, level)
        except Exception:  # noqa: BLE001
            pass

    def call(self, method: str, **params: Any) -> Any:
        """Send a request and return its result (raises RpcError)."""
        if self._closed.is_set():
            raise RpcError(-32603, "connection closed")
        with self._wlock:
            self._next_id += 1
            req_id = self._next_id
        q: queue.Queue = queue.Queue()
        self._pending[req_id] = q
        self._send({"jsonrpc": "2.0", "id": req_id, "method": method, "params": params})
        msg = q.get()
        if "error" in msg and msg["error"] is not None:
            e = msg["error"]
            raise RpcError(e.get("code", -32603), e.get("message", "error"), e.get("data"))
        return msg.get("result")

    def close(self) -> None:
        try:
            self._sock.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass
        self._sock.close()

    def wait(self) -> None:
        """Block until the browser closes the connection (Ctrl-C to stop)."""
        try:
            self._closed.wait()
        except KeyboardInterrupt:
            self.close()

    def __enter__(self) -> "Ermine":
        return self

    def __exit__(self, *exc: Any) -> None:
        self.close()

    # --- methods ----------------------------------------------------------------------

    def version(self) -> dict:
        return self.call("version")

    def run(self, command: str, count: int | None = None) -> list[dict]:
        """Run a command line as if typed after `:`; returns its messages."""
        params = {"command": command}
        if count is not None:
            params["count"] = count
        return self.call("command.run", **params).get("messages", [])

    def tabs(self) -> list[dict]:
        return self.call("tab.list")

    def current(self) -> dict:
        return self.call("tab.current")

    def open(self, url: str | None = None, background: bool = False, related: bool = False,
             window: bool = False, private: bool = False) -> dict | None:
        """Open a tab. `private` (Ermine 2.2, `"private-tabs"` in `version()["features"]`;
        older builds ignore it without `window`) makes it a private tab, which needs no
        `url`."""
        params: dict[str, Any] = {"background": background, "related": related}
        if url is not None:
            params["url"] = url
        if window:
            params["window"] = "new"
        if window or private:
            params["private"] = private
        return self.call("tab.open", **params)

    @staticmethod
    def _tab(index: int | None, id: int | None, pane: int | None = None) -> dict:
        """A tab by `id` (the tab's id) or `index`; `pane` (a pane id) picks the page."""
        if pane is not None:
            return {"pane": pane}
        if id is not None:
            return {"id": id}
        if index is not None:
            return {"index": index}
        return {}

    def close_tab(self, index: int | None = None, id: int | None = None, force: bool = False) -> bool:
        return self.call("tab.close", force=force, **self._tab(index, id)).get("closed", False)

    def focus(self, index: int | None = None, id: int | None = None) -> dict:
        return self.call("tab.focus", **self._tab(index, id))

    def eval(self, code: str, index: int | None = None, id: int | None = None,
             pane: int | None = None) -> Any:
        """JavaScript in a page: `pane`, else the focused pane of the tab (`id`/`index`,
        default the current one)."""
        return self.call("js.eval", code=code, **self._tab(index, id, pane))

    def text(self, **tab: int) -> str:
        return self.call("page.text", **self._tab(tab.get("index"), tab.get("id"), tab.get("pane")))

    def html(self, **tab: int) -> str:
        return self.call("page.html", **self._tab(tab.get("index"), tab.get("id"), tab.get("pane")))

    def selection(self, **tab: int) -> str:
        return self.call("page.selection",
                         **self._tab(tab.get("index"), tab.get("id"), tab.get("pane")))

    # --- panes: a tab holds one or more panes (one page each); ids are pane ids ---------

    @staticmethod
    def _pane_tab(tab: int | None, index: int | None) -> dict:
        if tab is not None:
            return {"tab": tab}
        if index is not None:
            return {"index": index}
        return {}

    def panes(self, tab: int | None = None, index: int | None = None) -> list[dict]:
        """The panes of a tab (by id `tab` or `index`; default the current tab) as
        `{id, tab, url, title, loading, focused, name}`."""
        return self.call("pane.list", **self._pane_tab(tab, index))

    def pane_open(self, url: str | None = None, tab: int | None = None, index: int | None = None,
                  position: str | None = None) -> dict:
        """Open a pane (at `url.default_page` without `url`) in a tab (default the current
        one), `position` `stack` or `master` (default `panes.new_position`); it becomes
        that tab's focused pane. Returns the pane."""
        params: dict[str, Any] = self._pane_tab(tab, index)
        if url is not None:
            params["url"] = url
        if position is not None:
            params["position"] = position
        return self.call("pane.open", **params)

    def pane_close(self, pane: int, force: bool = False) -> bool:
        """Close a pane; the last pane closes its tab."""
        return self.call("pane.close", pane=pane, force=force).get("closed", False)

    def pane_focus(self, pane: int) -> dict:
        """Focus a pane and its tab; returns the pane."""
        return self.call("pane.focus", pane=pane)

    def pane_move(self, pane: int, tab: int | str) -> dict:
        """Move a pane into tab `tab` (an id) or `"new"`; returns the receiving tab."""
        return self.call("pane.move", pane=pane, tab=tab)

    def pane_layout(self, layout: str, tab: int | None = None, index: int | None = None) -> dict:
        """Set a tab's layout: `tile`, `monocle` or `toggle`; returns the tab."""
        return self.call("pane.layout", layout=layout, **self._pane_tab(tab, index))

    def get(self, name: str, url: str | None = None) -> Any:
        params = {"name": name}
        if url is not None:
            params["url"] = url
        return self.call("config.get", **params).get("value")

    def set(self, name: str, value: Any, temp: bool = False, pattern: str | None = None) -> Any:
        params: dict[str, Any] = {"name": name, "value": value, "temp": temp}
        if pattern is not None:
            params["pattern"] = pattern
        return self.call("config.set", **params).get("value")

    def unset(self, name: str, temp: bool = False, pattern: str | None = None) -> Any:
        params: dict[str, Any] = {"name": name, "temp": temp}
        if pattern is not None:
            params["pattern"] = pattern
        return self.call("config.unset", **params).get("value")

    def message(self, text: str, level: str = "info") -> None:
        self.call("message.show", text=text, level=level)

    def ask(self, kind: str, title: str, default: Any = None) -> Any:
        """Ask in the browser (`yesno`, `text`, `alert`); raises RpcError(-32002) if dismissed.
        For a list of choices use `choose`."""
        params: dict[str, Any] = {"kind": kind, "title": title}
        if default is not None:
            params["default"] = default
        return self.call("prompt.ask", **params).get("answer")

    def choose(self, title: str, items: list[str], default: int = 0) -> int:
        """Let the user pick one of `items` in the browser; returns the index (or raises
        RpcError(-32002) if dismissed)."""
        return self.call("prompt.ask", kind="choice", title=title, items=list(items),
                         default=default).get("answer")

    def pick(self, title: str, items: list, default: str = "") -> tuple[str, int | None]:
        """Ask for text with `items` (strings, or dicts `{text, desc, extra}`) as suggestions
        the typed answer filters; returns `(answer, index)`, `index` the item whose text the
        answer is, else None (raises RpcError(-32002) if dismissed)."""
        params: dict[str, Any] = {"kind": "text", "title": title, "items": list(items)}
        if default:
            params["default"] = default
        result = self.call("prompt.ask", **params)
        return result.get("answer"), result.get("index")

    def windows(self) -> list[dict]:
        return self.call("window.list")

    def bookmarks(self, folder: str | None = None) -> list[dict]:
        """Bookmarks as `{url, title, folder, added}`; with `folder`, only those in it and
        its subfolders (`""` is the top level)."""
        params = {} if folder is None else {"folder": folder}
        return self.call("bookmark.list", **params)

    def bookmark_add(self, url: str | None = None, title: str | None = None,
                     folder: str = "", toggle: bool = False) -> dict | None:
        """Bookmark `url` (default: the current page) in `folder` (created if missing).
        Returns the bookmark; None when `toggle` removed an existing one."""
        params: dict[str, Any] = {"folder": folder, "toggle": toggle}
        if url is not None:
            params["url"] = url
        if title is not None:
            params["title"] = title
        return self.call("bookmark.add", **params)

    def quit(self) -> None:
        self.call("quit")

    # --- events ------------------------------------------------------------------------

    def subscribe(self, *types: str) -> None:
        """Receive events (`tab.*`, `pane.*`, `mode.*`, `command`, `message`, `quit`;
        none = all)."""
        wanted = set(types)
        if self._subscribed is not None and (not self._subscribed or wanted <= self._subscribed):
            return
        self._subscribed = set() if not wanted else (self._subscribed or set()) | wanted
        self.call("events.subscribe", types=sorted(self._subscribed))

    def on(self, event_type: str) -> Callable[[Callable], Callable]:
        """Decorator: `@e.on("tab.url")` (or `"tab.*"`, `"*"`); the handler gets the data."""

        def register(fn: Callable) -> Callable:
            self._handlers.setdefault(event_type, []).append(fn)
            self.subscribe(*([] if event_type == "*" else [event_type]))
            return fn

        return register

    # --- remote commands and keys --------------------------------------------------------

    def command(self, name: str | None = None, desc: str = "", args: Iterable[Any] = (),
                count: bool = False, modes: Iterable[str] | None = None,
                maxsplit: int | None = None) -> Callable[[Callable], Callable]:
        """Decorator: register `:name` in the browser. `args` are names (positional) or
        dicts `{"name", "kind": positional|optional|vararg|flag|option, "short", "desc",
        "choices"}`. The handler gets an `Invocation`; a returned string is shown as a
        message."""

        def register(fn: Callable[[Invocation], Any]) -> Callable:
            cmd = name or fn.__name__.replace("_", "-")
            spec: dict[str, Any] = {"name": cmd, "desc": desc or (fn.__doc__ or "").strip(),
                                    "args": [a if isinstance(a, dict) else {"name": a} for a in args],
                                    "count": count}
            if modes is not None:
                spec["modes"] = list(modes)
            if maxsplit is not None:
                spec["maxsplit"] = maxsplit
            self._commands[cmd] = fn
            self.call("command.register", **spec)
            return fn

        return register

    def unregister(self, name: str) -> None:
        self._commands.pop(name, None)
        self.call("command.unregister", name=name)

    def bind(self, key: str, command: str, mode: str = "normal") -> None:
        """Bind `key` to a command line for this session (gone when the script exits)."""
        self.call("keys.bind", key=key, command=command, mode=mode)

    def unbind(self, key: str, mode: str = "normal") -> None:
        self.call("keys.unbind", key=key, mode=mode)


def connect(path: str | None = None) -> Ermine:
    """Connect to the running Ermine (raises FileNotFoundError / ConnectionRefusedError)."""
    return Ermine(path)
