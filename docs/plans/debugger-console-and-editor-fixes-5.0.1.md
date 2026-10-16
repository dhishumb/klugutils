# 5.0.1 — a debug console you can read, and three editor fixes

Owner's report from the first day on the debugger at work (2026-10-16):

> i had an env file that i opened using bat and vscode that had first two
> lines HOST=xxxx PORT=xccc. they appear fine in bat and vscode but kludge
> just does not show them. [...] on the editor i pressed / to search for
> port and host but it wont type anything. once i restarted the / worked
> fine but text did not appear. the debug logs need to be wrapped as they
> are long and the end key does not work so i can browse to the end
> without doing one right click at a time.
>
> in debug mode logs are king. if i cant reliably parse them view them.
> the tool becomes unusable.
>
> take a deep look at the panel and see if there are improvements

## What was found

1. **The program's output never reaches the Output pane as text.**
   `DapEvent::Output { category, text }` (the debuggee's stdout / stderr,
   uvicorn's log lines, debugpy's notes) is shown on the *status line*
   only (`apply_dap_event`, one line, overwritten by the next). The
   Output pane is the raw protocol trace: every message as one JSON line,
   so a log line appears only as `<< {"type":"event","event":"output",
   "body":{"category":"stdout","output":"INFO: ...\n"}}` - escaped, long,
   unreadable. This is the "logs are king" complaint.
2. **A hidden panel keeps the keys.** `<leader> o` and `<leader> d p`
   toggle `dap_panel_open` without resetting `dap_pane_focus`, and the key
   gate in `handle_event` is `dap_pane_focus != None` alone. Hide the
   panel while the Output pane is focused and every key still goes to the
   invisible pane: `/` opens its search prompt off-screen, `j` / `k`
   scroll nothing - "it wont type anything". A restart cleared it.
3. **`/port` does not find `PORT`.** edtui's `trigger_search` is
   `lines.match_indices(&pattern)`: case-sensitive. The viewer (`DocView::
   search_dir`) already has smart case (a query with no uppercase letter
   matches any case); the buffer does not - "the / worked fine but text
   did not appear".
4. **A clean buffer never notices an on-disk change.** `DocStore::open`
   refreshes a clean entry from disk when a file is *opened*, but nothing
   stats an open file afterwards. Edit `.env` in VS Code (add two lines at
   the top) while it is open in kludge and kludge keeps showing the old
   text, with no warning. VS Code reloads a clean file on an external
   change; vim warns and offers `:e!`. kludge's `:e!` hands off to
   `$EDITOR`. This is the likely cause of the missing `HOST` / `PORT`
   lines (a `.env` with those lines renders fine here: BOM, CRLF, DotENV
   grammar, themes all probed). To be confirmed by the owner.
5. **No wrap, no `End` in the viewer.** `DocView` scrolls sideways
   (`hscroll`, `zh` / `zl`); the viewer vocabulary has `$` but no
   `Home` / `End` key. A 400-column trace line means `l` forty times.
6. The trace ring is 500 lines (`IN_MEMORY_RING_CAPACITY`): a startup
   burst bigger than that between two polls is lost to the Output pane
   (`dropped` rebuilds from what is left).

## What ships

### A. The Output pane has two views: console (default) and protocol

- **Console** = what VS Code's Debug Console shows: the program's output
  as plain lines, kludge's notes, the REPL exchange, errors. No
  timestamps, no `>>` / `<<` prefixes.
  - `.. <category>` lines (new, see B): the body as-is; one trace line per
    output line already (`log_raw` splits on `\n`). Colours: `stdout`
    default (Reset), `stderr` LightRed, `console` / `important` (the
    adapter's own messages) LightMagenta, `telemetry` dropped.
  - `!! note` → `-- body` DarkGray. REPL input notes (`> expr`) in
    LightCyan and their answers (`= expr -> value`) plain, so the exchange
    reads like a console. `!! error` → `!! body` LightRed. `!! stderr` (the
    adapter process's stderr) → body LightRed.
  - `>>` / `<<` protocol lines are not in the console.
  - The console gets a line for every run event a reader needs: launch
    (`-- launched <config name>` with program / module), stop (`-- stopped:
    <reason> at <file>:<line>`), exception (already logged), continue after
    a stop is not logged (noise), terminated / exited (`-- exited with code
    N` / `-- terminated`), launch failures. Audit `apply_dap_event`: every
    arm that changes `dap_state` logs a note unless one already exists.
- **Protocol** = today's pane: the raw trace with stamps and prefixes.
- Both views are one `ViewerPane` each (`dap_console`, `dap_output`), own
  cursor / follow / search; `sync_dap_output` feeds both from the same
  `lines_since` tail (the console mapping is a pure function
  `console_line(raw) -> Option<(ConsoleKind, &str)>`, tested). The per-row
  colours need the kind per console row: keep `Vec<ConsoleKind>` beside
  the doc and trim it with the doc.
- `t` in the focused Output pane toggles the view (lowercase, the
  project's toggle key; free in the viewer vocabulary). Which view is
  showing is in the title: `debug | stopped (breakpoint :42) | console |
  t protocol | NORMAL | / v y f = - Tab q` and `... | protocol | t console
  | ...`. Keep the unfocused title as it is plus the view name. Make sure
  it reads at 80 columns (the two-column layout gives the Output pane
  ~50-60 columns: the mode label and the key list may go when the pane is
  under 70 wide; the Here table has them).
- Default view: console. Both follow the tail by the same rule
  (`dap_output_follow`, per view). The REPL `:` works in both.
- Trims: console max 5000 lines / keep 4000; protocol stays 2000 / 1500.
  Ring (`IN_MEMORY_RING_CAPACITY`) 500 → 4000. Re-run
  `debug_output_append_and_render_cost` (PROBE) and report the numbers
  before / after; the append path must stay O(new lines).
- `DAP_PANEL_ANNOUNCE` names the view toggle and `End`: `debug panel:
  <leader> d t focuses the console (vim keys, / search, v y copy, End,
  t protocol trace, f zoom, = - height), <leader> o hides it`.
- Here table `EDITOR_DAP_OUTPUT_HERE`: rows for `t` (console / protocol),
  `Home / End`, and the wrap note. `help_here_lists_the_debug_panel_keys`
  updated.

### B. The manager logs debuggee output to the trace

`DapTrace::log_output(category, text)` → prefix `.. <category>` padded /
cut to the 10-column prefix (`.. stdout `, `.. stderr `, `.. console`).
Called wherever `DapEvent::Output` is sent in `manager.rs` (the `"output"`
event arm and kludge's own messages: pre_launch, initialize failures,
rejected reverse requests, install hints) - one helper `emit_output(tx,
trace, category, text)` so a new site cannot forget. The trace file gets
the same lines (it is the on-disk log). Editor-side notes (`log_note`)
are unchanged.

### C. Wrap in the viewer, Home / End in the vocabulary

- `DocView.wrap: bool` (default false - the DB detail, Notes detail,
  Files preview, HTTP response, Git review are unchanged, pixel for
  pixel). With `wrap`: `body_lines_with` lays a row out as
  `ceil(cols / width)` screen rows (reuse `cut(text, segs, k * width,
  width, ascii)` for row `k`); `rows` / the window stop when `h` screen
  rows are filled; `scroll_to_cursor_in` keeps the cursor's *screen* row
  in view (advance `top` until the rows `top..=cursor` fit in `h`, the
  cursor row's own height included); `to_end` / follow shows the last
  line whole; `hscroll` stays 0 and `zh` / `zl` are no-ops; the cursor
  cell lands on the right segment (the REVERSED overlay is in byte segs,
  so `cut` places it); a closed fold's tail goes on the last segment.
  `center` (`zz`) counts screen rows.
- Both debug panes set `wrap = true`.
- `ViewerKeys::motion`: `KeyCode::Home` = `0`, `KeyCode::End` = `$`
  (count-aware like `$`). Every viewer gets them (the vocabulary test
  `viewer_vocabulary` grows two rows). The editor buffer already has
  edtui's Home / End.
- Tests: `json_view::tests` - a 200-column line in a 40-column pane shows
  5 rows, the cursor at col 150 shows on the 4th and is on screen after
  `$`, `G` on a wrapped tail shows the whole last line, `j` / `k` across
  wrapped lines; the DB / Notes / Files hosts' snapshots untouched.

### D. Smart case in the buffer's `/` search (vendor patch)

`vendor/edtui/src/state/search.rs` `trigger_search`: when the pattern has
no uppercase character, match case-insensitively (per row, compare
lowercased chars; `char::to_lowercase().next()` for non-ASCII). Tag the
hunk `KLUDGE-PATCH: motions`. `?` / `n` / `N` / `*` go through the same
matches. `*` / `#` (word under cursor) keep exact matching - vim's
`smartcase` does not apply to `*` either. Test in `kludge-buffer`:
`/port` lands on `PORT=`, `/Port` does not; `n` cycles the
case-insensitive set. Document in `crates/kludge-buffer/CLAUDE.md`
(vendor patch table) and `docs/guides/editor.md`.

### E. A clean buffer follows the disk; a dirty one is told

- `Buffer` records `disk_stamp: Option<(SystemTime, u64)>` (mtime, len) at
  open, after `save()` and after a reload. `Buffer::check_disk() ->
  DiskChange::{None, Reloaded, ChangedWhileDirty, Deleted}`: stat the
  path (no read when the stamp is equal); on a change read the file; a
  clean buffer adopts the text as the new baseline (`original_text`,
  `adopt_text`, published to the shared store as clean so other sessions
  pull it; cursor kept and clamped; folds / LSP as `adopt_text` does); a
  dirty buffer keeps its text; a deleted file keeps its text. Each
  outcome is reported once per stamp change (the stamp is recorded
  either way).
- `EditorTab::poll` calls it for every path-backed buffer once a second
  (`disk_check_at: Instant`, the `.git/index` check's cadence). Status
  lines: `reloaded <name> (changed on disk)`, `<name> changed on disk:
  :e! reloads (your edits go), :w overwrites`, `<name> was deleted on
  disk (:w recreates it)`. Scratch / host-persisted buffers: nothing.
- `:e!` / `:edit!` = reload from disk, discarding unsaved changes (vim).
  `:open` keeps the `$EDITOR` hand-off; the editor guide, the Here table
  (`EDITOR_NORMAL_HERE` row for `:open / :e!`) and `crates/kludge-tab-
  editor/CLAUDE.md` say so.
- Tests (`pass2_tests` or a new `disk_tests`): open, rewrite the file on
  disk with a later mtime (`File::set_modified` +2 s, so the stamp moves
  on every filesystem), poll → the new text shows, cursor kept; a dirty
  buffer keeps its edits and the status says `:e!`; `:e!` then reloads;
  our own `:w` is not a change; a second session (a second `Buffer` on the
  same `SharedDocs`) sees the reload through `sync_shared`.

### F. Hiding the panel drops the focus

`dap_panel_open = false` by any route (`<leader> o`, `<leader> d p`, a
config reload) goes through one `dap_hide_panel()` that calls
`dap_leave_panel()` first. Opening it again does not restore the focus
(`<leader> d t` does). Test: focus the Output pane, `<leader> o`, press
`/` → the buffer enters search mode (the modeline shows `/`), not the
pane.

## Not in this release

- A console filter box (VS Code has one): `/` covers it.
- Clearing the console: `G` and the 5000-line cap cover it.
- A file watcher (notify / FSEvents): a one-second stat is enough and has
  no dependency.

## Verification

Gate as always: `cargo test --workspace --no-fail-fast` exit 0, plain
`cargo build -p kludge-core`, `cargo check --no-default-features -p
kludge-core --tests`, zero warnings dev + release. Glyph screens
`editor:debug-output` (console view now; add `editor:debug-protocol`),
`every_allow_entry_still_matches_a_line`. The owner confirms the `.env`
cause at work; if the lines are still missing with 5.0.1 the next thing
to ask for is the file's first bytes (`head -c 64 .env | xxd`).

## What shipped

All of A-F, with these findings and additions (each with a test):

- **D was half the story.** jagged's `match_indices` already folded case
  (`MatchIndicesEq for char` compares `to_lowercase()`), so `/port`
  found `PORT` before this release. Two real bugs were behind "it wont
  type anything": edtui's search prompt dropped every **Shift+character**
  (a terminal sends `P` as Shift+P), so `/PORT` typed nothing; and the
  hidden-panel focus (F). Shipped: Shift+char is text in the prompt
  (`events/key.rs`), smart case in `trigger_search` (`find_all`, a
  capital is exact), `*` / `#` exact. `pass2_tests::slash_search_is_smart_case`
  failed on `/Port` before the patch and passes after.
- **B: output lines are assembled.** Adapters forward the program's pipe
  in chunks that cut lines anywhere (debugpy's launcher reads 4 KiB), and
  `print` writes its `\n` as a separate event (`"\n".lines()` is one
  empty line - a blank console line after every print). `log_output`
  keeps a piece without a newline per category until the rest arrives,
  another category's output logs it first, `terminated` / `exited` log
  everything, and the editor logs what waited 150 ms before each read (a
  prompt). kludge's own messages go through `emit_output` (whole
  lines); the adapter's `output` event through `emit_output_as(..,
  false)`. Trace tests `output_lines_are_whole_and_prefixed`,
  `a_partial_line_waits_then_flushes`; manager test
  `output_events_are_logged_to_the_trace`.
- **REPL answers** are `!! value` lines (`DapTrace::log_value`): the
  console shows them plain under their `> expr` (they were bare notes,
  which the console would have dimmed as `-- value`).
- **E: `sync_shared` adopting a clean entry also moves `original_text`**
  (a clean entry is what is on disk), so the second session's own check
  finds no change instead of reloading the same text again.
- **F: the key gate** gives a focused pane the keys only while the panel
  is on screen (`dap_panel_open && dap.is_some()`), so any route that
  hides it (a host flag too) hands the next key to the buffer.
- **Titles:** under 70 columns of pane the focused title is `debug |
  stopped :42 | console | t protocol` (the state short, so it reads at
  80 terminal columns); the REPL title is unchanged.
- **Kept as it was:** a burst past the (now 4000-line) ring still
  rebuilds both views from the ring; the status line still shows the
  latest `[category] text`.

Files: `crates/kludge-dap/src/{trace,manager,lib}.rs`;
`crates/kludge-buffer/src/{json_view,viewer,buffer,disk,disk_tests,
viewer_vocabulary,pass2_tests,lib}.rs`; `vendor/edtui/src/{state.rs,
state/search.rs,actions/kludge.rs,events/key.rs}`;
`crates/kludge-tab-editor/src/{dap_console,disk_tests,lib,dap_actions,
dap_panel_tests,dap_slice_a_tests,dap_slice_b_tests}.rs`;
`crates/kludge-core/src/app.rs` (glyph screens `editor:debug-output`
now the console, `@90x40`, `editor:debug-protocol` and `@200x40`); one
comment in `crates/kludge-tab-git/src/lib.rs` (`:e!` no longer hands off);
the three crate guides and `docs/guides/editor.md`.

PROBE `debug_output_append_and_render_cost` (release, 200x40, Output
focused): before 324 us per line (protocol pane, 2000 notes); after 308
us per line (console in front, same 2000 notes). Added to the PROBE:
8000 output events (a `.. stdout` line and its `<<` line each, every
tenth 300 columns wide, both views trimming): 307 us per event with the
console in front, 306 us with the protocol in front - flat, so the
append stays O(new lines).

Not done: the console still shows kludge's housekeeping notes (`session
start | ...`, `initialize sent ...`, `editor: flushing N breakpoint(s)`)
dimmed; moving them to a protocol-only prefix is a follow-up if they
read as noise.

**Added after the builder's pass (owner, same day): "my app has some
fancy ascii art. which is just not showing in the debugger panel".** On
5.0.0 a banner was one escaped JSON line in the protocol trace; the
console shows stdout line by line, so the glyphs reach the pane as
printed (the attach probe's `NormalizingBackend` is what decides how a
block glyph draws per terminal, as for any file). What could still break
it: a coloured banner's ANSI escapes, which `cut(.., ascii = false)`
would have pushed into the cells and so into every attached terminal.
`kludge_dap::clean_output` (in `log_output` / `flush_partial_output`,
once the line is whole, so a sequence cut across two events is still one
sequence) drops CSI / OSC / two-byte escapes and other control
characters, keeps `\n` and `\t`, and treats a carriage return without a
newline as "start the line over" (a progress bar keeps its last state).
The status line shows an output event's last non-empty line, cleaned.
Tests: `trace::tests::escapes_and_carriage_returns_are_cleaned`,
`dap_panel_tests::the_console_shows_a_banner`. Not done: SGR colours as
styles (VS Code's console renders them); a `\r`-driven progress bar
flushed every 150 ms shows one line per flush.
