# A debugger stop reaches the session from any tab; the DB view pages 100 keys

Owner report (2026-10-11): "What if I am using two tabs - I debug an
endpoint using HTTP. When the HTTP hits the debug, does it transfer?
Right now I am on VS Code; verify that process, I am close to moving
this to my daily driver." And: "The database view shows chunks. It will
just get larger if I open more repos. Such things should only load a
minimum amount, say 100, with an option of more."

## Diagnosis

- `App::poll_async` (`crates/kludge-core/src/app.rs:1328`) polls **only
  the active tab**: `self.tabs[self.active].poll()`. The editor drains
  its debugger events in `Tab::poll` (`drain_dap_events`), so while the
  HTTP tab is in front a `stopped` event sits in the channel: the
  breakpoint hit is invisible until the user switches back, and nothing
  brings the Editor forward. The same holds for an HTTP response that
  lands while the Editor is in front (the HTTP tab's `poll` merges it),
  for Git's background ops, for the Notes vault sync.
- `App::run` (`app.rs:1414`) takes a pending `TabAction` from the
  active tab only, so even a tab that wanted to post "bring me forward"
  from an async event could not.
- The editor's `DapEvent::Stopped` arm (`crates/kludge-tab-editor/src/lib.rs:7012`)
  opens the debug panel and seeks the buffer, but posts no action.
- The DB view already pages: `KEYS_PAGE = 200` (`crates/kludge-tab-db/src/lib.rs:58`),
  `M` loads the next page, the Entries title says `(M to load more)`.
  Only the page size is above what the owner asked for. The table list
  shows a count and the bytes per table from one `tables_with_stats`
  query (a `GROUP BY` over the rows' lengths, on a blocking task); that
  stays.

## Design

### Every built tab polls; actions come from any built tab (kludge-core)

- `App::poll_async`: poll every **built** tab (`built_mut`, the lazy
  slots skipped), the active one's result deciding the redraw as today.
  A background tab's `true` is ignored for the redraw (an idle editor
  with a live debug session returns `true` every loop; it must not keep
  the HTTP tab repainting at 10 Hz) **except** when it leaves a pending
  action behind, which `run` picks up next (below) and which stamps
  `last_change` itself.
- `App::run`: take pending actions from every built tab, the active one
  first, then the others in order; perform each (one per tab per loop
  is enough). The comment there already says actions are drained every
  tick because some are queued async; now the queue is every tab's.
- `Tab::poll` doc (`kludge-tab-api`): "called once per app-loop
  iteration for every built tab, in front or not; return `true` only
  for work this tab shows", and a line on the action route.
- Guard: `diet_tests` has a redraw-count measurement and
  `measure_idle_redraws_with_the_modal_open`; add a test that a
  background tab returning `true` from `poll` does not make
  `poll_async` return `true` (a probe tab like `lazy_tab_tests` uses),
  and that its pending action is performed by the loop code path
  (factor the action pickup into a method `App::take_tab_actions` /
  `perform_pending_actions(fe)` so a test can call it with `NoTty`).

### The editor brings itself forward on a stop (kludge-tab-editor)

- In `apply_dap_event`'s `Stopped` arm: `self.pending_action =
  Some(TabAction::ActivateTab("Editor".into()))` (the shell's
  `activate_named` is a no-op when the Editor is already in front).
  `pending_action` is a single slot: if one is already pending (an
  installer `SuspendAndRun` cannot coincide with a stop; an
  `OpenInEditorTab` posted by a key could), keep the existing one -
  only fill an empty slot.
- Stepping (`F10` / `F11`) also fires `Stopped`, with the Editor already
  in front: harmless.
- `Terminated` / `Exited` post nothing: the session ends where the user
  is.
- The `?` Here / help text for the debugger ("F5 ...") gets a line:
  "a breakpoint hit brings the Editor forward from any tab".

### The DB view pages 100 keys (kludge-tab-db)

- `KEYS_PAGE = 100`. Update every mention of 200 *keys* (not the
  vector top-K cap of 200): `lib.rs:14`, the help rows at `lib.rs:1715`
  and `lib.rs:2952`, `crates/kludge-tab-db/CLAUDE.md:25` and `:50`,
  `docs/guides/db.md:92`, `docs/guides/keybindings.md:573`, `README.md:1294`
  and `:1346`. The Entries title keeps `| N entries (M to load more)`.
- Tests that assume 200 (`queue_page`, the paging tests) follow the
  constant; use `KEYS_PAGE` where a literal 200 is in a test.

## Verification: a real adapter process, end to end

A fake DAP adapter speaking the stdio protocol, as a Python 3 script the
test writes to its temp dir (`python3` is on the owner's machines; when
`python3` is not on `PATH` the test prints `skipped: no python3` and
returns - say so in the test's doc comment). The script, ~80 lines:
read `Content-Length:` framed JSON from stdin; answer every request with
`success: true` (`initialize` -> capabilities `{}` then an
`initialized` event; `launch` -> ok; `setBreakpoints` -> `breakpoints`
verified at the asked lines; `configurationDone` -> ok, then 200 ms
later a `stopped` event `{ reason: "breakpoint", threadId: 1,
allThreadsStopped: true }`; `threads` -> one thread `main`;
`stackTrace` -> one frame at the file + the breakpoint line; `scopes`
-> one `Locals` scope with `variablesReference: 1`; `variables` ->
`[{ name: "x", value: "42", variablesReference: 0 }]`; `disconnect` /
`terminate` -> ok then exit). Read `crates/kludge-dap/src/manager.rs`
(the handshake at `:1209`-`:1500`, `launch_args`, the request helpers
at `:1656`-`:1950`) and `server.rs` for the exact framing and which
fields the actor reads before writing the script.

`kludge-core`, a new `#[cfg(test)] mod debug_flow_tests` (or inside
`config_reload_tests`' neighbourhood): `a_breakpoint_hit_in_the_editor_brings_it_forward_from_the_http_tab`

1. `test_services_with(config)` whose hub's `debug` document has one
   `[[launch]]`: `name = "fake"`, `adapter = "fake"` (any name not in
   the TCP list - `adapter_transport` returns stdio), `program =
   "<temp>/app.py"`, `adapter_command = "python3"`, `adapter_args =
   ["<temp>/fake_dap.py"]`. Find how a test puts a `debug` document in
   the hub (`ConfigHub::with_config` + `store().save("debug", ..)` then
   `reload`, or whatever `config_hub::tests` does for documents).
2. `test_app`; open `<temp>/app.py` (a two-line file) in the Editor
   (`TabAction::OpenInEditorTab`), `F9` on line 2 (a breakpoint), `F5`
   -> the launch picker -> `Enter` on `fake` (read `dap_launch_or_continue`
   / `dap_launch_picked` for the keys; the picker may need a render
   first). Assert `dap_state` reaches `Running` by polling
   `app.poll_async()` in a loop with a 60 s hang-catcher (never a sleep
   as the assertion).
3. Switch to the HTTP tab (`app.activate_named("HTTP")` or the digit;
   `tab-http` is default-on, gate the test on `feature = "tab-http"`).
   Assert the HTTP tab is in front.
4. Loop `poll_async` + the action pickup (the method factored above)
   until the Editor is in front, 60 s cap. Assert: the Editor is the
   active tab, its debug status says `stopped (Breakpoint...)` (render
   a snapshot and look for `stopped`), the debug panel shows `x` = `42`
   once `variables` has landed (poll until it does).
5. `F8`-style continue is not needed; end the session (`S-F5` /
   `terminate`) and poll until the editor's `dap_session` is `None`, so
   the python child exits (assert it does: the test must not leak a
   process - check with the `Child`'s exit if reachable, else that a
   follow-up `poll_async` returns with `dap_state` idle).

Also in that module: `a_tab_polls_while_another_is_in_front` - a probe
tab (the `lazy_tab_tests` probe pattern) counting its `poll` calls,
pushed as a built slot; activate another tab; `poll_async` twice; the
probe was polled twice and `poll_async` returned `false` though the
probe returned `true`; the probe posts an action; the pickup method
performs it.

`kludge-tab-editor`: `a_stop_posts_activate_tab` - feed a
`DapEvent::Stopped` through `apply_dap_event` (it is a method on the tab;
tests in that crate build an `EditorTab` already) and
`take_pending_action` returns `ActivateTab("Editor")`; a second stop
with a pending `OpenInEditorTab` keeps the latter.

`kludge-tab-db`: the existing paging tests pass with 100.

The gate: `cargo test --workspace --no-fail-fast` (exit code), `cargo
build -p kludge-core`, `cargo check --no-default-features -p kludge-core
--tests`. The glyph guard renders every tab: a debugger panel is not
among its screens, nothing new is drawn by this change.

## Files

- `crates/kludge-core/src/app.rs` (`poll_async`, `run`, the new pickup
  method, the tests), `crates/kludge-core/CLAUDE.md` (a paragraph under
  "Tab registration and order" or the daemon rules: every built tab
  polls; actions from any built tab).
- `crates/kludge-tab-api/src/lib.rs` (`Tab::poll` doc).
- `crates/kludge-tab-editor/src/lib.rs` (the `Stopped` arm, the help
  line, the test), `crates/kludge-tab-editor/CLAUDE.md` (debugger
  section: the stop brings the tab forward).
- `crates/kludge-tab-db/src/lib.rs`, `CLAUDE.md`, `docs/guides/db.md`,
  `docs/guides/keybindings.md`, `README.md` (the two 200-keys lines).
- `CHANGELOG.md` `[Unreleased]`: `### Fixed` - a debugger stop while
  another tab is in front brings the Editor forward, and every built
  tab keeps draining its async work while not in front (an HTTP
  response arriving while you are in the Editor is there when you come
  back); `### Changed` - the DB view loads 100 keys per page. The
  session turns it into the 4.1.0 header.

## Builder brief

Implement the design above in the main tree; do not commit. No new
dependencies (the fake adapter is a Python script the test writes; the
test skips loudly without `python3`). Keep `render` pure. Every glyph
drawn is ASCII. Never run `kludge` against the owner's server. Report:
the files touched, the new tests with their names, whether the
end-to-end test ran the python adapter on this machine (not skipped),
the gate's three exit codes, and anything in the design that did not
survive contact with the code (and what was done instead).
