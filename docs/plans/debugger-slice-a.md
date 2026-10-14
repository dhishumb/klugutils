# Debugger slice A: evaluate at the cursor, a REPL line, pause / restart, exception text, run to cursor

The first slice of `docs/plans/debugger-vs-vscode.md` (items 1-5). No
new dependencies, no new pane, no new config key. Everything is a key
on the existing `<leader> d` group or inside the Output pane, with a
Here row, a `help_sections` row, a `LEADER_TREE` row and a guide line.
No capital keys.

## 1. Evaluate at the cursor - `<leader> d e`

While stopped (`DapState::Stopped`): the expression is the visual
selection if one is active (`Buffer::selection_text`), else the word
under the cursor (`word_under_cursor`; for Python / JS / Rust extend to
the dotted chain `a.b.c` / `self.x` / `obj->f` left and right of the
cursor - a small helper with a test). `DapSession::evaluate(expr,
frame_id, "hover")` with the current top frame (what the watches use);
the result arrives through the channel polled in `Tab::poll` (never
block), then the status line: `<expr> = <value>  (<type>)` truncated to
the width, `StatusKind::Info`; an error: `<expr>: <adapter message>`,
`StatusKind::Error`. The full text also appends to the Output as a
`kludge` note (`= expr -> value`), so a long value can be read and
yanked there. Not stopped: status `dap: evaluate needs a stopped
program`. A second `<leader> d e` on the same expression while the
first is pending is ignored.

`<leader> d a`: the same expression added as a watch (the Watches
pane's `n` flow, pre-filled and saved; persisted like the others).

## 2. REPL line in the Output pane - `:`

With the Output pane focused, `:` opens a one-line prompt in the pane's
bottom row (`ReplPrompt { buf, history, cursor }`; plain line editing
as the Watches prompt does, `Esc` cancels, `Enter` sends). `Enter`:
append `> <expr>` to the Output, `evaluate(expr, frame_id, "repl")`,
append the value (or the error, in the stderr colour) when it arrives.
`k` / `j` in the prompt walk the history (per session, 50 entries).
Not stopped: the adapter's answer is shown as is (debugpy evaluates
globals while running; others say so). The pane title while the prompt
is open: `debug | <state> | repl | Enter eval | k j history | Esc`.

## 3. Pause and restart - `<leader> d h`, `<leader> d r`

- `h` (halt): `DapState::Running` -> `DapSession::pause()`
  (`DapCommand::Pause` exists; the manager's `pause` method may need
  exposing). Status `dap: pausing...`; the `Stopped { reason: Pause }`
  arrives as any stop. Not running: `dap: nothing to pause`.
- `r`: terminate the session and relaunch `dap_last_launch` (the
  config the editor already keeps for the install-and-retry flow).
  Sequence: `dap_terminate()`, then a `dap_restart_pending = true`
  flag; when `Terminated` / `Exited` arrives with the flag set, clear
  it and run the launch path `dap_launch_resolved(launch)` (the same
  code `dap_launch_picked` ends in - factor if needed). Idle, nothing
  remembered: `dap: nothing to restart - F5 picks a launch`. Status on
  the way: `dap: restarting <name>...`. The panel stays open; the
  Output gets a `--- restart ---` note.

## 4. Exception text

`Stopped` carries only `reason`. Add `description: Option<String>` and
`text: Option<String>` to `DapEvent::Stopped` (the DAP `stopped`
event's `description` / `text` fields, the manager already parses
`description` for frames at ~2236). On an exception stop
(`StoppedReason::Exception`): the Output gets `exception: <text or
description>` (stderr colour) and the panel title reads `stopped
(exception: <first 40 chars>)`. When the adapter's capabilities say
`supportsExceptionInfoRequest`, send `exceptionInfo(threadId)` once per
exception stop and append its `exceptionId`, `description` and
`details.stackTrace` (the lines as they come) to the Output. Other
reasons unchanged.

## 5. Run to cursor - `<leader> d u`

Stopped, with an active buffer: if the cursor line has no breakpoint,
set a one-shot one (`dap_oneshot: Option<(PathBuf, u32)>`; flushed
with `set_breakpoints` as any other, but **not** persisted to
`editor/breakpoints` and not drawn in the gutter as a user breakpoint -
a `>` marker is fine, ASCII); then `continue_()`. On the next `Stopped`
(any reason, any file), remove the one-shot (flush again) and clear the
field; also clear on `Terminated`. If the cursor line already has a
breakpoint, just continue. Not stopped: `dap: run to cursor needs a
stopped program`.

## Keys and docs

`LEADER_TREE` rows: `("d e", "evaluate at cursor")`, `("d a", "watch
expression at cursor")`, `("d h", "pause (halt)")`, `("d r", "restart
session")`, `("d u", "run to cursor")`; the `debug:` status hint string
and `help_sections` debug rows; `EDITOR_DAP_OUTPUT_HERE` gets `:` repl;
the normal-mode Here table's debug rows if it lists them. Guide:
`docs/guides/editor.md` debugger section, a short "While stopped"
paragraph with the five keys and the `:` line; `crates/kludge-tab-editor/CLAUDE.md`
debugger section; `crates/kludge-dap/CLAUDE.md` for the `Stopped`
fields and `exceptionInfo`.

## Tests

`dap_panel_tests` / a new `dap_slice_a_tests` module with the fake
adapter pattern the crate already uses (see
`debug_flow_tests` in kludge-core and the editor's existing DAP tests
for how a `Stopped` is injected): `evaluate_at_cursor_shows_the_value`
(word, then a visual selection; the Output got the note),
`dotted_chain_under_cursor` (helper: `self.user.name` from the middle,
`a[0].b` stops at `[`), `repl_line_evaluates_and_keeps_history`,
`pause_is_a_no_op_unless_running`, `restart_relaunches_the_last_config`
(a Terminated after `d r` leads to a new `start` with the same name),
`an_exception_stop_names_the_exception` (title + Output),
`run_to_cursor_sets_a_one_shot_breakpoint_and_clears_it` (not in the
persisted set; gone after the next stop), `the_leader_tree_lists_the_new_keys`,
`help_here_lists_repl`. Glyph guard: the Output screen with a repl
prompt open.

## Gate

The usual four plus zero warnings. `CHANGELOG.md` `[Unreleased]`
`### Added` (five bullets, one per item).

## What shipped (v4.7.0)

As designed, with one change: the REPL history walks on `Up` / `Down`,
not `k` / `j` - the prompt is a plain text line and `k` / `j` are letters
in an expression (`kwargs`). The chain helper applies to py / js / ts /
rs / go / c / cpp buffers; others get the plain word. Editor notes in
the output go through the trace (`DapTrace::log_error`, `!! ` lines in
the stderr colour). A restart drops the old session's queued events
(`dap_session_gen`). `pause` sends thread 1 (fine for debugpy).
