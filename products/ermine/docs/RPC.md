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
   of the UTF-8 bytes of the Ermine home directory: `$ERMINE_DIR` when set, else
   `<root>/data/ermine`, whether or not it exists (`<root>` is `$KLUG_HOME` when set and
   not empty, else `$HOME/.klugutils`), never `$HOME/.ermine`.

The socket's name follows the home directory (it changed when `~/.ermine` moved to
`~/.klugutils/data/ermine`), so a client must find the directory by this rule; the Rust, Python and Node SDKs and
`ermine-cli` do (`ermine-cli socket` prints the path).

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

A client must read what the browser sends: once 64 MiB of replies and events wait for a
client that does not read, the browser closes its connection, and a request
line longer than 16 MiB closes it too. Reconnect to go on.

qutebrowser's IPC JSON (`{"args": [...], "target_arg": ..., "protocol_version": 1}`) is
accepted on the same socket and treated as `instance.open`.

Error codes: the JSON-RPC ones (`-32700` parse, `-32600` invalid request, `-32601`
unknown method, `-32602` invalid params, `-32603` internal) plus `-32000` a command
reported an error (`data.messages` lists what it said), `-32001` the browser is still
starting (since 3.10, `search.results`, `instance.open`, `tab.open`, `pane.open`,
`command.run` and `window.raise` asked before Chromium is up wait for it instead), `-32002` a prompt was dismissed, `-32003` no such tab, pane or window.

## Methods

A window has tabs, and a tab has one or more panes, each showing one page (the pane
model, `docs/INTERFACES.md`). Methods that act on "the page" act on the tab's focused
pane unless they are given a `pane`.

- A **tab** is named by `id`, its tab id (a counter starting at 1, unique across windows,
  stable for the tab's life), or by `index` (1-based in the active window, negative counts
  from the end). A method that takes a tab and gets neither uses the current tab. The
  `pane.*` methods name the tab `tab` instead of `id`. Naming a tab by id in another window
  makes that window the active one.
- A **pane** is named by `pane`, its pane id (a counter starting at 1, unique across
  windows, stable for the pane's life, also while it is discarded and when it loads
  again). Naming a pane in another window makes that window the active one.
- A **discarded** pane (`tabs.discard.after`, `:tab-discard`, a restored session's
  background tabs) has no page loaded; it is listed with `discarded: true` and keeps its
  id, URL and title. `pane.focus`, `tab.focus` or `:tab-select` load it again. `js.eval`
  and `page.*` on it answer `-32602` ("pane N is discarded") instead of loading it.
- Tab ids and pane ids are separate: a pane id where a tab id is expected names no tab
  (`-32003`), even when it is the id of a pane in that tab.

| Method | Params | Result |
|---|---|---|
| `version` | | `{ermine, chromium, cef, protocol, socket, features, hidden, store, chromium_stable?}`; `features` (since 2.2) lists what the build can do, for clients to check instead of comparing versions: `private-tabs` (`tab.open` takes `private` for a tab, see there), `single-window` (the `window.single` setting exists), `search-results` (since 3.9: `search.results` and `search.summary`), `hidden-start` (since 3.10: `ermine --hidden`, see `docs/INTERFACES.md`) and `search-answers` (since 3.11: both answer the page's `answers`); a name stays once listed, and a build without the key has neither; `chromium` is the full version (`156.0.8078.88`); `store` (since 2.0) is `{state, error}`, `state` `open`, `closed` (`error` says why) or `opening` (the store opens while Chromium starts; `install.sh` waits for it after an upgrade); `chromium_stable` (since 1.5, once the daily update check has an answer, `chromium.update_check.enabled`) is `{latest, checked, behind, message}`: the newest Chrome stable release for the platform (`chromium` when none is newer), the Unix time of the check, whether Ermine's Chromium is behind, and the statusbar text for it (`null` when current); `hidden` (since 3.10) is `true` while an Ermine started `ermine --hidden` has not been shown: it serves RPC without a window, the first request for its UI (`instance.open`, `tab.open`, `pane.open`, `window.raise`, `tab.focus`, `pane.focus`, `prompt.ask`, a `command.run` that does not quit) shows it first, and unused it quits after 5 minutes |
| `command.run` | `command` (the line as typed after `:`), `count?` | `{messages: [{level, text}]}`; error `-32000` with the same `data` when the command reported an error |
| `instance.open` | `urls: []`, `commands: []`, `cwd?`, `target?` | what a second `ermine URL...` does: opens per `new_instance_open_target` (`tab`, `tab-bg`, `tab-silent`, `tab-bg-silent`, `window`, `private-window`), relative file paths against `cwd`, raises the window unless silent, runs the `:commands`; `{messages}` |
| `config.get` | `name`, `url?` (apply per-site overrides for this URL) | `{name, value}` |
| `config.set` | `name`, `value` (a string is parsed like `:set` does, any other JSON is taken as the typed value), `pattern?`, `temp?` | `{name, value}` |
| `config.unset` | `name`, `pattern?`, `temp?` | `{name, removed, value}` |
| `tab.list` | | `[tab]` for every window, active window first, then the others in the order they were opened |
| `tab.current` | | `tab` |
| `tab.open` | `url`, `background?`, `related?`, `window?: "new"`, `private?` | `tab` (`null` for a new window). `private` (since 2.2, feature `private-tabs`) opens a private tab, here or with `window` in a new window, and `url` may then be left out (`url.default_page`); before 2.2 it applied only with `window` and was ignored without. Under `window.single`, `window: "new"` opens a tab (the answer is still `null`) |
| `tab.close` | tab, `force?` | `{closed}`; every pane of the tab closes |
| `tab.focus` | tab, or `name` | `tab` (and raises its window). `name` (since 3.13) picks a tab by its name (`tab-rename`): the exact name, else the one name equal to it in any case, starting with it or containing it, in that order, in the active window and then the others; names that match equally well are `-32602` (the message lists them), none `-32003` |
| `js.eval` | `code`, tab, `pane?`, `timeout_ms?` | the value of the expression in `pane`, else in the tab's focused pane (DevTools `Runtime.evaluate`, by value, in the page's own JavaScript world: its globals, not Ermine's, which live in an isolated world); a thrown error is `-32603`, a discarded pane `-32602`. Since 3.13 a page that has not answered after `timeout_ms` (default 15000, 100 to 600000) is `-32603` with `data: {timeout: true}` and a message that says whether the page engine is not responding |
| `page.text` / `page.html` / `page.selection` | tab, `pane?`, `timeout_ms?` | string, from `pane` or the tab's focused pane; `timeout_ms` as for `js.eval` |
| `pane.list` | `tab?` (or `index?`) | `[pane]` of that tab (default the current one), in layout order: masters, then the stack |
| `pane.open` | `url?` (default `url.default_page`), `tab?` (or `index?`), `position?` (`stack` or `master`; default `panes.new_position`) | `pane`; it becomes its tab's focused pane, and the current tab stays current |
| `pane.close` | `pane`, `force?` | `{closed}`; the last pane closes its tab (refused for a pinned tab without `force`) |
| `pane.focus` | `pane` | `pane`; its tab becomes current and its window is raised |
| `pane.move` | `pane`, `tab` (a tab id in the pane's window, or `"new"`; or `index`) | `tab` that received the pane, which becomes current, as `:pane-move` does; a tab left without panes closes; moving into its own tab, or `"new"` for a tab's only pane, is `-32602` |
| `pane.layout` | `tab?` (or `index?`), `layout` (`tile`, `monocle` or `toggle`) | `tab` |
| `message.show` | `text`, `level?` (`info`, `warning`, `error`) | `null` |
| `prompt.ask` | `kind` (`yesno`, `text`, `alert`, `choice`), `title`, `default?`, `items?` (for `choice`: strings; for `text`: suggestions listed in the completion panel and filtered as the answer is typed, as `gM` filters folders: strings or `{text, desc?, extra?}`) | `{answer}` once answered (`choice`: the index, plus `item`; `text` with `items`: plus `index`, the item whose `text` is the answer, or `null`); `-32002` when dismissed |
| `command.register` | `name`, `desc?`, `args?: [{name, kind?, short?, desc?, choices?}]` (`kind`: `positional` default, `optional`, `vararg`, `flag`, `option`), `count?`, `modes?`, `maxsplit?` | `{name}`; the command exists until the connection closes; built-in names are refused |
| `command.unregister` | `name` | `{name}` |
| `keys.bind` | `key`, `command` (a command line), `mode?` (`normal`), `if_unbound?` (bind only when nothing binds the key in that mode yet: a default, `config.toml`, `:bind` or another script) | `{key, mode, command, bound}`; session-only, removed when the connection closes; with `if_unbound` on a bound key, `bound` is `false`, `command` is what the key runs and nothing changes |
| `keys.unbind` | `key`, `mode?` | `{key, mode}` |
| `events.subscribe` | `types?: []` (empty = all; `tab.*` matches every `tab.` event, `pane.*` every `pane.` event) | `null` |
| `events.unsubscribe` | | `null` |
| `window.list` | | `[{id, active, private, private_tabs, tabs, current}]`: the active window, then the others in the order they were opened (by `id`). Since 2.2 privacy belongs to tabs: `private_tabs` counts the window's private tabs (among `tabs`), and `private` is true when it has no others |
| `bookmark.list` | `folder?` (only that folder and its subfolders) | `[bookmark]` in file order |
| `bookmark.add` | `url?` (default: the current page), `title?` (default: the page title, or empty with `url`), `folder?` (a path like `Work/Jira`, created when missing; default the top level), `toggle?` | `bookmark`, or `null` when `toggle` removed an existing one; `-32000` with qutebrowser's text (`Bookmark already exists!`) |
| `window.raise` | | `null` |
| `search.results` | `url` (an http(s) results page, e.g. `https://www.google.com/search?q=rust+lifetimes`), `timeout_ms?` (for the results, default 8000, 1000 to 20000) | since 3.9 (feature `search-results`): Ermine loads `url` out of sight (no tab, no pane, no history entry, no focus; the profile's cookies) and reads it as text: `{id, status, results: [{title, url, site, snippet}], summary: null, summary_pending, answers}`. `status` is `ok` (up to 10 results, in page order, ads and feature blocks left out), `consent` (a cookie consent page), `captcha` (Google's "unusual traffic"), `signin`, `unrecognised` (a page the reader does not know), `timeout`, `failed` (no view could be made) or `cancelled` (a newer `search.results` took its place: one hidden page at a time). With `ok` and `summary_pending`, the page stays open for its AI Overview: ask `search.summary` with `id`. Answered as soon as there are results; the page closes once the overview is final or it is not a results page, and lives at most `timeout_ms` + 14 s. A result's `url` is its address, or, where the page holds no other (Google's results since December 2026), Google's own redirect to it (`https://www.google.com/goto?url=…`, an opaque token), which leads there as a click on the page would; `site` is then the host or the name the page shows for it (`rust-lang.org`, `Reddit · r/rust`). The same holds for an overview's sources. The reader is `crates/ermine-app/src/js/serp.js`, written for Google's results page and tested on sanitised copies of real ones. `answers` (since 3.11, feature `search-answers`; an older Ermine has no key) is what the page answers above the results, read as information, never images: at most 4 blocks in page order, each `{kind, title, source?, more?}` (`more`, since 3.11.1, is `true` when the page can show more of the block than it holds yet, e.g. a five-row copy of a league table beside a "More standings" button; a later reading, `search.summary`'s, may bring the rest; since 3.11.2 also a day's match list Google cuts short behind a scripted "See more", whose other games are not in the page and never read) and by `kind`: `table` with `rows` (arrays of cell strings; a row may have fewer or more cells than the header) and `columns?` (the header; absent when the table has none), `list` with `items`, `facts` with `facts` (`[label, value]` pairs) or `text` with `text` (lines joined with `\n`); `source` is `{title, url, site}` when the block quotes a page (a knowledge panel's description). Read so far: a sports schedule's match cards (a table), one game's card (3.11.1: facts `Game`, `When`) and a league's standings (tables; a column of numbers keeps its numbers), the weather (facts, and the days ahead as a table), a currency conversion and a clock (text), a knowledge panel's description (text), its `Label: value` rows (facts) and opening hours (table). A block of an unknown shape is left out; a failure there never changes `results`. Answered with the results as the page holds them then (a block counts once the page is parsed past it); `search.summary` answers them again as the last reading found them, which may hold a block, or more rows, that came later. Empty `[]` for a page that is not a results page |
| `search.summary` | `id` (from `search.results`), `timeout_ms?` (how long to wait, default 10000, at most 20000; 0 answers at once) | `{id, status, summary, answers}` (`answers` since 3.11, as in `search.results`, the page's last reading; `[]` for `gone`): `ok` with `summary` `{text, sources: [{title, url, site}]}` (the AI Overview's text, lines joined with `\n`, and the links it cites), `none` (the page has no overview), `pending` (not final within the wait; ask again) or `gone` (no such search, or its answer is over a minute old) |
| `quit` | | `null` |

A `tab` is `{index, id, window, url, title, loading, discarded, pinned, current, private,
name, layout, pane_count, panes}`: `url`, `title`, `loading` and `discarded` are its
focused pane's, `private` says whether it is a private tab (since 2.2 a tab's own; before,
its window's; every pane of a private tab is private, and so is one `pane.open` adds),
`name`
is its `:tab-rename` name or `null`, `layout` is `tile` or `monocle`, and `panes` lists
its panes as `pane` objects. A `pane` is `{id, tab, url, title, loading, focused, name,
discarded}`: `id` is the pane id, `tab` its tab's id, `focused` whether it is the tab's
focused pane, `name` its `:pane-rename` name or `null` and `discarded` whether its page is
unloaded (it loads when shown). A
`bookmark` is `{url, title, folder, added, key}`: `folder` `""` is the top level, `added` is
RFC 3339 (`""` when unknown), `key` (since 1.18) its own `:bookmark-jump` key or `null`.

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
  `@e.command(...)`, `@e.on("tab.url")`, `e.bind(...)`, `e.wait()`; panes with
  `e.panes()`, `e.pane_open()`, `e.pane_close()`, `e.pane_focus()`, `e.pane_move()`,
  `e.pane_layout()`, and `pane=` on `eval`/`text`/`html`/`selection`).
- Node: `sdks/node` (`await connect()`, `e.command(...)`, `e.on("tab.url", ...)`,
  `await e.bind(...)`, `await e.wait()`; panes with `e.panes()`, `e.paneOpen()`,
  `e.paneClose()`, `e.paneFocus()`, `e.paneMove()`, `e.paneLayout()`, and `{pane}` on
  `eval`/`text`/`html`/`selection`).

Asynchronous methods (`js.eval`, `page.*`, `prompt.ask`) answer when the value arrives;
other requests on the same connection are not blocked.

## Events

After `events.subscribe` the browser sends notifications
`{"jsonrpc":"2.0","method":"event","params":{"type":"tab.url","data":{...}}}`:

| Type | Data |
|---|---|
| `tab.opened`, `tab.focused` | `tab` |
| `tab.closed` | `{id}` (tab id) when the tab left the list: closed, or emptied by `pane.move`/`:pane-move`/`:tab-merge` |
| `tab.url` | `{id, pane, url}`: `id` the tab, `pane` the pane whose page changed |
| `tab.title` | `{id, pane, title}` |
| `tab.loading` | `{id, pane, loading}` |
| `pane.opened` | `{tab, pane}` for every new pane, the first pane of a new tab included (after its `tab.opened`) |
| `pane.closed` | `{tab, pane}` for every pane that closed, the panes of a closed tab included (before its `tab.closed`) |
| `pane.focused` | `{tab, pane}` when a tab's focused pane changed (a click, `:pane-focus`, a new, closed or moved pane) |
| `mode.entered` | `{mode}` |
| `mode.left` | `{mode, new_mode}` |
| `command` | `{text, count}` for every command line run (keys, `:`, RPC, userscripts) |
| `message` | `{level, text}` for every statusbar message |
| `security.warning` | `{id, tab, pane, url, host, kind, reason}` when a warning page (`ermine://warning`) replaced a page: `kind` is `list`, `lookalike`, `signin` or `clipboard`, `url` the page stopped, `host` the host the check was about, `reason` a sentence |
| `quit` | `{}` |

## ermine-cli

```
ermine-cli :open -t https://example.com     # run a command line
ermine-cli https://example.com              # open like a second `ermine URL` would
ermine-cli tabs | current | open URL [-b] | close [N|id:ID] | focus N|id:ID|name:LABEL
ermine-cli panes [N|id:ID] | pane-open [URL] [-t N|id:ID] [-m] | pane-close ID [-f]
ermine-cli pane-focus ID | pane-move ID N|id:ID|new   # ID: a pane id from `panes`
ermine-cli bookmarks [FOLDER]               # folder, url, title per line
ermine-cli eval 'document.title' | text | html | selection
ermine-cli get tabs.position | set tabs.position bottom [-t]
ermine-cli message 'hi' [-e|-w] | ask yesno|text 'Title' [default]
ermine-cli events [tab.* command ...]       # stream events as lines until interrupted
ermine-cli call METHOD '{"json": "params"}' # raw
ermine-cli version | socket
```

`--json` prints raw results; `-s PATH` picks a socket; `--timeout SECS` (since 3.13)
bounds the wait for the answer (`0`: none): by default `eval`, `text`, `html` and
`selection` wait 20 s (and ask the browser for `timeout_ms` a second shorter, so its error,
which says why, comes first), `ask`, `events` and `call` for ever, the rest 60 s. Exit
status 0, 1 when the browser reported an error (a page that did not answer in time
included), 2 for usage or connection errors and when Ermine itself did not answer in
time. `focus name:LABEL` (since 3.13) is `tab.focus` with `name`.
