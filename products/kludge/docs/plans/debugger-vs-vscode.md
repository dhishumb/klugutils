# The debugger against VS Code's, feature by feature

Owner, 2026-10-13: "use some of debug stuff that vscode does and see what
can be improved on ... without adding too much bloat."

Inventory taken on v4.5.0 + the v4.6.0 panel work (`crates/kludge-dap`,
`crates/kludge-tab-editor`). "Have" means a key or command exists and
is documented; "wire" means the protocol side exists with no UI.

## Have

| VS Code | kludge |
|---|---|
| Run and Debug: config dropdown, launch.json | `F5` / `<leader> d c` picker: `debug` document + `.vscode/launch.json` (JSONC, variables, interpreter, env, envFile) |
| Continue / step over / into / out / stop | `F5` `F10` `F11` `S-F11` `S-F5` (+ `F8` aliases, `<leader> d c n i o s`) |
| Breakpoints, persisted; conditional / hit count / logpoint | `F9`; `:bpcond` `:bphit` `:bplog` `:bpinfo` (ex commands) |
| Exception breakpoints (Breakpoints view) | `<leader> d x` filter picker |
| Call stack with threads | Stack pane, `t` / `]` / `[` threads, `Enter` retargets scopes |
| Variables (scopes) | Variables pane, flat, `s` next scope, `y` / `Y` |
| Watch | Watches pane, `n e d`, persisted |
| Debug console output | Output pane - a stock viewer since 4.6.0 (search, select, yank) |
| Current-line marker, stop focuses the editor | yes, from any tab |

## Gaps that matter, cheap first

| # | VS Code | Cost | Why it earns its place |
|---|---|---|---|
| 1 | **Evaluate on hover** | tiny: `DapSession::evaluate` exists (watches use it) | `<leader> d e`: the word under the cursor (or the visual selection) evaluated in the top frame, result on the status line; `a` from there adds it as a watch. The hover is the thing one does most while stopped. |
| 2 | **Debug console REPL** | small | In the Output pane `:` opens a one-line prompt, `Enter` evaluates in `repl` context, the expression and result append to the output. History `k`. |
| 3 | **Pause** (F6) and **Restart** (Ctrl+Shift+F5) | tiny: `DapCommand::Pause` exists; `dap_last_launch` is kept | `<leader> d h` pause (halt), `<leader> d r` restart = terminate then relaunch the same config. |
| 4 | **Exception widget** | small | On a `Stopped { reason: exception }`: the event's `description` / `text` (and `exceptionInfo` when the adapter supports it) into the Output and the panel title, not just `stopped (Exception)`. |
| 5 | **Run to cursor** | small | `<leader> d u`: a one-shot breakpoint at the cursor line, continue, removed on the next stop. |
| 6 | **Expand structured variables** | medium: `variables_reference` is carried, children never fetched (`Variable` doc: "v2") | `l` / `Enter` on a row with children fetches them (one `variables` request) and indents them under it; `h` collapses. The most used action in VS Code's Variables view; without it a dict or object is one line. |
| 7 | **Set value** | small, after 6 | `c` on a variable row prompts, `setVariable` (when `supportsSetVariable`). |
| 8 | **Attach** (`request: attach`, debugpy `connect` / `listen`) | medium: the actor sends `launch` only; the import skips attach with "not supported yet" | A uvicorn `--reload` worker or a remote `debugpy --listen` is attach, not launch. The handshake already allows `attach` for js-debug children; the request type comes from the config. |

## Parked (bloat, or rare for this owner)

Inline values at line end (a render cost on every stopped frame; the
`g l` blame text is the pattern if ever wanted), `preLaunchTask` /
tasks.json, compounds, data / function breakpoints, step back /
reverse, disassembly, loaded scripts, a debuggee terminal for stdin
programs (`console: integratedTerminal` - needs the inline pty),
multi-session trees, "run without debugging" (that is the inline
terminal).

## Slices

- **A (one minor):** 1 evaluate at cursor, 2 REPL line, 3 pause +
  restart, 4 exception text, 5 run to cursor. No new state beyond a
  prompt and a one-shot breakpoint; no new dependencies.
- **B (one minor):** 6 expandable variables, 7 set value, 8 attach.
