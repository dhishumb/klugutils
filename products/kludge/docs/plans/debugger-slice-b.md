# Debugger slice B: expandable variables, set a value, attach configs

The second slice of `docs/plans/debugger-vs-vscode.md` (items 6-8). No
new dependencies, no new pane, no new config key. Keys are lowercase
(`docs/plans/no-capital-keybinds.md`); each gets a Here row, a
`help_sections` row and a guide line.

## 6. Expandable variables - `l` / `Enter`, `h`

The Variables pane shows a tree, not a flat list. `dap_variables:
Vec<Variable>` becomes `dap_var_rows: Vec<VarRow>`:

```rust
struct VarRow {
    var: Variable,     // name, value, ty, variables_reference (+ evaluate_name)
    depth: u8,         // 0 = a scope member
    container: i64,    // the variablesReference the row came from (setVariable needs it)
    expanded: bool,
    more: Option<usize>, // a `... N more` tail row: not a variable
}
```

- `l` / `Enter` on a row with `variables_reference > 0` and not
  expanded: `DapSession::variables(ref)` (one request; the same ref
  pending is not sent twice), kept in `dap_var_children_rx: Vec<(i64,
  Receiver)>` and drained in `poll`. The answer is inserted right after
  the row at `depth + 1`, the row marked expanded. Past 200 children
  the rest are one `... N more` row (ASCII), not expandable. `Enter` on
  an expanded row collapses it.
- `h` on an expanded row collapses it (its descendants - every
  following row with a greater depth - go); on any other row with
  `depth > 0` the cursor moves to the parent row; at depth 0 nothing.
- A scope switch (`s`), a new stop, a frame change (`Enter` in the
  Stack pane) rebuild the list flat, as today. The cursor index is
  clamped.
- Rendering: `depth * 2` spaces, then `+ ` (collapsed, has children),
  `- ` (expanded), `  ` (leaf); then `name = value :type` as now, the
  value cut to the width. `y` copies `name = value` of the row, `Y`
  every shown row with its indent.
- `Variable` gains `evaluate_name: Option<String>` (the DAP
  `evaluateName`); `a` on a row adds it (else the name) as a watch
  (`persist_watches`, the `d a` path), status `watch added: <expr>`.
  Not on a `... N more` row.

The scope's `variables_reference` is each depth-0 row's `container`;
a child's `container` is its parent's `variables_reference`.

## 7. Set a value - `c`

`c` on a variable row (not a `... more` row) while stopped opens a
one-line prompt on the pane's bottom row, as the Watches `n` prompt
does (`VarEditPrompt { buf, cursor, row }`, prefilled with the row's
value; `Esc` cancels, `Enter` sends). `Enter`:
`DapSession::set_variable(container, name, value)` ->
`DapCommand::SetVariable { variables_reference, name, value, result_tx:
oneshot<Result<Variable, String>> }` -> the `setVariable` request; the
response's `value` / `type` / `variablesReference` replace the row's
(an expanded row collapses first: its children are stale), then
`refresh_watches` (their values may have moved) and status `<name> =
<value>`. An error: status `<name>: <adapter message>` (Error) and an
`!! error` line in the Output.

The adapter must say `supportsSetVariable` in its `initialize`
response. The actor keeps it next to `supports_exception_info` and
sends it to the editor as `DapEvent::Capabilities { set_variable: bool
}` right after `ExceptionFilters` (the editor keeps `dap_caps`). Without
it `c` is one status line: `dap: this adapter cannot set variables`.
The pane title lists `c set` only when it can.

## 8. Attach configs

A `[[launch]]` entry (and an imported launch.json configuration) can
be an attach:

```toml
[[launch]]
name    = "uvicorn (attach)"
adapter = "debugpy"
request = "attach"            # default "launch"
[launch.extra]
connect = { host = "localhost", port = 5678 }
justMyCode = false
```

- `LaunchConfig` gains `#[serde(default, skip_serializing_if =
  "LaunchRequest::is_launch")] pub request: LaunchRequest` (`Launch` |
  `Attach`, lowercase in TOML). `launch_args` puts the config's request
  in `"request"`; the rest of the body is built as now (adapters ignore
  what does not apply). The actor's bootstrap sends that command after
  `initialize` (`next_after_initialize`), and `DapCommand::Launch` does
  too. The handshake already matches `launch` or `attach`.
- **Stopping an attach session must not kill the program.** The actor
  remembers the request kind; `DapCommand::Terminate` sends `disconnect
  { terminateDebuggee: false }` for an attach (VS Code's default), `true`
  for a launch as today. `<leader> d r` (restart) on an attach
  disconnects and attaches again.
- `pre_launch` runs for both (an attach may want to start the server
  first).
- debugpy: `connect` (the program runs `debugpy.listen(port)` or
  `python -m debugpy --listen port`), `listen` (debugpy's adapter waits
  for `python -m debugpy --connect host:port`; the status stays
  `attaching...` until the program connects), `processId`,
  `pathMappings`, `justMyCode` all flow through `extra` as they are.
  The `Initializing` state reads `attaching...` for an attach
  (`dap_last_launch.request`), `initializing adapter...` otherwise.
- **launch.json import** (`vscode::convert_one`): `request: "attach"`
  converts with `request = Attach` instead of the "not supported yet"
  skip; the type table is the same. debugpy attach gets no `program`
  default (the launch default `${file}` is launch only). A `processId` /
  `pid` of `${command:pickProcess}` is still skipped: "pickProcess is
  not supported; set processId to a pid". Everything else passes
  through `extra`. The picker row carries ` attach` after the name (next
  to ` .vscode` when both). `kludge debug vscode` prints `request =
  "attach"` on those entries (serde does it) and the skipped reasons
  drop the attach line.
- `DEFAULT_DEBUG_TOML` gets the commented attach example above; the
  config crate's CLAUDE.md and the dap CLAUDE.md name the field.

## Keys and docs

Variables pane Here table (`EDITOR_DAP_VARIABLES_HERE`): `l / Enter`
expand (or collapse), `h` collapse / parent, `c` set the value, `a`
watch. The pane's focused title: `... | l expand | h collapse | c set |
a watch | y copy | ...` (`c set` only with the capability). The debug
`help_sections` rows. Guide `docs/guides/editor.md`: the "Variables"
sentence of the debugger section (expand / set / watch) and a new
"Attaching to a running program" paragraph with the TOML above and the
two debugpy forms; `crates/kludge-tab-editor/CLAUDE.md` debugger
section ("While stopped (slice B)"); `crates/kludge-dap/CLAUDE.md`
(`request`, the disconnect rule, `Capabilities`, `setVariable`,
`evaluateName`); `docs/guides/config.md` if it lists `[[launch]]` keys.

## Tests

A new `dap_slice_b_tests.rs` in the editor crate on the slice A fake
pattern (a Python fake adapter over stdio; `skipped: no python3`). The
fake's `scopes` answers Locals ref 100; `variables` 100 -> `x = 42`
(leaf), `d = {...} :dict` (ref 101, evaluateName `d`), `big = [...]`
(ref 102); 101 -> `k1 = 1`, `k2 = {...}` (ref 103); 102 -> 300 items;
`setVariable` echoes `{ value: <new>, type: "int" }` (name `boom` fails);
`initialize` says `supportsSetVariable` unless launched with
`fakeNoSet`; `attach` is answered like `launch` and records the
command; `disconnect` records `terminateDebuggee`.

- `expand_a_variable_fetches_its_children_and_h_collapses` (`l` on `d`:
  `k1` / `k2` at depth 1 with `- `/`+ ` markers; `l` on `k2` nests;
  `h` on `k1` moves to `d`; `h` on `d` drops both; one `variables`
  request per expand).
- `a_large_child_list_is_capped` (200 rows + `... 100 more`).
- `a_scope_switch_rebuilds_the_list_flat`.
- `set_value_updates_the_row_and_the_watches` (`c`, type, `Enter`; the
  row reads the new value; a watch on `x` refreshed; `boom` -> Error
  status + `!! error`).
- `set_value_needs_adapter_support` (`fakeNoSet` launch: status line,
  no request).
- `a_variable_row_becomes_a_watch` (`a` on `d` -> watch `d`).
- `an_attach_config_sends_attach_and_stop_disconnects_without_killing`
  (a `request = "attach"` entry: the fake saw `attach`, not `launch`;
  the title read `attaching...` before the stop; S-F5 sent `disconnect`
  with `terminateDebuggee: false`).
- `help_here_lists_expand_set_and_watch`.
- kludge-dap: `launch_env_tests::attach_request_is_sent_as_attach`
  (`launch_args`), `vscode::tests::attach_configs_convert` (debugpy
  `connect`, `listen`, node `port`; `${command:pickProcess}` skipped with
  the reason; no `program` default), a `DEFAULT_DEBUG_TOML` parse that
  still yields no entries.
- kludge-core `debug_cmd` test: an attach configuration prints
  `request = "attach"`.
- Glyph guard: the Variables screen with an expanded row and the `c`
  prompt open (`editor:debug-variables`).

## Gate

The usual four plus zero warnings (dev and release). `CHANGELOG.md`
`[Unreleased]` `### Added` (three bullets) and a `### Changed` line for
the launch.json import no longer skipping attach. No measurement: no
per-render work is added (an expand is one request on a key).

## What shipped

All three items, as above, with these differences:

- **`program` is optional** (`#[serde(default)]`). The attach example
  has none, and `program` was a required key: without the default the
  plan's TOML did not parse. An empty program is already left out of
  the request.
- **Row text** keeps today's order, `name :type = value` (the plan's
  "`name = value :type` as now" - the pane drew the type first).
- **The `c` prompt** edits in place (`Left` / `Right` / `Home` / `End`,
  `Backspace` / `Delete`, a paste's first line) and lets the debug
  F-keys through, as the REPL line does (the Watches prompt swallows
  them); leaving the panel closes it. `c` while not stopped says `dap:
  set a value needs a stopped program`. The Output line of a failed set
  is `!! error   set <name> -> <message>`.
- **Attach labels**: the panel title reads `debug | attaching...` (a
  launch keeps `debug | initializing`), the Variables and Stack
  placeholders `attaching...`, and `F5` meanwhile `dap: still attaching
  - S-F5 (or <leader> d s) stops it`.
- **pickProcess** is matched as any `${command:...}` containing `pick`
  (case-insensitive) in `processId` / `pid`: VS Code's node uses
  `PickProcess`, Go `pickGoProcess`, CodeLLDB `pickMyProcess`. delve
  attach also gets no `${fileDirname}` program default (launch only,
  like debugpy's `${file}`).
- **`kludge debug vscode`** prints through its own `Printed` struct, not
  `LaunchConfig`'s serde, so `request` was added there (left out for a
  launch) and an attach with no program prints no `program = ""`.
- **The fake adapter**: `initialize` comes before `launch`, so it cannot
  read `fakeNoSet` from the launch; the `fake-noset` entry passes
  `--no-set` in `adapter_args` instead. `setVariable` fails on the
  *value* `boom` (not a variable named `boom`), so the Locals stay `x`,
  `d`, `big`. `attach` / `disconnect` are checked from the trace's sent
  lines (`Fx::sent`), as slice A does.
- The pane title counts the scope's members (depth 0), not every row.
  A scope's own members are not capped at 200 (only an expansion is).
- `render_dap_variables` and the Variables key arm moved to
  `dap_vars.rs`; `lib.rs` is smaller than before. The `Y` entry in
  `key_scan::CAPITAL_ALLOW` moved with it. `d a` and the pane's `a`
  share `dap_push_watch`.
- Not verified against a real debugpy (attach `connect` / `listen`,
  `setVariable`): the tests use the fake adapter only.
