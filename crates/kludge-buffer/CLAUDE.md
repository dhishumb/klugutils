# kludge-buffer — vim-modal text buffer

Shared `Buffer` used by anything that needs a vim-style modal
editor pane: the Editor tab, the Git tab's commit message + PR
body editors, the Notes inline editor, and the HTTP tab's
freeform body / scripts (where its parsing helpers are used even
though those panes don't pop the modal `Buffer` itself).

Wraps [`edtui`](https://crates.io/crates/edtui) with kludge-side
plumbing: file open / save, dirty tracking, LSP-attached
diagnostics + completion, DAP exec-line marker, ex-command
parsing, status line.

## Types

- **`Buffer`** — single document. Owns the `edtui::EditorState`,
  cursor, mode (`Normal` / `Insert` / `Visual` / `Search`), the
  on-disk path (if any), dirty flag, LSP attachments, breakpoint
  + exec-line markers.
- **`EditOutcome`** — what an event handle yielded:
  `Continue` / `Save` / `Quit { force }` / `OpenFile` /
  `Pending(action)`. Hosts (Editor tab, Notes modal, …) drain it.
- **`StatusKind`** — the buffer's status-line severity badge
  (`Info` / `Error`). Used by hosts that surface buffer messages
  in their own status row.
- **`PendingJump`** — LSP go-to-def payload (`path`, `line`,
  `col`). Drained by the host so it can `open_or_focus` the
  target before placing the cursor.

## Esc-to-close (host modals)

`Buffer::handle_event_closing_on_esc` is `handle_event` for modals where
a plain `Esc` closes (Files `I` inline edit, Notes editor — *not* the
git commit / PR boxes, where Esc would have to pick commit vs abort).
The decision is the pure `esc_closes(mode_was_normal, pending, clean) ->
EscOutcome`: not normal or anything pending → `PassThrough` (Esc keeps
its vim meaning); clean → `Close`, which runs `:q` itself; dirty →
`WarnDirty` (status `ESC_DIRTY_MSG`, nothing discarded).

- **Clean** is `has_unsaved_changes()`, the same check both `:q`
  branches use — one definition.
- **Pending** is `has_pending_input()`: `:` prompt, `Z` chord, any LSP
  popup, or an edtui operator chord. edtui keeps its partial key
  sequence private, so `edtui_chord_pending` probes a *clone* of the
  handler with `i` on a scratch `EditorState` — insert means nothing
  was pending. `edtui_chord_probe_tracks_operator_pending` pins that
  against the real keymap, so an edtui upgrade fails loudly.

## Shared documents (daemon)

Under the daemon the same file can be open in several sessions.
`src/shared.rs` holds one `DocEntry { text, version, dirty }` per path,
shared by every session; each view keeps its own `EditorState`, so
**cursor, mode and selection stay per-view** while the text is common.

- `Buffer::open(lsp, path, docs)` joins the shared entry. If another
  session has unsaved work in that file, **that text wins over disk** —
  otherwise opening it here would show stale content and saving would
  clobber their edits. `original_text` stays the on-disk bytes so
  `dirty` keeps its meaning.
- Publishing hooks into the three places that already recompute
  `dirty`, so the text is materialized once and reused.
- `sync_shared()` is called once per render by `EditorTab`. The common
  case is an integer version compare, so an idle buffer costs nothing.
- `adopt_text` assigns `editor.lines` rather than rebuilding
  `EditorState` — that's what preserves the cursor and vim mode — then
  clamps the cursor, since the new text may be shorter.

Pass `None` for `docs` when the buffer isn't a shared document: scratch
buffers, host-persisted ones (Notes, commit messages), and the
explorer's inline preview edit.

**Why not share the whole `Buffer`?** `edtui::EditorState` holds an
`Rc<RefCell<dyn ClipboardTrait>>` and so is `!Send` — it can't cross the
session threads. Sharing only the text turned out better anyway: it's
what gives each frame its own cursor.

**Limits.** Sync is whole-text, so two sessions editing the same file
simultaneously is last-writer-wins, not a merge; sequential handoff is
exact. Adopting a remote change rebuilds the local rope, so undo history
for those edits doesn't survive in the view that didn't make them. The
store is memory-only — unsaved work still dies with the server.

## Construction modes

- **`Buffer::open(lsp, path, docs)`** — join the shared document (or
  read from disk if nobody has it), attach LSP, ready to edit. Used by
  the Editor tab.
- **`Buffer::scratch_host_persisted(label, initial_text)`** —
  in-memory only, no file path. Caller persists via its own
  storage (e.g. Notes upserts to LanceDB on `:wq`). Used by Notes,
  Git commit message, PR body.

## Decorations (`src/decorations.rs`)

Whitespace glyphs / indent guides / cursor line / trailing whitespace /
rainbow brackets / rulers. Only the Editor tab asks for them:
`Buffer::render_with_opts(frame, area, focused, opts)` takes a
`RenderOpts`, and `Buffer::render` / `render_with_focus` pass
`RenderOpts::default()`, which is every feature off plus edtui's own
`tab_width: 2` / `wrap: true`. That default is what keeps the git
commit / PR / notes editors pixel-identical —
`host_render_matches_pre_decorations_snapshot` in `buffer.rs` pins it
to a snapshot taken before decorations existed.

**Two mechanisms, chosen by what the feature changes.**

- **Style only → an `edtui::Highlight`** appended before the
  `EditorView` render and truncated back off after (trailing
  whitespace, bracket colours). Document coordinates are wrap-aware for
  free, and edtui already splits syntax spans around highlights.
- **A different symbol → a post-pass over the ratatui cells**
  (`·`, `→`, guide `│`, the cursor band, the ruler tint). A
  `Highlight` cannot change a symbol, so this needs a screen map:
  which source `(row, col)` each cell shows.

**The screen map replicates edtui's layout, and a test proves it.**
`ScreenMap::build` re-implements `wrap_spans`' greedy break rule
(break when `width + char_width(ch) > max_width`, `char_width` =
`tab_width` for `\t`, else unicode width) and, for `wrap = false`, the
`col_skips` *char* skip. `decorations::tests::screen_map_matches_edtui_*`
renders each fixture through the real `EditorView` into a
`ratatui::buffer::Buffer` and asserts every resolved cell's symbol —
so an edtui upgrade fails loudly instead of drawing dots in the wrong
column. Fixtures: plain ASCII, tabs at width 2 and 4, a wrapped long
line, a `nowrap` line scrolled right, and one with `🦀` + `é`.

The map assumes the `EditorView` is given the rect with **no** edtui
block, status line or line-number gutter — kludge draws its own gutter,
so `content_main == area` inside edtui. If that ever changes, the map
has to subtract the gutter.

Two edtui facts worth knowing before touching this:

- edtui applies a highlight by replacing the **whole** style, and its
  own syntect path re-parses each line with fresh state (docstrings,
  block comments and fenced code lose their colour). So kludge does not
  hand edtui a real highlighter. `syntax.rs` owns the syntax set
  (two-face / bat grammars) and a per-buffer `SyntaxCache` of parser
  state; `syntax_overlay::flatten` merges syntax spans with the
  buffer's highlights and `decoration_highlights` into one **disjoint**
  set for the visible window, each run `.patch()`ed in order, and
  swaps it into `editor.highlights` only for the render. Overlays
  therefore layer on the token colour instead of wiping it. Don't
  re-add `EditorView::syntax_highlighter` with a real grammar, and
  don't parse from row 0 per render — `syntax_parses()` is the check.
  `decoration_highlights` still skips positions the buffer's own
  highlights cover, and the cursor-line band stays in the post-pass.
- The post-pass only writes a cell when the cell still holds the symbol
  the map predicts, and only sets a background where the existing one
  is `Color::Reset`. That is what keeps the cursor block, DAP line
  tints and diagnostics intact.

**The bracket scanner carries state across lines.** `scan_line(chars,
ScanState, Lang) -> (hits, ScanState)`, where `ScanState` is `{ depth,
in_string: Option<Quote>, in_block_comment }`. Resetting it per line
made a bracket inside a docstring, a block comment or a multi-line
string count as code — and because the depth table is cumulative, one
such bracket shifted every colour for the rest of the file and painted
a spurious red closer. `BracketCache` stores the state *after* each
line (`state_before(row)` reads it back); `decoration_highlights` seeds
the visible window from it, and `cursor_bracket_pair` seeds every row
it scans from it too, so the partner search doesn't match a `}` sitting
inside a comment.

`lang_for(ext) -> Lang` is the whole language table — what each
extension skips:

| Extensions | Line | Block | `'…'` | `"""…"""` |
| ---------- | ---- | ----- | ----- | --------- |
| `rs` `c` `cpp` `h` `js` `ts` `go` `java` `kt` `swift` `css` | `//` | `/* */` | char literal only | — |
| `py` | `#` | — | string | yes |
| `rb` `sh` `toml` `yaml` | `#` | — | string | — |
| `lua` | `--` | `--[[ ]]` | string | — |
| `sql` `hs` | `--` | — | — | — |
| anything else | — | — | — | — |

A plain `"…"` / `'…'` still open at end of line only carries into the
next line where `Lang::multiline_plain_strings` says it can — true for
`rs` / `rb` / `sh` / `sql` / `hs` and unknown extensions, false for
`py` / `js` / `ts` / `go` / `java` / `kt` / `swift` / `c` / `cpp` / `h` /
`css` / `lua` / `toml` / `yaml`, so that typing `x = '` in a Python file
doesn't de-colour every bracket below it until the quote is closed
(triple quotes and block comments still carry).

Two rules that are easy to get wrong: the **block** opener is checked
before the line-comment leader (lua's `--[[` starts with its own `--`),
and in a language *without* single-quoted strings `'` is not a string
delimiter — Rust lifetimes would otherwise swallow the rest of the file.
There, only a literal of the shape `'x'` / `'\x'` / `'\''` is stepped
over and a bare `'` is an ordinary character.

`decor_dirty` is set wherever `Buffer` mutates text. `render_with_opts`
consumes it once at the top — *before* either pass, since which passes
run depends on `RenderOpts` — and invalidates both the bracket prefix
table (`O(file)`) and the auto-detected indent width (`O(file)` when
nothing in the buffer is indented). The indent-width cache also keys on
`tab_width`, because `:set ts=` changes the answer for a tab-indented
file. Over-setting `decor_dirty` is cheap — a missed set costs a stale
colour, never a crash.

`decoration_highlights` narrows the buffer's own highlights to the
visible window once (`overlapping`) before the per-candidate `covered`
check. `existing` is the LSP diagnostic list and can run to hundreds of
entries, none of them near the window.

## Markdown formatter helpers

Pure functions on `Buffer` for the four toggle commands:

- `:heading` / `:H` — cycle plain → `# ` → `## ` → `### ` → plain
- `:list` / `:L` — toggle `- ` bullet
- `:check` / `:C` — cycle plain → `- [ ] ` → `- [x] ` → plain
- `:link` / `:K` — insert `[text](url)` at cursor

Hosted on `Buffer` (not Notes) so they work in any markdown
context — commit messages, PR bodies, notes alike.
