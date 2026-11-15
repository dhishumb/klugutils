# 5.0.2 — the debug console keeps the program's colours; housekeeping leaves it

Follow-up to `debugger-console-and-editor-fixes-5.0.1.md`, asked for by
the owner the same day ("you can do followup"). Two items that 5.0.1
left out on purpose, plus the `\r` progress line.

## A. SGR colours as styles

5.0.1 strips every escape (`kludge_dap::clean_output`) so a coloured
banner shows as plain text. VS Code's Debug Console renders the
colours; the owner's apps print "fancy ascii art", which is coloured
more often than not. Keep the colour, drop everything else.

- `kludge-dap` gets a small `ansi` module (no ratatui there - the crate
  has no ratatui dependency, keep it that way):
  - `clean_output(text) -> Cow<str>` keeps **SGR sequences only**
    (`ESC [ <params> m`) and drops, as today, every other CSI / OSC /
    two-byte sequence, other control characters (`\n` / `\t` stay) and
    handles `\r` (no newline after it: the line starts over).
  - `AnsiStyle { fg: Option<AnsiColor>, bg: Option<AnsiColor>, bold,
    dim, italic, underline, reverse: bool }` with `AnsiColor::{Named(u8)
    /* 0..15 */, Index(u8), Rgb(u8, u8, u8)}`; `AnsiStyle::apply(&mut
    self, params: &[u16])` for one SGR sequence (`0` reset, `1 2 3 4 7`,
    `22 23 24 27` off, `30-37` / `90-97` fg, `40-47` / `100-107` bg,
    `39` / `49` default, `38;5;n` / `48;5;n`, `38;2;r;g;b` / `48;2;r;g;b`;
    unknown params ignored; an empty param list is `0`);
    `AnsiStyle::to_sgr(&self) -> String` (the compact sequence that
    reproduces it, empty for the default).
  - `sgr_segments(line: &str) -> (String, Vec<(usize, usize,
    AnsiStyle)>)`: the line with its SGR sequences removed, and byte
    ranges of the plain text with the style in force (only non-default
    styles; adjacent equal styles merged). Pure, tested.
  - **State carries across lines inside one output.** A banner is often
    `ESC[32m` on line 1 and `ESC[0m` after line 6. `DapTrace::log_output`
    (once the text is whole, where `clean_output` runs today) walks the
    text line by line keeping an `AnsiStyle`; a line that starts with a
    non-default state inherited from the line before gets that state's
    `to_sgr()` prepended, so every trace line stands alone. The state
    also carries across events of the same category (keep it in the
    `partial` slot's neighbour: a per-category `AnsiStyle`, reset at
    `flush_partial_output(ZERO)` and when the session ends) - a
    `print(GREEN + "x")` then `print("y" + RESET)` pair must colour `y`.
  - The trace **file** keeps the SGR bytes (it is the on-disk log;
    `less -R` shows them). The in-memory ring keeps them too.
- The editor (`dap_console.rs`):
  - `dap_console_kinds: Vec<ConsoleKind>` becomes `dap_console_rows:
    Vec<ConsoleRow { kind: ConsoleKind, segs: Vec<(usize, usize,
    Style)> }>` (`segs` empty for a row with no SGR - most rows; the
    `Vec` costs nothing then). Trimmed / rebuilt with the doc as the
    kinds are today.
  - `sync_dap_output`: for a console line, `sgr_segments(body)` gives the
    plain text (what goes in the doc: search, copy and `cut` see plain
    text) and the segments; byte offsets shift by `kind.lead().len()`.
    `AnsiStyle -> ratatui::Style`: `Named(0..7)` the named colours
    (`Color::Black .. Color::White`), `Named(8..15)` the `Light*` /
    `DarkGray`, `Index(n)` `Color::Indexed(n)`, `Rgb` `Color::Rgb`;
    `bold` / `dim` / `italic` / `underline` / `reverse` the modifiers.
  - The console painter: the row's base (`kind.style()`) patched by each
    segment (`base.patch(seg)`), gaps between segments at the base.
    stderr stays red where the program set no colour.
  - The **protocol** view's lines are appended with their SGR removed
    (`sgr_segments(..).0` on the whole raw line - the stamp and prefix
    have none): a cell can never carry an escape (the cells go to every
    attached client as they are). `dap_trace_segs` unchanged.
  - A `.. stdout` line with SGR left in by an older trace file is not a
    case: the ring is per process.
- Test (`dap_panel_tests::the_console_keeps_the_programs_colours`): one
  event `"\x1b[1;32m##\n##\x1b[0m done\n\x1b[38;5;208mo\x1b[48;2;1;2;3mx\x1b[0m\n"`,
  a stderr `"\x1b[31mred\x1b[0m plain\n"`; the doc's text is plain; cells:
  `##` on both rows `Color::Green` + BOLD, `done` Reset, `o`
  `Indexed(208)`, `x` bg `Rgb(1,2,3)`, `red` `Color::Red`, `plain`
  `LightRed` (the stderr base). `y y` copies plain text. `ansi::tests`
  for `apply` / `to_sgr` / `sgr_segments` (merging, an unknown `ESC[?m`,
  an empty `ESC[m` = reset); `trace::tests`: the carry across lines and
  across two events of one category, and a sequence cut across events.
- PROBE `debug_output_append_and_render_cost`: add an SGR variant (every
  line `ESC[32m..ESC[0m`) and report the per-line cost beside the 5.0.1
  numbers (308 us plain). A row with no SGR must not get slower: the
  fast path in `clean_output` / `sgr_segments` is a `bytes().any(|b| b
  == 0x1b)` check.

## B. Housekeeping notes leave the console

The console still shows the manager's bookkeeping as dimmed notes
(`session start | ...`, `kludge-dap manager init`, `initialize sent`,
`tcp: ...`, `editor: dispatching configurationDone`, `editor: flushing N
breakpoint(s)`). A reader of the program's run does not need them; the
protocol view does.

- `DapTrace::log_debug(msg)` writes the prefix `!! debug  ` (10
  columns). `console_line` returns `None` for it. `dap_trace_segs`
  colours it like `!! note` (LightMagenta) in the protocol view.
- **Every `log_note` in `crates/kludge-dap/src/*.rs` (35 sites) becomes
  `log_debug`**: the manager has no console-facing note; the console's
  run notes all come from the editor. Read each site anyway; one that
  tells the user something they can act on (an install hint) is already
  an `emit_output` stderr line too, so none moves to `log_note`.
- Editor `log_note` sites: **stay** `launched / attaching`, `stopped:`,
  `> expr`, `= expr -> value`, `--- restart ---`, `debug session
  stopped`, `terminated`, `exited with code N`; **become `log_debug`**:
  `editor: dispatching configurationDone` and the two `format!` notes
  at lib.rs ~7503 / ~7526 (read them: `editor: flushing ...` and the
  like are bookkeeping). `grep -n 'log_note(' crates/kludge-tab-editor/src`
  is the audit.
- The glyph screen test in `crates/kludge-core/src/app.rs` expects
  `!! note    kludge-dap manager init` in the protocol view: becomes
  `!! debug   kludge-dap manager init`. The console screen
  (`editor:debug-output`) then shows no note at idle - check the screen
  still draws and the title asserts hold.
- `crates/kludge-dap/CLAUDE.md`'s prefix table and the editor guide's
  console paragraph: `!! debug`.
- Tests: `dap_console::tests::console_line_maps_each_kind` (a `!! debug`
  row is `None`); `the_console_shows_the_programs_output`'s expected
  lines (nothing from the manager); a test that the protocol view has
  the debug line and the console does not.

## C. A `\r` progress line

A progress bar writes `\r 10%`, `\r 11%` ... with no newline; the 150 ms
flush turns it into one console line per flush. Append-only trace, so:
when a flushed partial's **next** piece of the same category starts with
`\r` (or the waiting piece contains one), the trace cannot take a line
back - but the console can: `DapTrace::log_output` marks a line that
was flushed without its newline (`!! `-free: a `.. <category>` line
whose body came from `flush_partial_output`) by... **no.** Keep it
simple and honest: the trace stays append-only and gets each flushed
state as a line; the console replaces its last row when the new line is
the same category's continuation of a `\r` line. Concretely:
`DapTrace` keeps `last_flushed: Option<(category, line_index)>`; when
the next output of that category begins with `\r`, `log_output` logs
the new state as a normal line and sets a flag the editor can read:
`TraceTail` gains `replaced: Vec<u64>` (indexes of lines the later line
supersedes). Too much plumbing for a patch - **not in this release.**
Leave the note in "Not done" and move on; a bar that ends with `\n`
shows its final state already (5.0.1).

## Verification

Gate as always (`cargo test --workspace --no-fail-fast` exit 0, plain
`cargo build -p kludge-core`, `cargo check --no-default-features -p
kludge-core --tests`, 0 warnings dev and release, all targets). Glyph
guards. PROBE numbers before / after in the report. No commit, no
version bump, no CHANGELOG / README edit (the session does those).
Append a "What shipped" section here.

## What shipped

Sections A and B; C is not in this release (as planned).

**A. SGR colours as styles.**

- `crates/kludge-dap/src/ansi.rs` (new, no ratatui): `AnsiColor`,
  `AnsiStyle` (`apply`, `to_sgr`, `is_default`), `clean_output` (SGR
  kept as whole sequences - `ESC [ <digits ; :> m`; a private marker
  like `ESC[?m` is not SGR and goes; a sequence cut off by the end of
  the text is never kept half), `sgr_segments`, `plain_output` (clean +
  colours removed: the editor's status line), and the crate-private
  `clean_from` / `carry_lines`. Exported from `lib.rs`: `AnsiColor`,
  `AnsiStyle`, `clean_output`, `plain_output`, `sgr_segments`
  (`clean_output` moved out of `trace.rs`).
- `\r` and colour: a line started over by `\r` drops the text but keeps
  the colour in force there - `clean_from` puts back `ESC[0m` + the
  style (from a reset, so whatever the line inherits is undone), or
  nothing when the style equals the one the line started under. Without
  this a `\x1b[32m 10%\r 50%` bar lost its green.
- `DapTrace`: the `partial` slot is now `Pending { waiting, styles }`
  under the one lock (the per-category `AnsiStyle` beside the waiting
  pieces; no second lock to order). `log_output_text` is the single
  path for a category's whole text: `clean_from(text, style)` then
  `carry_lines` (a line that starts under an inherited non-default style
  gets its `to_sgr()` in front; empty lines get nothing). All three
  logging sites go through it - **a 5.0.1 bug fixed on the way**: the
  waiting piece of *another* category, logged first when output of a
  new category arrived, was logged raw (not cleaned), so its escapes
  reached the trace and the console doc. `flush_partial_output(ZERO)`
  (the session's end) clears `styles`. The file and the ring keep the
  SGR bytes.
- Editor (`dap_console.rs`): `dap_console_kinds` -> `dap_console_rows:
  Vec<ConsoleRow { kind, segs }>`; `console_row(kind, body)` (fast path:
  no `ESC` byte -> the body copied, `segs` empty) runs `sgr_segments`
  and shifts the ranges by `kind.lead().len()`; `ansi_style` /
  `ansi_color` map to ratatui; `ConsoleRow::paint` is the painter
  (`kind.style()` patched per range, gaps at the base, ranges cover the
  line). The protocol view's lines go through `protocol_line`
  (`sgr_segments(..).0` only for a line with an `ESC`; the batch is
  borrowed when none has one). Neither doc can hold an `ESC`.
- Status line (`lib.rs`, the `DapEvent::Output` arm): `plain_output`.

**B. Housekeeping leaves the console.**

- `DapTrace::log_debug` (`!! debug  `, 10 columns); `console_line`
  returns `None` for it; `dap_trace_segs` colours it LightMagenta.
- All 30 `log_note` calls in `kludge-dap/src/{manager,server}.rs` are
  `log_debug` (the four left in `trace.rs` are its own tests of
  `lines_since`). The editor's `Initialized event received`, `flushing
  N breakpoint(s)` and `dispatching configurationDone` are `log_debug`;
  the run notes stay `log_note`.
- **Deviation (read each site):** three manager sites ended a start with
  only a note, no `emit_output` - the plan's premise did not hold for
  them, and moving them to `!! debug` would have left the console with
  nothing but `terminated`. They now also send a stderr line through
  `emit_output`: `tcp transport requested but no child stderr` ->
  `dap: no adapter output to read its listen address from`; `tcp:
  stderr extractor dropped` -> `dap: adapter stopped before printing its
  listen address`; a failed `initialize` / `launch` / `attach` response
  -> `dap: launch failed: <the response's message>` (`start_failure_line`,
  pure; other failed requests - an evaluation - are answered where they
  were asked, and the handshake note was logged for every failed
  response at any phase).
- Glyph screen `editor:debug-protocol` asserts `!! debug   kludge-dap
  manager init`; the console screen at idle is now empty and still
  draws (its title asserts hold).
- Mapping note: ANSI 7 is ratatui's `Gray` and 15 its `White` (the
  plan's "Black .. White" for 0..7 read loosely).

**Tests added.** `ansi::tests::{apply_reads_every_parameter,
to_sgr_round_trips, sgr_segments_splits_text_and_styles,
clean_output_keeps_sgr_only, carry_lines_makes_each_line_stand_alone}`;
`trace::tests::{a_colour_carries_across_lines,
a_colour_carries_across_events_of_one_category}` (and
`escapes_and_carriage_returns_are_cleaned` rewritten for SGR kept,
including a cut sequence and a coloured `\r` line);
`manager::exception_info_tests::a_refused_start_gets_a_console_line`;
`dap_panel_tests::{the_console_keeps_the_programs_colours,
housekeeping_stays_out_of_the_console}`; `dap_console::tests::
console_line_maps_each_kind` gained the `!! debug` rows.

**PROBE** (`debug_output_append_and_render_cost`, release, this
machine; per line / per output event, poll + render at 200x40):

| case | before (HEAD v5.0.1) | after |
| --- | --- | --- |
| 2000 note lines | 316-325 us | 311-313 us |
| 8000 events, console in front | 316-327 us | 313-314 us |
| 8000 events, protocol in front | 314 us | 312-314 us |
| 8000 events, every line `ESC[32m..ESC[0m`, console | - | 314-317 us |
| the same, protocol in front | - | 313-314 us |

Three runs after, two warm runs before (a cold first run at HEAD read
400-508 us and is left out). Plain rows did not get slower; coloured
rows cost ~1% more.

**Not done.** C (the `\r` progress line replacing its console row): a
bar that ends with `\n` shows its final state already.
