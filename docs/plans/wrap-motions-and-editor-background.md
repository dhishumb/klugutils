# Display-row `j` / `k` in wrapped buffers; popup editors on the terminal palette

Owner report (2026-10-10, the Notes editor): "I can't edit in the middle
of sentences. I have to go to the start or the end; `w` works but is
tedious." And: "the dark black for all editors is odd; can it match the
kludge theme."

## Goal

1. In a soft-wrapped buffer, `j` / `k` (and `Down` / `Up`, in insert mode
   too) move by **display row**, the way vim's `gj` / `gk` do, so every
   visual row of a wrapped paragraph can be reached. `gj` / `gk` are
   explicit aliases. Operators stay logical (`dj` deletes two lines, as
   in vim). With `wrap` off nothing changes.
2. The popup editors (the Notes editor, the Git commit / PR body modal)
   stop painting `[ui] overlay_background` under the text: they sit on
   the terminal's own background like the Editor tab does. The Notes
   editor takes the whole tab body instead of a centered 80 % popup
   (its comment already says "takes over the whole tab body").

## Diagnosis

- `h` / `l` / `Left` / `Right` / `w` and typing all work mid-line
  (probed through `Buffer` and through `NotesTab`). What fails is
  vertical: edtui's `MoveDown` / `MoveUp` (`vendor/edtui/src/actions/motion.rs:78`)
  step by **logical** line, so in a paragraph that wraps over five rows,
  `j` from its first row lands on the next paragraph. The middle rows are
  reachable only by `l` / `w` from the start or `h` / `b` from the end -
  exactly the report. `RenderOpts::default().wrap` is `true`
  (`crates/kludge-buffer/src/decorations.rs:166`), so every host that
  calls `render_with_focus` (Notes, the Git body, HTTP body, Settings raw,
  DB row, Files inline) wraps.
- The black is `kludge_tab_api::overlay::clear` (fills with `[ui]
  overlay_background`, default `#141620`) called right before the buffer
  renders: `crates/kludge-tab-notes/src/lib.rs:1941` (the editor popup,
  `centered_rect(80, 80, area)`) and `crates/kludge-tab-git/src/lib.rs:6172`
  (`render_body_modal`, `centered(full, 80, 70)`). The inline hosts
  (HTTP, Settings, DB, Files) do not fill, which is why only the popup
  editors look black.

## Design

### Display-row motions (`kludge-buffer`)

- `Buffer` records the geometry of its last render in
  `render_with_opts`: the `EditorView` area width, `opts.wrap`,
  `opts.tab_width`, `opts.break_indent && opts.wrap` (a small
  `ViewGeom` struct, `Option` until the first render). `ScreenMap` is
  built from the same inputs; the motion must use the same wrap rule.
- A pure helper (in `decorations.rs` next to `ScreenMap`, or a new
  `wrapmotion.rs`): `display_segments(line: &[char], width, tab_width,
  break_indent) -> Vec<Segment { start_col, end_col (exclusive), x0 }>`
  reproducing edtui's greedy rule (`LineWrapper::wrap_line_indent`:
  rows after the first are `break_indent_width` narrower and drawn
  shifted right by it; `char_width` with tabs and wide chars). Factor
  it out of `ScreenMap::build_full` if that code already computes it,
  so the two cannot drift; otherwise add a test that `ScreenMap`'s rows
  and the helper agree on a tabbed, wide-char, break-indented line.
- A display-row step: given `(row, col)`, a direction and the geometry,
  find the cursor's segment and its visual x within it; one step down
  goes to the next segment of the same line at the same visual x
  (clamped to the segment's last column; normal mode clamps to
  `len - 1`, insert to `len`), else to the next visible line's first
  segment (skip `editor.hidden` rows exactly as `MoveDown` does via
  `hidden.next_visible`), else no move. Up mirrors (previous segment,
  else the previous visible line's **last** segment). A sticky visual x
  (vim's `curswant`): keep `want_x` across consecutive `j` / `k` /
  `Up` / `Down` so a short row doesn't lose the column; any other key
  clears it (the existing `KeyState` / `self.keys` is the natural home;
  check what edtui does for its own sticky column and don't fight it).
- Where to intercept: in `handle_event_inner` at the point where the
  vim state machine hands a `j` / `k` / `Down` / `Up` through to edtui
  as a plain motion (`Command::PassThrough` from `VimKeys::feed` with
  its count, or wherever `j` / `k` are executed - read how `zz` /
  `PgDn` are handled in `vim.rs` / `buffer.rs` and follow that
  pattern). Conditions: the last render had `wrap` on; mode is Normal
  or Visual (`j` / `k` / `Down` / `Up`) or Insert (`Down` / `Up`); no
  operator pending (`dj`, `yk`, `cj`, `>j` stay logical - vim's
  behaviour); the viewer vocabulary (`Buffer::readonly`) gets the same
  motion. Run the step `count` times, set `editor.cursor`, and in
  Visual mode update the selection the way edtui does
  (`set_selection_with_lines(&mut state.selection, state.cursor,
  &state.lines)` in `actions/motion.rs` - expose what is needed with a
  `KLUDGE-PATCH:` hunk if it is private). V-LINE mode: moving within the
  same logical line keeps the same linewise selection; that is fine.
- `gj` / `gk`: add to the `g` prefix in `vim.rs` (where `gg`, `ge`, `gJ`
  live) as the same display-row motion; with `wrap` off they are `j` /
  `k`. List them in `Z_KEYS`-style help data if the `g` chord has a
  help list, the kludge-buffer `CLAUDE.md` key table, and the which-key
  rows if the `g` chord reports any.
- Before the first render (`ViewGeom` is `None`) and with `wrap` off:
  exactly today's behaviour.
- `.` repeat and macros record keys, not motions, so nothing changes
  there. `:` line, `/` prompt, counts (`3j`) keep working; a count
  larger than the rows left stops at the last row like edtui does.

### Popup editors on the terminal palette

- `kludge_tab_api::overlay`: add `pub fn clear_plain(frame, area)` =
  `clear_buf(frame.buffer_mut(), area, None)` (reset only, no fill),
  doc: "for a popup that hosts a full editor: editors inherit the
  terminal palette like the Editor tab". Test next to
  `clear_fills_bg_when_set_and_resets_when_none`.
- Notes (`notes_render`): the editor renders over the **whole** `area`
  (no `centered_rect`), cleared with `clear_plain`; the autocomplete
  popup keeps `overlay::clear` (it is a small popup over text).
  `render_autocomplete(frame, popup)` takes the same full area. Update
  the module comment and `crates/kludge-tab-notes/CLAUDE.md` ("Edit
  flow": full tab body, terminal background).
- Git `render_body_modal`: `clear_plain` instead of `clear` for its
  area (the title block and the footer row sit on the terminal
  background too). The other Git modals (dropdown, blame, rebase,
  stashes, PRs, lists, custom output) keep the fill: they are pickers
  and viewers, not editors.
- Leave the LSP floats (`pass2.rs:692`, the hover / signature / code
  action popups) alone.

## Files

- `crates/kludge-buffer/src/buffer.rs` (ViewGeom, the intercept),
  `decorations.rs` or a new `wrapmotion.rs` (segments + step),
  `vim.rs` (`gj` / `gk`), `CLAUDE.md` (the key table + a "wrapped
  buffers" paragraph).
- `vendor/edtui/src/actions/motion.rs` only if `set_selection_with_lines`
  needs exposing (tag the hunk `KLUDGE-PATCH:`).
- `crates/kludge-tab-api/src/overlay.rs` (`clear_plain`).
- `crates/kludge-tab-notes/src/lib.rs` (`notes_render`,
  `render_autocomplete` call), `CLAUDE.md`.
- `crates/kludge-tab-git/src/lib.rs` (`render_body_modal`), `CLAUDE.md`
  if it describes the modal's background.
- `CHANGELOG.md` `[Unreleased]`: a `### Fixed` entry for each (the
  session turns it into the 4.0.2 header).

## Tests that must pass

New, in `kludge-buffer` (render into a `TestBackend` first so the
geometry exists; the pattern is `host_vim_table.rs`'s `feed` plus a
`Terminal::draw` of `render_with_focus`):

- `j_moves_by_display_row_in_a_wrapped_line`: a 100-char line in a
  40-wide pane (38 inner cells after the border): from `(2, 5)`, `j`
  lands on `(2, 43)`, `j` again on `(2, 81)`, `j` again on the next
  logical line's first row at the sticky x (`(3, 5)` when it is long
  enough, clamped when short); `k` three times returns to `(2, 5)`.
- `three_j_counts_display_rows`, `down_and_up_in_insert_mode_step_rows`
  (insert mode may sit on `len`).
- `dj_stays_logical_when_wrapped`: `dj` on the wrapped line deletes it
  and the next line, text compared.
- `gj_and_gk_are_display_motions_and_plain_j_k_without_wrap`: with
  `wrap: false` in `RenderOpts`, `j` goes to the next logical line and
  `gj` does the same.
- `v_j_y_over_a_wrapped_line_yanks_the_display_rows`: Visual `v`, `j`,
  `y` yanks from the cursor to the same x on the next display row
  (selection follows the display cursor).
- A read-only `Buffer::readonly` gets the same `j` (the viewer
  vocabulary); add the case to `viewer_vocabulary.rs` if it drives
  motions there.
- `break_indent` case: an indented wrapped line's continuation rows
  are narrower; `j` from the first row lands at the same **visual** x
  on the second row (the shifted one).

New, in `kludge-tab-notes` (`tab_tests.rs`): `j_reaches_the_middle_of_a_wrapped_paragraph`
(edit a note whose body is one long sentence, render at 60x20, `jj`
onto the paragraph, `j` -> same row, a later column; `iX` lands mid
sentence) and `the_editor_fills_the_tab_body` (the border runs from the
tab area's first row to its last; the list is not visible beside it).

`kludge-tab-api`: `clear_plain_resets_even_when_a_background_is_set`
(through `clear_buf(.., None)` against a buffer pre-filled with a
colour - never through the process-wide `set_background`).

The gate: `cargo test --workspace --no-fail-fast` (exit code), `cargo
build -p kludge-core`, `cargo check --no-default-features -p kludge-core
--tests`. The glyph guard (`every_screen_draws_only_ascii_and_box_drawing`)
renders the Notes editor and the Git commit editor; both must still
pass. `host_vim_table` must still pass unchanged (it proves the hosts
keep every vim basic).

## Measurement

Manual, by the owner: open a note with a long paragraph, `e`, `j` walks
down the paragraph row by row; the editor is on the terminal background
edge to edge. `kludge` at 120x40 with the default config.

## Builder brief

Implement the design above in the main tree; do not commit. No new
dependencies. Keep `render` pure (no channel draining). Every glyph
drawn is ASCII (the guards run in the gate). Report: the files touched,
the new tests with their names, the gate's three exit codes, and
anything in the design that did not survive contact with the code (and
what was done instead).
