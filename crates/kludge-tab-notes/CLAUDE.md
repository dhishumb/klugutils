# kludge-tab-notes — Notes tab

Markdown notes persisted as rows in the LanceDB vector table
`notes/items`. Each row's payload_json is `{ title, body_md, tags,
created_at, updated_at }`; on save the editor re-embeds `title +
"\n" + body` via the shared `EmbeddingClient` and upserts.

Gated by the `tab-notes` cargo feature on `kludge-core`
(default-on).

## Views: Notes | DB

The tab has two views (`NotesView::{Notes, Db}`). The second is the DB
browser, handed in by kludge-core as a `Box<dyn Tab>`
(`with_db_view(Box::new(DbTab::new(..)))` under `tab-db`) - so this
crate never depends on `kludge-tab-db`. With a DB view the top row is
the header ` 1 Notes | 2 DB` (the view in front highlighted) and the
view renders below it; without one (`tab-notes` without `tab-db`) there
is no header and the notes take the whole area.

The Cloud tab's pattern (v3.18; it was `H` / `L`): `1` = Notes, `2` =
DB, claimed from the shell through `Tab::claims_digit_key` only while the
view in front doesn't capture input (`3`..`9` still jump kludge tabs),
and `]` / `[` cycle the two (neither view binds them). Shift and Release
are tolerated, Ctrl / Alt are not. While a filter, a search prompt or the
note editor types, every digit and bracket is text.

**Why `H` / `L` never switched** (the v3.17.1 report): the check
required `k.modifiers.is_empty()`, but a real terminal reports `L` as
`Char('L')` *with* `SHIFT` - only the unit tests (which press with
`NONE`) ever saw it switch. Digits arrive unshifted, and the new check
ignores Shift anyway.

The Notes view's own `Tab` surface is the inherent `notes_*` methods;
`impl Tab` routes each call to them or to the DB view: `render`,
`handle_event`, `captures_input`, `chat_context`, `hints` (+ `1/2`),
`hint_row` / `help_here` (the front view's Here table - `notes_here()`
per mode: browse, editing, a filter, vector search, the delete confirm,
a path prompt, detach - plus `1 / 2` and `] / [` while nothing is typed)
by the view in front; `help_sections` the front view's first, then a `Notes tab -
views` section, then the other's (so the chat's help text knows both);
`take_pending_action` the notes' then the DB's (its vector hit's
`OpenInEditorTab`); `config_changed` / `profile_changed` /
`shed_caches` to the DB view always; `poll` to the DB view once it has
been shown (`db_seen`), so a delete finishing after `1` still merges.
`view()` / `db_view_mut()` are for the shell's tests. Tests:
`digits_switch_between_notes_and_the_db_view` (a recording stub DB
view: `2` shows DB, `1` back, `]` / `[` cycle with Shift too, a typing DB
view keeps the digit), `digits_typed_while_editing_a_note_stay_text`,
`without_a_db_view_notes_is_the_whole_tab`; kludge-core's
`notes_2_shows_the_db_view_which_deletes_and_compacts` over a real
(isolated) store (and `3` still jumps to tab 3),
`cloud_takes_one_to_three_and_other_digits_still_jump`.

## Edit flow

Inline `kludge_buffer::Buffer` popup via
`Buffer::scratch_host_persisted`. New / edit operates on an
in-memory scratch buffer; on `EditOutcome::Quit { force: false }`
the tab reads `Buffer::text()`, parses `# Title` out of the first
line, embeds the combined text, and upserts directly via
`vec.upsert`. No on-disk scratchpad.

`force: true` discards. A clean quit whose text still equals what was
opened (`:q`, `Esc`, or `:wq` on an untouched note) saves nothing — no
re-embed, no `updated_at` bump, and a bare `n` doesn't leave an
"Untitled" note behind.

`Esc` in normal mode on a clean buffer closes back to Browse, exactly
as `:q` (it runs `:q`, via `Buffer::handle_event_closing_on_esc`). From
insert/visual it returns to normal, after an operator (`d`, `g`, `Z`)
it cancels the chord, and it clears a `:` / `/` prompt first. Dirty,
it stays open with `unsaved changes | :wq to save, :q! to discard`.

## Caching

`reload()` builds both `notes: Vec<NoteSummary>` and `details:
HashMap<String, NotePayload>` from the same `vec.list` call.
`refresh_detail` on cursor move is a HashMap lookup by id, not a
re-scan of the full table.

## Backlinks

A third map, `backlinks: HashMap<String, Vec<String>>`, is built
in the same `reload()` pass via `build_backlinks` over every
`(title, body)` pair. Keys are lowercased target titles (matches
the case-insensitive resolution in `follow_link`); values are the
deduped, sorted list of source titles that reference the target
via `[[link]]`. Each (source, target) pair counts once even if
the body repeats the link.

The detail pane shows a "<- backlinks (N)" footer when the focused
note is referenced by anything else. Layout reserves
`footer_height` rows at the bottom of the inner rect; the body
takes whatever's left, so the existing `parse_body_segments` clip
marker stays accurate. No new keybinding — to navigate to a
source, switch focus to the list pane and pick it (the entry is
underlined cyan for visibility, but not directly clickable in v2).

## Keybindings (browse mode)

| Key | Action                                        |
| --- | --------------------------------------------- |
| `j`/`k` | Move cursor in the list                   |
| `n` | New note (inline editor)                      |
| `e` | Edit selected note (inline editor)            |
| `d` | Delete selected note (`y/N` confirm)          |
| `/` | Filter prompt (substring on title)            |
| `t` | Filter by tag substring                       |
| `C` | Filter by category substring                  |
| `s` | Vector search prompt ("**s**earch")           |
| `R` | Reload from store                             |
| `1` / `2`, `]` / `[` | The Notes / DB view (with `tab-db`) |

## Categories

`NotePayload` carries an `Option<String> category` that holds a
slash-delimited path (`work/projects/X`). Assignment happens via
the front-matter (`category: work/projects/X`) when the note is
edited; setting `category:` with an empty value clears it. Notes
sort in the list by `(pinned, category, updated_at)` so same-
category entries cluster together; the category renders as a
`[work/projects/X]` magenta prefix on each list line. `C` opens a
substring filter against the category path.

## Migration

On chat startup, `migrate_orphan_attachments` walks every loaded
note and injects a `![alt](kludge://image/<id>)` line into the
body for any attachment whose id doesn't already appear there.
Idempotent — re-runs find nothing to fix; the touched notes
re-upsert so the migration is persistent.

Vector search is bound to `s` (not `\\`) because the global
chat-toggle owns `\\` and Notes browse mode doesn't capture input.
Modal contexts (filter, editing, delete confirm) capture every key
via `Tab::captures_input`, so global shortcuts are inert inside
them.

## The detail pane is a vim viewer

The root `CLAUDE.md` rule. In browse mode with the detail focused (`l` /
`Enter` from the list) the note's body is a
`kludge_buffer::json_view::ViewerPane` (`detail_pane`, rebuilt by
`ensure_detail_pane` when the body text changes; `wiki_segments`
colours `[[links]]` like the old renderer). `detail_view_key` takes:
`h` at column 0 / `Esc` (nothing to drop) -> the list, `Enter` -> edit,
the note keys that don't collide (`f` follow, `P` pin, `t` / `C`
filters, `s` search, `R`, `Tab`) pass to the browse handler; the rest
is the vocabulary (motions, counts, `v` / `V` + `y`, `yy`, `Y`, `/` `?`
`n` `N`); yanks go to the editor's `Registers` (`regs`; tests
`set_registers(Registers::in_memory())`); the edit keys (`i a o d c x p
u`) are inert - `n` / `e` / `d` / `i` / `a` / `E` / `/` are list keys
now. A note **with images** keeps the inline image layout while the
detail is not focused; focusing it shows the text (image references as
their markdown lines) as the viewer. The title reads `Title  L3/12
read-only`. With the detail focused the tab claims digits (counts) and
`?` - the `Notes | DB` wrapper asks the front view first
(`front_viewer_claims`, delegated to the DB view's own claims), so `1` /
`2` switch views from the list, `]` / `[` from anywhere. Here:
`NOTES_DETAIL_HERE`. Test: `the_detail_is_a_vim_viewer` (plan test 7);
the glyph guard's `notes:detail-visual`.

## The detail renders markdown

The detail shows the note **rendered** (`kludge_buffer::markdown`):
`detail_md` (a `MarkdownView`, rebuilt by `ensure_detail_md` when the
body changes), laid out to the pane before the title is drawn (`L3/12
read-only rendered`), with `wiki_segments` laid over it (`[[known]]`
cyan, `[[unknown]]` red). `r` (list or detail) flips `raw`: the raw
`detail_pane` as before. `detail_front()` is whichever is shown, so the
viewer keys hit it. The image layout's text runs (an unfocused note
with images, a search hit) render through `md_lines` unless `raw`. `O`
(list or detail) writes the note (`# Title` + body) to
`$TMPDIR/kludge-notes/<slug>.md` and runs `[ui] markdown_viewer` on it
(default `mdx`; missing or empty: the OS opener) with the session's child env
(`with_session(ctx)`, set by kludge-core) - both on a worker
(`markdown::launch_external_text`); `poll` puts the report in the
status. Tests: `the_detail_renders_r_shows_raw_and_o_launches_on_a_temp_file`,
`the_detail_is_a_vim_viewer` (now over list rows); the glyph guard's
`notes:md-render`.

## Image attachments

`i` (from the list) prompts for an image file path; on Enter
the file is read (≤ 8MB), decoded via `image` to confirm format
and dimensions, sha256-hashed, and the raw bytes get stored under
the sibling KV table `notes/images` keyed by the truncated digest.
A `NoteAttachment` entry (id · kind · alt · width · height ·
bytes_len) is appended to the note's payload; the row is re-
upserted to the vector store with a fresh embedding.

The detail pane renders images **inline**: attach inserts a
standard markdown image reference into the body using the
`kludge://image/<id>` URL scheme (e.g.
`![my screenshot](kludge://image/abc123)`), and the renderer
parses the body into `Text` / `ImageRef` segments via
`parse_body_segments` and stacks each segment in its own vertical
sub-rect inside the detail pane. Images claim a fixed 10-row block
plus a one-line caption (alt · WxH · KB). Decoded
`StatefulProtocol`s are cached on the tab in
`image_cache: HashMap<id, StatefulProtocol>` so we don't re-decode
every frame. The `Picker` is shared with the Explorer tab via a
clone at `App::new` time.

To reposition an image, the user enters edit mode (`e`) and moves
the `![...](kludge://image/...)` line anywhere in the body. Image
references must be **on their own line** (leading whitespace
tolerated) — mid-sentence refs fall through to plain text, since
true inline-in-paragraph rendering isn't supported by
`ratatui-image`.

`a` (from the list; it was the detail pane's `da` chord - `a` / `d`
are inert edit keys in the detail viewer now) opens a digit prompt;
pressing `0`-`9` removes the Nth attachment from the focused note. We strip the
matching `kludge://image/<id>` reference line from the body and
drop the cached protocol. The bytes stay in `notes/images` for now
— future GC sweep can clean orphans.

## Out of scope (v2)

- Mid-sentence inline image references (today refs must be on their
  own line). True paragraph-internal images would need a custom
  line-layout pass that yields heights per inline image — beyond
  what ratatui's Paragraph provides.
- Clipboard paste (attach-from-clipboard). The clipboard adapter
  for image MIME-types is platform-specific work.
- Org-mode-style formatting affordances inside the inline editor
  (heading toggles, list bullets, checkboxes, easy link insertion).
