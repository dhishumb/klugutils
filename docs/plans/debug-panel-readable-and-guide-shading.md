# A debug panel you can read; indent guides as shading under the dots

Owner, 2026-10-13, after v4.5.0 at work: "the . is rendering correctly
but i lost the light shading. it looks same as the code. space d c i
think worked but i have no clue since i could not read the section it
was too narrow and there was no scrolling or anything available. should
have some keybind to expand that to look at log, scroll, maybe use vim
keybind to copy paste navigate. the idea is i should be able to
comfortably debug."

## 1. Indent guides: a shaded column, the dot stays

v4.5.0 made the dot win the guide column, so the dim `|` bars that
read as light shading of the indent region vanished. In a terminal a
cell holds one glyph, so the guide becomes a **background shade**:

- At an indent-guide column (`scratch.guides`), the cell gets `bg =
  GUIDE_BG` (`Color::Indexed(235)`, the ruler's shade) when its `bg` is
  `Reset`; the active guide (`active_guide == Some(visual)`) gets
  `ACTIVE_GUIDE_BG` (`Color::Indexed(237)`). The glyph in the cell is
  the whitespace dot when the column is marked (fg `GLYPH_FG`, as every
  dot), else today's `|` (whitespace glyphs off, a tab-indented row's
  non-tab columns, a blank line's guides past end of line - those keep
  the shade too). So the shading is the guide; the bar is only where
  there is no dot.
- The cursor line's bg (`CURSOR_LINE_BG`, 236) is set later and wins
  on that row, as it does for rulers today - fine.
- `decorations.rs` doc comment and the two guide tests: the dot cell at
  a guide column has `GUIDE_BG`; the active one `ACTIVE_GUIDE_BG`; a
  non-guide dot has `bg == Reset`. Docs: `docs/guides/editor.md`
  decorations bullet ("a guide is a shaded column under the dots"),
  `crates/kludge-buffer/CLAUDE.md`, the `kludge-tab-editor/CLAUDE.md`
  bullet changed in 4.5.0.

## 2. The debug panel

Today (`kludge-tab-editor/src/lib.rs`): `render` gives the panel
`Constraint::Length(12)` rows under the buffers; `render_dap_panel`
splits them into four columns Stack (28) | Output (fill) | Watches
(22%) | Variables (30%), whatever the width; the Output pane scrolls
with `j` / `k` / `g` / `G` and yanks everything with `y`; focus comes
only through `<leader> d t` / `d v` / `d f` / `d w`, which nothing on
screen mentions; the unfocused title says `<space>o to close`.

### 2a. The Output pane is a stock viewer

`kludge_buffer::json_view::ViewerPane` (the host the HTTP response,
the Cloud detail, the DB and Notes detail use) over a `JsonDoc::plain`
of the trace: the full read-only vim set (`h j k l w b e 0 ^ $ gg G { }
%`, counts, `PgUp` / `PgDn` / `zz`, `/` `?` `n` `N`, `v` / `V` + `y`,
`yy`, `Y`, `Esc`), the `read-only` / `VISUAL read-only` mode label in
the title. New trace lines are appended in `Tab::poll` (never in
`render`): keep a `trace_seen: usize` and `JsonDoc::append` the lines
past it (`trace.recent_lines(2000)` is a ring - when the ring has
dropped lines, rebuild the doc from the ring and reset the cursor to
the tail; say in the report how you detect the drop). Auto-follow: when
the cursor is on the last line (or the user has never moved it) the
view follows the tail; once the user moves up it stays put (today's
`dap_output_scroll` rule), `G` resumes following. Per-line category
colours (`dap_panel_line`: stderr, kludge notes) survive if
`ViewerPane::render` takes a row painter / `body_lines_with` lets a
host style a row; if not, plain text and say so. `y` with no selection
yanks the whole trace as today (`Y` is the viewer's whole-text yank
anyway). `dap_output_scroll` goes away.

Measure: an `#[ignore]` test appending 2000 lines one poll at a time
and rendering at 200x40 each time, mean per poll+render in the report.

### 2b. Layout by width; height you can change

- `[editor] debug_panel_height` (new config key, default `14`, min 6)
  is the panel's starting height; while a panel pane is focused, `=`
  grows and `-` shrinks by 2 rows (per session, not saved; clamped to
  6..body height - 4). Both are unshifted on a US keyboard; neither is
  in the viewer set.
- Columns by `area.width`: `>= 140` the four columns as today; `80 <=
  w < 140` two columns, Output (fill) | the focused side pane (Stack /
  Watches / Variables; Variables when none is focused), 40% clamped
  [30, 60]; `< 80` one pane, the focused one (Output when none).
  `Tab` cycles focus as today and so brings the other side panes into
  view; the two-column title of the side pane says `Tab next pane`.
  `z` zoom unchanged.

### 2c. Nothing hidden

- When the panel auto-opens on a launch, the status line reads: `debug
  panel: <leader> d t focuses the output (vim keys, / search, v y copy,
  z zoom, = - height), <leader> o hides it`.
- Titles when focused: Output `debug | <state> | read-only | / search |
  v y copy | z zoom | = - height | Tab | q`; the other three keep theirs
  plus `= - height`. Unfocused Output: `debug | <state> | <leader> d t
  focus | <leader> o hide`.
- Here tables (`HereKey`, `help_here` / `hint_row`) for the four focus
  states, `Here: debug output` etc., so `?` inside the panel lists the
  keys; the panel's digits are viewer counts (`claims_digit_key` /
  `claims_help_key` while the Output pane is focused - check how the
  editor answers those today for its other viewers).
- `LEADER_TREE` row `("d t", "focus trace output")` -> `("d t", "focus
  debug output")`; `help_sections` debug rows updated; the guide's
  debugger section gets a "Reading the output" paragraph.

Tests: `the_output_pane_answers_the_viewer_vocabulary` (`V j y` copies
two trace lines; `i` is inert; `/` finds; `G` resumes following after
`k`), `narrow_terminals_get_fewer_columns` (render at 200, 120 and 70
cols: four, two and one bordered panes), `equals_and_minus_resize_the_panel`,
`launch_announces_the_panel_keys` (the status line after a launch that
opens the panel), `help_here_lists_the_debug_panel_keys`. The glyph
guard renders the panel (`editor:debug-*` screens exist? if not, add
one with a trace line) - everything ASCII.

## Gate

The usual four plus zero warnings. `CHANGELOG.md` `[Unreleased]`:
`### Fixed` (the shading), `### Changed` (the panel), `### Added`
(`debug_panel_height`, `= -`).
