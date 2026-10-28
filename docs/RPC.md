# Ermine RPC

Scripts talk to a running Ermine over a Unix socket speaking JSON-RPC 2.0, one JSON object
per line. The browser is the server; `ermine-cli`, the SDKs and a second `ermine URL`
process are clients. The `ermine-rpc` crate holds the types, the socket rule and a
blocking Rust client; the Python and Node SDKs replicate the same rule and method names.

This is protocol version 1 (`protocol` in the `version` result, `PROTOCOL_VERSION` in
`ermine-rpc` and both SDKs). Everything on this page is part of the interface Ermine keeps
stable from 1.0.0; `docs/INTERFACES.md` says what may change within a version and how a
breaking change is made.

## Socket

1. `$ERMINE_RPC_SOCKET` if set, else
2. `<runtime>/ermine-<uid>/<hash>.sock` with `<runtime>` = `$XDG_RUNTIME_DIR`, else
   `$TMPDIR`, else `/tmp`, and `<hash>` the FNV-1a 64-bit hash (16 lowercase hex digits)
   of the UTF-8 bytes of the Ermine home directory (`$ERMINE_DIR`, else `~/.ermine`).

One socket per home directory, so a test profile under another `ERMINE_DIR` gets its own.
The directory is mode 0700 and the socket 0600; there is no token, file permissions are
the access control (as in qutebrowser). `ermine-cli socket` prints the path. The browser
binds the socket before Chromium initializes and removes it on quit; a stale file (no
listener behind it) is replaced on the next start.

## Framing

Requests: `{"jsonrpc":"2.0","id":1,"method":"tab.open","params":{"url":"https://x"}}\n`.
Responses: `{"jsonrpc":"2.0","id":1,"result":{...}}` or
`{"jsonrpc":"2.0","id":1,"error":{"code":-32000,"message":"...","data":{...}}}`.
Requests without `id` are notifications (no reply). The browser sends notifications too
(events, see below) and, once a client registered a command, requests of its own; a
client reads lines and tells them apart by the presence of `method`.

qutebrowser's IPC JSON (`{"args": [...], "target_arg": ..., "protocol_version": 1}`) is
accepted on the same socket and treated as `instance.open`.

Error codes: the JSON-RPC ones (`-32700` parse, `-32600` invalid request, `-32601`
unknown method, `-32602` invalid params, `-32603` internal) plus `-32000` a command
reported an error (`data.messages` lists what it said), `-32001` the browser is still
starting, `-32002` a prompt was dismissed, `-32003` no such tab or window.

## Methods

Tabs are identified by `id` (the Chromium browser id, stable for the tab's life, unique
across windows) or `index` (1-based in the active window, negative counts from the end);
a method that takes a tab and gets neither uses the current tab. Naming a tab by `id` in
another window makes that window the active one.

| Method | Params | Result |
|---|---|---|
| `version` | | `{ermine, chromium, cef, protocol, socket}`; `chromium` is the full version (`156.0.8078.48`) |
| `command.run` | `command` (the line as typed after `:`), `count?` | `{messages: [{level, text}]}`; error `-32000` with the same `data` when the command reported an error |
| `instance.open` | `urls: []`, `commands: []`, `cwd?`, `target?` | what a second `ermine URL...` does: opens per `new_instance_open_target` (`tab`, `tab-bg`, `tab-silent`, `tab-bg-silent`, `window`, `private-window`), relative file paths against `cwd`, raises the window unless silent, runs the `:commands`; `{messages}` |
| `config.get` | `name`, `url?` (apply per-site overrides for this URL) | `{name, value}` |
| `config.set` | `name`, `value` (a string is parsed like `:set` does, any other JSON is taken as the typed value), `pattern?`, `temp?` | `{name, value}` |
| `config.unset` | `name`, `pattern?`, `temp?` | `{name, removed, value}` |
| `tab.list` | | `[tab]` for every window, active window first |
| `tab.current` | | `tab` |
| `tab.open` | `url`, `background?`, `related?`, `window?: "new"`, `private?` | `tab` (`null` for a new window) |
| `tab.close` | tab, `force?` | `{closed}` |
| `tab.focus` | tab | `tab` (and raises its window) |
| `js.eval` | `code`, tab | the value of the expression (DevTools `Runtime.evaluate`, by value); a thrown error is `-32603` |
| `page.text` / `page.html` / `page.selection` | tab | string |
| `message.show` | `text`, `level?` (`info`, `warning`, `error`) | `null` |
| `prompt.ask` | `kind` (`yesno`, `text`, `alert`, `choice`), `title`, `default?`, `items?` (for `choice`) | `{answer}` once answered (`choice`: the index, plus `item`); `-32002` when dismissed |
| `command.register` | `name`, `desc?`, `args?: [{name, kind?, short?, desc?, choices?}]` (`kind`: `positional` default, `optional`, `vararg`, `flag`, `option`), `count?`, `modes?`, `maxsplit?` | `{name}`; the command exists until the connection closes; built-in names are refused |
| `command.unregister` | `name` | `{name}` |
| `keys.bind` | `key`, `command` (a command line), `mode?` (`normal`) | `{key, mode, command}`; session-only, removed when the connection closes |
| `keys.unbind` | `key`, `mode?` | `{key, mode}` |
| `events.subscribe` | `types?: []` (empty = all; `tab.*` matches every `tab.` event) | `null` |
| `events.unsubscribe` | | `null` |
| `window.list` | | `[{id, active, private, tabs, current}]` |
| `bookmark.list` | `folder?` (only that folder and its subfolders) | `[bookmark]` in file order |
| `bookmark.add` | `url?` (default: the current page), `title?` (default: the page title, or empty with `url`), `folder?` (a path like `Work/Jira`, created when missing; default the top level), `toggle?` | `bookmark`, or `null` when `toggle` removed an existing one; `-32000` with qutebrowser's text (`Bookmark already exists!`) |
| `window.raise` | | `null` |
| `quit` | | `null` |

A `tab` is `{index, id, window, url, title, loading, pinned, current, private}`. A
`bookmark` is `{url, title, folder, added}`: `folder` `""` is the top level, `added` is
RFC 3339 (`""` when unknown).

## Remote commands

After `command.register`, typing `:name args` (or a key bound to it, or `command.run`)
makes the browser parse the arguments against the registered spec and send the client a
request:

```
{"jsonrpc":"2.0","id":3,"method":"command.invoke","params":{"name":"hello",
 "args":["world"],"flags":{"loud":true},"raw_args":["world","-l"],"count":null,"tab":{...}}}
```

`flags` holds `true` for a flag and the string for an option. The client answers
`{"result":{"messages":[{level,text}]}}` (shown in the statusbar) or an error (shown as an
error). A `command.run` whose command line invoked remote commands waits for their
answers and returns everything they said, so `ermine-cli :hello world` prints the reply.

## Startup scripts

`startup = ["python3 ~/.ermine/config.py", "node ~/.ermine/config.js"]` in `config.toml`
runs each entry once the first tab exists, with `ERMINE_RPC_SOCKET` and `ERMINE_DIR` in
the environment. Any executable works; the SDKs find the socket from that variable. A
script that keeps running keeps its commands and bindings alive; stdout lines show as
messages, stderr lines as errors, and a non-zero exit is reported.

## SDKs

- Rust: the `ermine-rpc` crate (`Client::connect()?`, `call`, `run`, `next_message`).
- Python: `sdks/python/ermine.py` (standard library only; `ermine.connect()`, decorators
  `@e.command(...)`, `@e.on("tab.url")`, `e.bind(...)`, `e.wait()`).
- Node: `sdks/node` (`await connect()`, `e.command(...)`, `e.on("tab.url", ...)`,
  `await e.bind(...)`, `await e.wait()`).

Asynchronous methods (`js.eval`, `page.*`, `prompt.ask`) answer when the value arrives;
other requests on the same connection are not blocked.

## Events

After `events.subscribe` the browser sends notifications
`{"jsonrpc":"2.0","method":"event","params":{"type":"tab.url","data":{...}}}`:

| Type | Data |
|---|---|
| `tab.opened`, `tab.focused` | `tab` |
| `tab.closed` | `{id}` |
| `tab.url` | `{id, url}` |
| `tab.title` | `{id, title}` |
| `tab.loading` | `{id, loading}` |
| `mode.entered` | `{mode}` |
| `mode.left` | `{mode, new_mode}` |
| `command` | `{text, count}` for every command line run (keys, `:`, RPC, userscripts) |
| `message` | `{level, text}` for every statusbar message |
| `quit` | `{}` |

## ermine-cli

```
ermine-cli :open -t https://example.com     # run a command line
ermine-cli https://example.com              # open like a second `ermine URL` would
ermine-cli tabs | current | open URL [-b] | close [N|id:ID] | focus N|id:ID
ermine-cli bookmarks [FOLDER]               # folder, url, title per line
ermine-cli eval 'document.title' | text | html | selection
ermine-cli get tabs.position | set tabs.position bottom [-t]
ermine-cli message 'hi' [-e|-w] | ask yesno|text 'Title' [default]
ermine-cli events [tab.* command ...]       # stream events as lines until interrupted
ermine-cli call METHOD '{"json": "params"}' # raw
ermine-cli version | socket
```

`--json` prints raw results; `-s PATH` picks a socket. Exit status 0, 1 when the browser
reported an error, 2 for usage or connection errors.
