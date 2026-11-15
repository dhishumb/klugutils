# Editor decorations — whitespace, guides, cursor line, brackets, rulers

## Goal

Give the Editor tab VS Code's reading aids: spaces drawn as a faint
`·`, tabs as `→`, indent guides, a highlighted current line, trailing
whitespace flagged, bracket pairs coloured by depth, and ruler columns.
All inherit the terminal palette and cost nothing when the pane isn't
being drawn.

## Design

- **Two mechanisms, chosen by what each feature changes.** edtui's
  `EditorView` paints all text and exposes no whitespace / guide /
  cursor-line options; its viewport is `pub(crate)`. But
  `EditorState.highlights: Vec<Highlight>` is public and takes
  document-coordinate ranges, and `viewport_offset()` / `cursor` /
  `lines` are public. So:
  - **Style-only features go in as `Highlight`s before render**
    (trailing whitespace bg, cursor-line bg, bracket fg). *Reason:*
    document coordinates are wrap-aware for free; edtui already splits
    syntax spans around highlights, and diagnostics use the same path.
    Existing highlights stay first in the vec (first match wins), so
    LSP diagnostics keep priority; decorations are appended for the
    render and removed after.
  - **Glyph features are a post-pass over the ratatui cells** after
    `EditorView` renders (`·`, `→`, guide `│`, ruler tint). *Reason:*
    highlights can't change a symbol. The pass needs a screen map:
    which source `(row, col)` each cell shows.
- **The screen map replicates edtui's layout, and a test proves it.**
  edtui defaults to `wrap: true`, `tab_width: 2`, and kludge sets
  neither today. `ScreenMap::build(lines, viewport_offset, area,
  wrap, tab_width)` re-implements `LineWrapper::wrap_line`'s greedy rule
  (break when `width + char_width(ch) > max_width`; `char_width` =
  `tab_width` for `\t`, else `unicode_width`) and, for `wrap = false`,
  the `col_skips` char skip. An equivalence test renders fixtures
  through the real `EditorView` into a `ratatui::buffer::Buffer` and
  asserts every non-space cell's symbol equals the mapped source char,
  for wrap on/off, tabs, an emoji, and a horizontally scrolled line.
  *Reason:* this is the only fragile piece; pinning it to edtui's real
  output makes an edtui upgrade fail loudly instead of drawing dots in
  the wrong column.
- **Whitespace modes mirror VS Code's `renderWhitespace`:** `none` |
  `boundary` (default — leading/trailing runs and any run of 2+ spaces,
  never a single space between words) | `trailing` | `selection`
  (only inside `editor.selection`) | `all`. Tabs draw `→` followed by
  blanks; a tab's remaining cells are left as edtui rendered them.
- **Indent guides** draw `│` at every multiple of the indent width
  inside a line's leading whitespace, replacing `·` there; blank lines
  inside a block carry the guides of the nearer non-blank neighbour
  (VS Code's rule). The guide for the block containing the cursor is
  brighter. Indent width: config `indent_width = "auto"` → first
  indented line decides (`\t` → `tab_width`, else its space count
  clamped to {2, 4, 8}); or an explicit integer.
- **Cursor line:** one `Highlight` over the cursor row's chars with a
  bg; the post-pass extends the bg across the row's remaining cells so
  the band spans the pane like VS Code. Off in unfocused panes.
- **Trailing whitespace:** one `Highlight` per visible line over the
  trailing run, bg dark red. Skipped on the cursor row while in Insert
  mode (you are probably about to type there — VS Code's
  `trimTrailingWhitespace` behaves the same way).
- **Bracket pairs:** `()[]{}` coloured by nesting depth cycling
  `[Yellow, Magenta, Cyan]`, unmatched closers `Red`; if the cursor is
  on a bracket, it and its partner get `BOLD | UNDERLINED`. A scanner
  skips `"…"` strings (backslash escapes) and line comments whose
  leader comes from a small extension table (`//` for rs c cpp h js ts
  go java kt swift; `#` for py rb sh toml yaml; `--` for lua sql
  hs); unknown extensions skip nothing. Depth at each visible line's
  start comes from a **prefix table cached per buffer** (`Vec<u32>` of
  depth + open-stack snapshot per line is too big — store depth only,
  and re-scan the visible window from that depth), rebuilt only when
  `decor_dirty` is set. *Reason:* the visible window is cheap; the
  prefix scan is `O(file)` and must not run per render.
- **`decor_dirty`** is set in `Buffer` wherever text changes: after
  every event routed to `handler.on_event`, after programmatic loads /
  reloads / `:r`, and on `set_text`-style helpers. Cheap to over-set;
  the cost of a missed set is a stale colour, never a crash — the
  visible-window scan clamps indices.
- **Rulers:** for each configured column, tint the bg of that cell in
  every row (`Indexed(235)`), on top of text. Default `[100]` (rustfmt's
  width; VS Code ships none, but the request asks for the visuals on).
- **Colours** use the 256-colour indexes for backgrounds so nothing
  paints a full-pane background: cursor line `Indexed(236)`, trailing
  `Indexed(52)`, rulers `Indexed(235)`; glyphs and guides `DarkGray`,
  active guide `Gray`. Flag in the docs that these assume a dark
  terminal; a `[editor.colors]` table is a follow-up, not this change.
- **Tab width becomes configurable** (`tab_width = 4`) and is passed to
  `EditorView::tab_width`; **wrap** becomes `wrap = true` (edtui's
  default kept) and `:set wrap` / `:set nowrap` toggle it. *Reason:*
  edtui's default of 2 is surprising for tab-indented files; 4 is
  what VS Code and most editors assume. This is a visible change for
  tab-indented files and is called out in the CHANGELOG.
- **Vim-style runtime toggles** join the existing `:set nu` handling:
  `:set list` / `nolist` (whitespace glyphs on/off — `list` restores
  the configured mode), `:set cursorline` / `nocursorline` (`cul`),
  `:set colorcolumn=80,120` (`cc=`, empty clears), `:set tabstop=N`
  (`ts=`), `:set wrap` / `nowrap`. Settings live on `EditorTab` like
  `line_numbers` and are passed to each buffer render as a
  `RenderOpts` value.
- **Other `Buffer` hosts are unaffected.** `Buffer::render` (used by
  git commit / PR / notes inline editors) uses `RenderOpts::default()`,
  which turns every decoration off. Only the Editor tab passes its
  options. *Reason:* a commit-message box with `·` everywhere is noise.
- **Cost:** all work is bounded by the visible rows except the
  bracket-depth prefix table, which runs once per text change. The
  post-pass is one walk over `area.width × area.height` cells. Nothing
  here runs in `Tab::poll`; nothing allocates per cell.

## Files

- `crates/kludge-buffer/src/decorations.rs` — new: `RenderOpts`,
  `WhitespaceMode`, `ScreenMap`, `paint_glyphs`, `decoration_highlights`
  (trailing / cursor line / brackets), bracket scanner + prefix cache,
  `IndentWidth` detection, tests (incl. the edtui equivalence test).
- `crates/kludge-buffer/src/buffer.rs` — `render_with_opts(frame, area,
  focused, &RenderOpts)`; `render_with_focus` delegates with defaults;
  `decor_dirty: bool` + `bracket_cache`; highlight append/restore around
  the `EditorView` render; `.tab_width()` / `.wrap()` from opts; call
  `paint_glyphs` on `frame.buffer_mut()` for `layout[0]` before the
  popups.
- `crates/kludge-buffer/src/lib.rs` — `pub mod decorations;` +
  re-exports.
- `crates/kludge-buffer/Cargo.toml` — `unicode-width` (already in the
  tree via ratatui/edtui — pin to the version `cargo tree -i
  unicode-width` shows edtui using).
- `crates/kludge-tab-editor/src/lib.rs` — `RenderOpts` on `EditorTab`
  built from config; `:set` extensions (~line 1221); pass opts at the
  `render_with_focus` call (~line 3089).
- `crates/kludge-config/src/lib.rs` — `EditorConfig` fields
  `render_whitespace`, `indent_guides`, `indent_width`, `cursor_line`,
  `trailing_whitespace`, `bracket_pairs`, `rulers`, `tab_width`, `wrap`;
  parsing; `DEFAULT_TOML`.
- Docs: `crates/kludge-tab-editor/CLAUDE.md` (keys + `:set` table),
  `crates/kludge-buffer/CLAUDE.md` (the two-mechanism rule and the
  equivalence test), `crates/kludge-config/CLAUDE.md`,
  `docs/USER_GUIDE.md`, `CHANGELOG.md`.

## Tests that must pass

- `cargo test --workspace`; `cargo check --no-default-features -p
  kludge-core`; `cargo clippy --workspace` without new warnings.
- `decorations::screen_map_matches_edtui_*` — for each fixture (plain
  ASCII; tabs at `tab_width` 2 and 4; a line longer than the area with
  `wrap = true`; the same with `wrap = false` and the cursor past the
  right edge; a line containing `🦀` and `é`), render through
  `EditorView` into a `ratatui::buffer::Buffer` of the same `Rect`, then
  assert for every cell: if the map says `Some(ch)` with `ch != ' '` and
  `ch != '\t'`, `cell.symbol() == ch.to_string()`; if the map says
  `None` (padding past EOL), `cell.symbol() == " "`.
- `decorations::whitespace_modes` — for `"  a b  \n"`: `boundary`
  marks cols 0–1 and 5–6 only; `all` marks 0,1,3,5,6; `trailing`
  marks 5–6; `none` marks nothing; `selection` marks only cols inside
  a selection of 0..=3 → 0,1,3.
- `decorations::tabs_draw_arrow_then_blanks` — `"\tx"` at `tab_width`
  4 → cells `→`, ` `, ` `, ` `, `x`.
- `decorations::indent_guides_*` — width auto-detect (2/4/tab); guides
  at multiples; a blank line between two indented lines inherits the
  deeper neighbour's guides; the cursor's block guide carries the
  active style.
- `decorations::trailing_highlight_*` — one highlight per line over
  exactly the trailing run; none on the Insert-mode cursor row.
- `decorations::brackets_*` — depth cycling on `"((a)[b]{c})"`;
  unmatched `)` is Red; brackets inside `"(…)"` strings and after `//`
  in a `.rs` buffer are ignored, but `#[derive(Debug)]` in `.rs` is
  not skipped; cursor on `(` marks both ends BOLD|UNDERLINED; prefix
  table gives the right depth for a line 500 lines into a fixture and
  is not rebuilt when `decor_dirty` is false (count rebuilds).
- `decorations::cursor_line_spans_full_row` — bg set across
  `area.width` cells on the cursor row, only when `focused`.
- `decorations::rulers_tint_column` — column 100 tinted on every row
  when visible; not painted when scrolled out horizontally.
- `kludge-tab-editor` `:set` parsing — `list`/`nolist`, `cul`/`nocul`,
  `cc=80,120`, `cc=`, `ts=8`, `wrap`/`nowrap` update `RenderOpts`;
  unknown values leave it untouched and report an error status.
- `kludge-config` — every new field defaults as documented; invalid
  `render_whitespace` warns and keeps `boundary`; `rulers` accepts an
  array of integers.
- `Buffer::render` (no opts) on a fixture produces a cell buffer
  identical to `main`'s for the same fixture — i.e. git / notes hosts
  see no change (snapshot the pre-change output in the test as a
  string).

## Measurement

- Correctness by eye, in `cargo run -- --standalone` after `cargo
  build`: open `crates/kludge-core/src/app.rs`; leading indentation
  shows dots and guides; the cursor line is banded; a line with
  trailing spaces (add one) shows the red run; `(` under the cursor
  bolds its partner; column 100 is tinted; `:set nolist` clears the
  dots and guides; `:set cc=` clears the ruler; `:set nowrap` scrolls
  long lines. Open a `.py` and a `Makefile` (tabs) and confirm `→`.
  Open the Git tab's commit box and the Notes editor: no dots, no
  band.
- Cost: with the `~` popup, hold `j` for 10 s in `app.rs` (≈5k lines)
  in a single 200×60 client, before (`main`) and after: the process
  CPU% must be within 15 % of the baseline. Idle CPU (60 s, no input)
  must be unchanged — decorations run only inside `render`, which the
  settle window already gates. Also `cargo test -p kludge-buffer --
  --nocapture bench_paint_glyphs` prints the microseconds for one
  post-pass over 200×60 cells in `--release`; report it, do not assert
  on it.
- Noise to hold constant: no LSP server running for the file (rust-
  analyzer diagnostics trigger renders on their own), chat collapsed,
  terminal hidden, one client.

## Builder brief

You are implementing editor decorations in the kludge workspace at
`/Users/vgupta/source/rust/kludge`. Read the Design section above in
full; it encodes facts about edtui 0.11.3 that you must not re-derive
by guessing — verify them in
`~/.cargo/registry/src/index.crates.io-*/edtui-0.11.3/src/` when you
need detail: `state.rs` (`viewport_offset`, `cursor`, `lines`,
`highlights` are public), `state/view.rs` (defaults `wrap: true`,
`tab_width: 2`), `view.rs` lines 240–330 (`col_skips` is a *char*
skip used only when `wrap = false`; wrapping uses
`LineWrapper::wrap_spans`), `view/line_wrapper.rs` (`wrap_line`'s
greedy rule), `helper.rs::char_width`, `view/render_line.rs` (tabs are
replaced by `tab_width` spaces after wrapping).

1. **`crates/kludge-buffer/src/decorations.rs`.** Define:
   ```rust
   pub enum WhitespaceMode { None, Boundary, Trailing, Selection, All }
   pub enum IndentWidth { Auto, Fixed(usize) }
   pub struct RenderOpts { pub whitespace: WhitespaceMode, pub indent_guides: bool, pub indent_width: IndentWidth, pub cursor_line: bool, pub trailing_whitespace: bool, pub bracket_pairs: bool, pub rulers: Vec<u16>, pub tab_width: usize, pub wrap: bool }
   impl Default for RenderOpts // everything off, tab_width 2, wrap true — the pre-change look
   pub struct ScreenMap { rows: Vec<ScreenRow> } // ScreenRow { src_row: usize, cells: Vec<Option<(usize /*src col*/, bool /*first cell of a wide/tab char*/)>> }
   impl ScreenMap { pub fn build(lines: &edtui::Lines, offset: (usize, usize), area: Rect, wrap: bool, tab_width: usize) -> Self }
   pub fn paint_glyphs(buf: &mut ratatui::buffer::Buffer, area: Rect, map: &ScreenMap, state: &edtui::EditorState, opts: &RenderOpts, focused: bool, indent_width: usize)
   pub fn decoration_highlights(state: &edtui::EditorState, opts: &RenderOpts, focused: bool, visible_rows: Range<usize>, ext: Option<&str>, cache: &mut BracketCache) -> Vec<edtui::state::highlight::Highlight>
   pub struct BracketCache { depth_at_line: Vec<u32>, dirty: bool }
   pub fn detect_indent_width(lines: &edtui::Lines, tab_width: usize) -> usize
   ```
   `ScreenMap::build` must reproduce edtui exactly: iterate `lines
   .iter_row().skip(offset.1)`; with `wrap`, split each line with the
   greedy rule at `area.width`, one `ScreenRow` per segment, stop at
   `area.height` rows; without wrap, one row per line, skipping
   `offset.0` chars, then filling cells by `char_width`. A tab occupies
   `tab_width` cells, the first flagged `true`; a wide char occupies
   its width, first flagged `true`; cells past EOL are `None`.
   `paint_glyphs` only ever calls `cell.set_symbol` / `set_style` on
   cells the map resolves; it must not touch cells edtui painted the
   cursor into with a different symbol (compare `cell.symbol()` to the
   expected char/space before replacing — if it differs, skip the
   cell). Whitespace-mode rules and the guide/blank-line rule are in
   Design. Cursor-line extension: for the cursor's screen rows (a
   wrapped cursor line has several), set bg on every cell whose bg is
   `Color::Reset`.

2. **Bracket scanner.** `fn scan_line(chars: &[char], depth: u32,
   comment: Option<&str>) -> (Vec<(usize, BracketKind, u32 /*depth*/,
   bool /*matched*/)>, u32 /*depth after*/)` handling strings and
   comments as in Design; the prefix table stores depth after each
   line and is rebuilt in `BracketCache::ensure(lines, ext)` when
   `dirty`. Matching within the visible window uses a stack seeded
   from the cached depth; a closer with an empty stack is unmatched
   (Red). The cursor-pair search may leave the window: walk forward /
   backward from the cursor over at most 2 000 lines.

3. **`buffer.rs`.** Add `pub decor_dirty: bool` (initial `true`) and
   `bracket_cache: BracketCache`. Set `decor_dirty = true` in every
   place text is mutated: find them with `grep -n "handler.on_event\|
   lines = \|set_text\|from_str\|reload" crates/kludge-buffer/src/
   buffer.rs` and audit. Add `pub fn render_with_opts(&mut self, frame,
   area, focused, opts: &RenderOpts)`; `render_with_focus` calls it
   with `&RenderOpts::default()`. Inside: compute `visible_rows` from
   `viewport_offset().1` and `layout[0].height` (upper bound — wrap
   shows fewer); `let saved = self.editor.highlights.clone(); self
   .editor.highlights.extend(decoration_highlights(..))`; build the
   view with `.tab_width(opts.tab_width).wrap(opts.wrap)`; render;
   `self.editor.highlights = saved`; then `let map = ScreenMap::build
   (&self.editor.lines, self.editor.viewport_offset(), layout[0],
   opts.wrap, opts.tab_width); paint_glyphs(frame.buffer_mut(), ..)`;
   then the existing popups. Note `viewport_offset()` is read *after*
   the render because edtui updates the viewport during render.

4. **Editor tab.** Add `render_opts: RenderOpts` to `EditorTab`, built
   from `EditorConfig` in the constructor; pass `&self.render_opts` at
   the render call (~line 3089). Extend the `:set` match (~line 1221)
   with the toggles in Design; `:set list` re-applies the configured
   mode. Errors go through the existing status mechanism.

5. **Config.** Extend `EditorConfig` with the fields in Files, parse
   them next to `line_numbers`, defaults: `render_whitespace =
   "boundary"`, `indent_guides = true`, `indent_width = "auto"`,
   `cursor_line = true`, `trailing_whitespace = true`, `bracket_pairs =
   true`, `rulers = [100]`, `tab_width = 4`, `wrap = true`. Add each to
   `DEFAULT_TOML` under `[editor]` with a one-line comment; mention the
   dark-terminal assumption of the bg colours once.

6. **Tests** as listed. For the equivalence test, construct an
   `EditorState` from `Lines::from(text)`, set `cursor` for the scrolled
   fixture, build `EditorView::new(&mut state).theme(EditorTheme::
   default().hide_status_line()).wrap(w).tab_width(t)`, and call
   `Widget::render(view, rect, &mut buf)`; then `ScreenMap::build`
   with `state.viewport_offset()` read after the render. For the
   "hosts unchanged" test, capture `main`'s output first: `git stash`
   is not available to you — instead write the snapshot from a
   `Buffer::render` run *before* you change `buffer.rs`, commit it to
   the test as a string constant, and keep it passing.

7. **Docs** as listed in Files; add the `:set` table to the editor
   tab's `CLAUDE.md` and a CHANGELOG entry under Unreleased that names
   the `tab_width` 2 → 4 change.

Gates: `cargo build`, `cargo test --workspace`, `cargo check
--no-default-features -p kludge-core`, `cargo clippy --workspace`
with no new warnings. Then `cargo run -- --standalone` and perform the
Measurement checks by hand, including the Git commit box and Notes
editor; capture the `~` popup CPU figures before and after.

Report back: files touched with line counts; the new test names and
the `cargo test` summary line; clippy result; the equivalence test's
fixtures and that they pass; the CPU figures; and every place the
implementation had to deviate from this brief, with why. Do not
commit.
