# Debug sets: one workspace per app, debuggers attached (8.0.0)

Asked by Pluck (pluck-a2) for the owner, whose words: "i like the
separate workspace since its more cleaner and readable. if we are doing
by workspace all of them could have debuggers attached by default. user
could turn them off if they wanted" and "when call moves or stops from
one workspace to another kludge switches workspaces and stops at the
given checkpoint". The CLI and keys below were sent to Pluck
2026-11-11 as a contract (Pluck 3.25.0 builds on them, gated on
`kludge --version` >= 8.0.0): change a name only with a message to
Pluck first.

Flow: Pluck opens a Ply tab in session `debug`; Issei starts the apps
(debugpy / node listening); Pluck runs `kludge debug --set <name> --app
...` on the left of that tab.

## The CLI

`kludge debug --set <name> [--app <app>=<root>:<port>:<adapter>]...`

- Parsed from the right: `<adapter>` after the last `:`, `<port>`
  before it, the rest is the root (may hold `:`). `<app>`: `[a-z0-9_-]+`
  any case, lowercased, unique in the set. `<adapter>`: `debugpy` |
  `node`. Root absolute or relative to the client's cwd (canonical, must
  be a directory). Port 1..65535. Any of these wrong: exit 2, one line
  `kludge: debug: <why>`.
- A new attached session (like `kludge --tab editor`), the Editor in
  front, the set opened in it: a `ClientMsg::OpenTab` target on the
  editor (`debug-set:<json>` or a new `ClientMsg` - builder's choice,
  protocol bump either way) carrying `{name, apps: [{app, root, port,
  adapter}]}`.
- No `--app`: the set's remembered apps (below); an unknown set: exit 2
  `kludge: debug: no debug set `x` (there are: ...)`.
- `kludge debug vscode [dir]` (existing) keeps working; `--set` is a
  flag, not a verb clash. `kludge debug --help` lists both. Completions:
  `--set` offers remembered set names, `--app` the remembered apps of
  the set on the line.
- Exit codes after the session runs are the session's (0); a failure to
  start is 1.

## In the Editor

**One workspace per app.** A debug set is a list of `DebugApp { app,
root, port, adapter, enabled }`, each bound to an editor workspace
named `<set>/<app>` (its own buffers, splits, explorer root = the app's
root). Exactly one is in front; switching saves the one left and loads
the other (the existing `workspace_save` / `workspace_load` machinery;
a dirty buffer survives a switch - it lives in `SharedDocs`).

**One debugger per app.** Each app gets its own `DapManager` (the
editor holds `Vec<AppDebugger>` while a set is open; the single
`dap` stays for normal F5 use outside a set). Attach config per adapter:
- `debugpy`: `{type: "debugpy" (python adapter), request: "attach",
  connect: {host: "127.0.0.1", port}, justMyCode: false?}` - reuse the
  existing attach path (`launch_env_tests::attach_request_is_sent_as_attach`)
  and `pathMappings` none (local).
- `node`: the existing js-debug path with `request: attach`, `port`,
  `address: 127.0.0.1` (parent/child sessions as today).
Stopping / turning off is `disconnect { terminateDebuggee: false }` -
the app keeps running (already the attach rule).

**Breakpoints** stay per file (`editor/breakpoints`, unchanged). Each
app's debugger gets the breakpoints of files under its root (the
longest root prefix wins when roots nest; 8.14: apps that share that
root - one folder run two ways, each its own process and port - all
get them). A file under no root: the
breakpoint is kept and sent nowhere; status line `breakpoint kept: <file>
is under no app of set <name>`. A toggle in any workspace goes to the
owning app's debugger whatever workspace is in front.

**Stops switch workspaces.** Every app debugger is polled (all, not
just the front one - the `poll` rule in kludge-core). A `Stopped` from
app B while A is in front: switch to B's workspace and open the stopped
frame's file at its line (the existing stop handling, in B). Two stops
within `STOP_COALESCE` (250 ms) of each other, or a stop while another
app is already stopped and in front: stay, and the status line reads
`also stopped: <app> at <file>:<line> - <leader> d g goes there`
(latest one; `<leader> d g` jumps to it and clears it). The debug panel
(variables, stack, output) shows the front workspace's debugger.

**Keys** (no Alt / Ctrl / capitals; the guards hold):
- `<leader> w 1`..`9`: switch to the set's Nth workspace (outside a set:
  the Nth workspace by name, the `<leader> w n / p` order - pick one
  meaning and document it; within a set, set order).
- `<leader> d d`: turn this workspace's debugger off (disconnect,
  breakpoints kept in the store) / back on (attach again).
- `<leader> d g`: go to the other stopped app.
- All in `LEADER_TREE`, the which-key sheet, Here tables, help sections,
  and `help_reference.md` (regenerated; its test).

**The header.** While a set is open the editor's top line (where the
workspace / file tabs show today - builder picks the least disruptive
spot, one row) lists `1 api [attached]  2 web [stopped]  3 worker
[off]` - states `attached` / `stopped` / `off` / `waiting` /
`failed` - the front one highlighted. ASCII only; a glyph-guard screen.

**Reattach.** A debugger whose connection drops (the app restarted)
goes `waiting` and tries to attach again every `REATTACH_EVERY` (1 s,
backing off to 5 s) while enabled; on success it re-sends the
breakpoints. No Pluck call needed. `off` never retries. Retries run on
the runtime, never the session thread; the test drives the retry with
an injected clock / a channel, never sleeps.

**Remembered per name.** KV `editor/debug_sets` (key = set name):
`{v: 1, name, apps: [{app, root, port, adapter, enabled}], front: app}`;
each app's workspace is the existing workspace row `<set>/<app>`
(buffers, splits, cursors). Saved on every change of apps / enabled /
front and on checkpoint. `kludge debug --set x` with `--app` values
overrides roots / ports / adapters by app name, adds new apps, and keeps
remembered apps not given? -> **drops** them from this run's set (Pluck
passes the apps it started) but keeps their workspace rows.

## Not in scope

Launching apps (Issei does), remote hosts, more adapters than debugpy
and node, a set spanning sessions.

## Tests

- CLI parse (pure): the right-to-left split, a root with `:`, every
  usage error and its line, the remembered-set path, unknown set.
- Two fake DAP adapters (the existing python fake-adapter pattern in
  `debug_flow_tests`, TCP listeners on 127.0.0.1:0 in the test's temp
  dir; skip without python3): a set of two apps attaches both; a
  breakpoint in app B's file goes only to B's adapter; B stops while A
  is in front -> B's workspace in front at the line; two stops ->
  status line + `<leader> d g`; `<leader> d d` disconnects with
  `terminateDebuggee: false` and the adapter process stays; the adapter
  closing and reopening the port -> `waiting` -> reattached with the
  breakpoints re-sent (gated on state the test controls).
- Remembered set: open, change splits, close, reopen by name -> same
  workspaces / buffers / enabled flags.
- Keys: `<leader> w 2`, the which-key rows, help rows, `no_capital_bindings`,
  `no_bare_space_bindings`.
- Glyph guard: `editor:debug-set-header` (a set of three, states mixed).
- Two live clients rule: two sessions each with its own set do not share
  debuggers (DapManager stays per session).

## 8.15.0: the entry file and "the app ended" (2026-12-09)

A contract with Pluck (its debug route over Issei); the old argv stays
valid.

- `kludge debug --set <name> --app <app>=<root>:<port>:<adapter>...
  [--entry <app>=<file>]...`: `--entry` repeatable, the file absolute
  or relative to that app's root; an `--entry` for an app no `--app`
  names is exit 2, one line. A missing file is not an error: the set
  opens and the status line names it. The front app opens its entry
  file in the editor (the `:e` path, so its grammar's colours), the
  debug panel up in its waiting state. No entry: the explorer at the
  root with the keys, the panel, and one line naming `l` / `Enter` /
  `:e <path>` and `F9` (`<leader> d b`).
- `kludge debug --set <name> --ended <app> [--reason <text> | --reason
  -]`: hands the reason to the RUNNING session that has the set open
  (`-` reads stdin, 64 KiB read, one ASCII line of at most 300 kept).
  Never starts a server, a session or a window. Exit 0 delivered, 1 no
  running session has the set open (or no such app; one stderr line), 2
  usage. `ClientMsg::DebugSetEnded` over the control connection,
  protocol 27; the server waits up to 2 s for the set to appear.
- Per app the header, the panel and the status line tell the states
  apart: `[waiting]` (`waiting for api to listen on 127.0.0.1:5678`),
  `[attached]`, `[ended: <reason>]` / `[failed]`. Once ended, the
  reattach retry stops for that app until `<leader> d d` twice.

### Relaunch, close, and no held port (rehearsal fixes)

Every call below is a control call: it never starts a server, a
session or a window, and it reaches only a RUNNING session holding the
set (the server waits up to 2 s for the set to appear, as for
`--ended`).

- `kludge debug --set <name> --relaunch --app
  <app>=<root>:<port>:<adapter>... [--entry <app>=<file>]...`: the
  session(s) holding the set replace each named app's spec (root, port
  and adapter; the port may differ), clear `ended` / `failed` / `off`,
  close the app's old connection and attach now - waiting, and retried
  while it waits, until the port listens. Apps not named are left
  alone; an app named with the spec it has and attached is left alone
  too. A new root drops the app's remembered workspace and entry (as
  below); `--entry` shows that file. The new spec is remembered.
  `ClientMsg::DebugSetRelaunch { set, open }` (`open` = the
  `DebugSetOpen` JSON of the `debug-set:` target), reply
  `DebugSetRelaunched { sessions }`. Exits: 0 with stdout `debug set
  <name>: relaunched in session N`; 1 when no session holds the set, an
  app it lacks is named, or no server runs (one stderr line `kludge:
  debug: ...`); 2 usage (`--relaunch` without an `--app`, with
  `--ended` / `--close`); 3 protocol mismatch.
- `kludge debug --set <name> --close`: ends every session holding the
  set. Each first disconnects its debuggers and closes their sockets
  (the word on the board, taken within 1 s), then ends as `kludge --end`
  ends one: its attached client gets `Quit 0` and exits, so the pane it
  ran in closes. `ClientMsg::DebugSetClose { set }`, reply
  `DebugSetClosed { sessions }`. Exits: 0 with stdout `debug set
  <name>: ended session N[, M]`; 1 none holds it / no server; 2 usage
  (`--close` with `--app`, `--entry`, `--reason`, `--ended` or
  `--relaunch`); 3 protocol mismatch.
- `--ended` exits 3 on a protocol mismatch too.
- **A protocol mismatch is one plain line on every entry point**:
  `kludge: the running server is 8.14.0 and this is 8.15.0; run: kludge
  server restart` (an older server's wording without its version: `the
  running server speaks protocol vN and this is X (vM); run: kludge
  server restart`). Interactive entry points (`kludge`, `kl <tab>`,
  `kludge debug --set ...` opening a set) exit 1; the control calls
  above exit 3. Never a color-eyre report.
- **No held port.** Kludge never keeps a program's debug connection
  past its use, so debugpy's adapter (which holds `--listen`'s port
  while a client is connected) lets it go: the connection is
  disconnected and closed when the program's adapter says `terminated`
  / `exited`, on `--ended`, on `--close`, and when the session ends. A
  detached session (its pane gone) still hears all of these. A client
  leaving lets nothing go: the session stays attached to the running
  apps, as in 8.14, so a client back (`kludge --attach <id>`, a new pane
  on the set) finds them attached with their breakpoints (K5).
- **Putting a closed pane back.** `kludge debug --set <name> --join
  [--app ...] [--entry ...]` attaches this terminal to the session that
  holds the set when no client has it (`kludge --attach <id>`'s path: its
  debuggers and breakpoints as they are). A session holding it with a
  client: one line naming it, exit 1. No session holds it, or no server
  runs: it opens the set exactly as `--set` with the same words does. So
  a launcher whose Kludge pane was closed runs `--join` in the new pane
  and never needs the session id. An older Kludge does not know
  `--join` (exit 2 `unknown flag`).
- **A set name reused with another root** drops the app's remembered
  workspace when it holds a buffer or an explorer outside the new root,
  and the old root's entry; a `--entry` given in this call is always
  shown, so `F9` sets a breakpoint the app owns.
