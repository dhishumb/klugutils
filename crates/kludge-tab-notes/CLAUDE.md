# kludge-tab-notes — Notes tab

Markdown notes persisted as rows in the vector table `notes/items`
(full-text indexed by the store: `fts_notes`). Each row's payload is `{ title, body_md, tags,
pinned, attachments, category, created_at, updated_at, source_path?,
conflict? }`; on save the editor re-embeds `title + "\n" + body` via
the shared `EmbeddingClient` and upserts.

Modules: `lib.rs` (the tab: modes, keys, render, the Here tables),
`store.rs` (`NoteStore`: the vector table + `notes/trash` +
`notes/images` as one surface - the tab, the importer, the vault and the
CLI share it; its writes embed with `block_on`, so never from inside a
tokio task), `import.rs` (`import_dir`, `ImportReport`), `vault.rs`
(`reconcile`, `VaultSync`), `links.rs` (link forms, `resolve`,
`CodeLookup` / `WorkspaceCode`, `link_at`, the autocomplete matcher),
`related.rs`, `graph.rs`, `templates.rs`, `features.rs` (the tab-side
glue for all of these), `code_links.rs` (the `notes/code_links` writer),
`hubs.rs` (the repo hub notes, public), `add.rs` (`NewNote` /
`add_note`: `kludge notes add`), `cli.rs` (public, read-only: what `kl
notes ls / show / search / daily / links` print - `NoteRecord`,
`all_notes` newest first over `store::list_payloads`, `find_note` (exact
title, id, any case, unique prefix; `TitleMatch::Ambiguous`), `search`
(`fts_notes`), `related` (the caller embeds), `daily` (the tab's
`open_daily` rule: `Daily/<date>`, else the `daily` template expanded),
`backlinks` (`features::build_backlink_lines`), `code_links_of`
(`notes/code_links` rows naming the note); tests `cli::tests`; the verbs'
tests are kludge-core's `notes_cmd::tests`), `tab_tests.rs` / `test_support.rs`
(in-memory `MemKv` / `MemVec` with a real cosine search, the fake
model).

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

Inline `kludge_buffer::Buffer` via `Buffer::scratch_host_persisted`,
drawn over the **whole tab body** on the terminal's own background
(`overlay::clear_plain`, not the `[ui] overlay_background` fill - an
editor inherits the palette like the Editor tab; the `[[` autocomplete
popup over it keeps the fill). It soft-wraps, so `j` / `k` step by
screen row (kludge-buffer's display-row motions) and a long paragraph
can be edited mid-sentence. New / edit operates on an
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

## `/` is full text

`/` (`Mode::Filter`) asks the store's FTS5 index (`KvStore::text_search`
-> `search(NOTES_TABLE, q, 200)`) on every key that changes the query
(`refresh_fts`, also after `reload`; never in `render`) and keeps the
`(id, snippet)` hits in `fts`; `visible_notes` lists them best first,
`render_list` appends ` ~ <snippet>` (matched words in `[ ]`) and the
title reads `Notes | /<q> (N full-text)`. Every word must match, each
as a prefix; the store keeps the index in step with every write itself.
Over a store without one (the in-memory test stores) `/` is the old
title substring filter. Test:
`tab_tests::slash_is_full_text_over_the_store_with_snippets`.

## Caching

`reload()` builds both `notes: Vec<NoteSummary>` and `details:
HashMap<String, NotePayload>` from the same `vec.list` call.
`refresh_detail` on cursor move is a HashMap lookup by id, not a
re-scan of the full table.

## Links, backlinks, Related (v3.34)

`links.rs`: `parse_link` splits `[[target#anchor|alias]]`; `link_key`
(the lowercased target) is what backlinks and the graph key on, so
`[[Beta#H|b]]` counts as a link to Beta. `resolve(inner, notes, code)`:
a note title (case-insensitive) wins; else a target that
`looks_like_file` (an extension, no spaces) goes through the
`CodeLookup` - `resolve_file`, then `symbol_line` for `#symbol`.
`WorkspaceCode` (built in `with_session` from `ctx.cwd()`; tests
`set_code_lookup`) walks the workspace once on a `kludge-notes-walk`
thread on first use (hidden / `target` / `node_modules` / `dist` /
`build` skipped, 20k cap), finds a symbol by reading the file
(`find_symbol`: a declaration keyword then the name, else the first
whole-word line), and gives Related the coder index's chunks
(`INDEX_TABLES[0]`, searched with the note's embedding; `CodeHit` carries
the chunk's `symbol` / `kind` from its payload since 5.0, and the row
reads `kind qualname  path:start-end` - `related::code_row`, test
`related::tests::a_code_row_names_its_symbol` - else `path:start-end`).
Since K2 code links resolve through the index's symbol table first
(`CodeLookup::symbol_in_index`), the file scan (`find_symbol`) is the
fallback for an unindexed file - see "K2" below.

`f` from the list: the first link that resolves (else the first miss's
message). From the detail, and `gf` (caught in `detail_view_key` while
the viewer's `g` chord is pending): `link_at(line, col)` on the front
pane's cursor line - the link under the cursor, else the next on the
line, else the last. A note link selects the note; `#Heading` focuses
the detail and runs the viewer's search for it; a code link posts
`TabAction::OpenAt { line }`.

Backlinks: `build_backlinks` (titles, kept for the old tests) and
`features::build_backlink_lines` (one `Backlink { source_id,
source_title, line, text }` per linking line), both in `reload()`. The
detail's footer became the **Links section** (`render_links`, at most
2/5 of the pane, under the body): backlinks, then Related notes, then
Related code; `Pane::Links` is its focus (`b` from the list; the
handler's `Tab` cycle list -> detail -> links only runs in direct-event
tests: the shell keeps `Tab` for tab cycling, Notes doesn't
`claims_tab_key`), `links_cursor` over `link_rows()`.

Related (`related.rs`): `refresh_detail` -> `schedule_related` (once per
note id, `related_for`) -> `related_due` (250 ms debounce) -> `poll`
-> `start_related`: unavailable embedder -> `Failed(reason)`; not
resident -> `Idle` (re-armed while `is_loading`); else `Loading` and
`related::spawn` on the **blocking pool** (`spawn_blocking` +
`Handle::block_on(embed_if_resident)` - the store's own `block_on`
panics inside an async task; the vector search `s` was moved there too).
`L` = `begin_load`. `after_write` re-schedules.

**`s` never shows a failure as `0 hits` (6.7).** `submit_search` runs
`run_vector_search` on the blocking pool: `Msg::SearchResults { hits:
Result<Vec<NoteSummary>, String> }` - an embed error is `embed failed -
<reason>`, a store error is the store's text whole (a dimension
mismatch names both). `SearchState { ran, error }`: until a search has
answered the current query the title reads `Notes | search <q> (Enter
searches)` (the reported "`search auth (0 hits)`" was this state: the
title said `0 hits` from the first key typed, before anything ran, and a
failed run looked the same); then `(N hits)` or `(failed: <reason>)`,
the status `vector search failed: <reason>`. Tests:
`tab_tests::{a_typed_query_says_enter_searches_never_zero_hits,
s_with_a_failing_embedder_shows_the_reason,
s_over_a_store_at_another_dimension_names_both}`.

**A failed save keeps the text.** `finalize_edit`'s embed / serialize /
upsert errors go through `keep_editing`: the editor goes back up with
the buffer as it was (dirty), the buffer's and the tab's status `not
saved: embed failed - <reason>; text kept`. Test:
`tab_tests::a_save_with_a_failing_embedder_keeps_the_editor_and_the_text`.

Autocomplete (`features::update_autocomplete` after every key the
editor took, `autocomplete_key` before it): only in edtui insert mode,
`open_link_prefix` on the cursor line, `links::complete` (titles then
files, prefix before substring, 10). The popup is the tab's own (drawn
over the editor's bottom): `Buffer`'s LSP `CompletionUi` is not
exported from kludge-buffer. Accept rewrites the line with
`set_text_edited` and puts the cursor after `]]` (not separately
undoable).

## Graph, trash, templates, daily, import, vault

- `G` (list) -> `Mode::Graph`: `LinkGraph::build` over `details`,
  `tree(id)` two levels, `filter_rows` keeps matches and their parents.
  `End` took over the list's "bottom".
- `d` -> `trash_at_cursor` (`NoteStore::trash`: the payload into
  `notes/trash` as `{note, trashed_at}`, the vector row deleted), no
  confirm. `T` -> `Mode::Trash` (`r` / `Enter` restore = re-embed, `x`
  -> `Mode::PurgeConfirm`). `apply_notes_config` purges by
  `[notes] trash_days` once per tab (`purged`). The old `DeleteConfirm`
  mode is gone.
- `n` -> `start_new_or_pick`: notes whose category `is_template`
  (`[notes] templates`) -> `Mode::TemplatePick`; `start_from_template`
  expands `{{date}} {{time}} {{title}}` (chrono, local) and opens an
  unsaved editor (`open_new_editor`).
- `<leader> d`: the shell replays a non-chord leader to a non-capturing
  tab, so in Browse a `KeyCode::Char(self.leader)` (from `[editor]
  leader`, never a `Char(' ')` literal - the key-scan guard) arms
  `leader_armed` and a following `d` runs `open_daily`. The sheet lists
  it through the new `Tab::leader_rows` (`[("d", "daily note")]` while
  browsing; kludge-core's `which_key_pending` appends a tab's rows).
- `I` -> `Mode::ImportPrompt`; `start_import` runs `import_dir`
  (category from path) on a `kludge-notes-import` thread, `Msg::Imported`.
- `[notes] vault` -> `apply_notes_config` -> `VaultSync::shared(root,
  store)`: one `kludge-notes-vault` thread + `notify` watcher per vault
  folder for the whole process (a `Weak` registry; the last tab dropping
  it stops the thread). No vault, no thread. Every write calls
  `after_write` -> `sync()`; the worker debounces 200 ms and runs
  `reconcile`; tabs reload when `generation()` moves and show the
  pass's `status()` line (sequence-numbered, so every session shows it).
  `R` also asks for a pass. The rules table is in `vault.rs`'s module
  docs and docs/guides/notes.md.

Tests: `import::tests::import_a_fixture_folder` (plan 1),
`vault::tests::{the_vault_syncs_both_ways, the_watcher_runs_on_a_worker,
a_missing_vault_folder_trashes_nothing}` (plan 2),
`tab_tests::trash_list_restore_and_purge` (3),
`links::tests::each_link_form_resolves`,
`tab_tests::{f_follows_the_link_under_the_cursor,
autocomplete_completes_titles_and_files}` (4),
`tab_tests::{links_section_backlinks_and_related,
g_opens_the_graph_and_enter_jumps, templates_and_the_daily_note}`,
`graph::tests`, `templates::tests` (5),
`tab_tests::{the_vault_starts_only_when_set_and_a_save_writes_the_file,
help_lists_every_new_key, each_new_state_has_a_here_table}`; kludge-core
`uniform_leader_tests::the_sheet_lists_a_tabs_own_leader_chords`, the
glyph guard's `notes:graph` / `notes:trash` / `notes:links`. Timing
(`#[ignore]`): `import::tests::import_1000_notes_timing`,
`related::tests::related_refresh_timing`.

## Keybindings (browse mode)

| Key | Action                                        |
| --- | --------------------------------------------- |
| `j`/`k` | Move cursor in the list                   |
| `g` / `End` | Top / bottom of the list              |
| `h` / `l`, `b` | Focus list / detail / the Links section |
| `n` | New note: the template picker - `(blank)`, `decision` (built in unless you have your own), your templates |
| `e` | Edit selected note (inline editor)            |
| `d` | Move the note to the trash                    |
| `T` | The trash (`r` / `Enter` restore, `x` purge, `y` confirms) |
| `f` / `gf` | Follow a link (detail: under the cursor; `gf` in the detail) |
| `G` | The link graph (`Enter` jumps, `/` filters)   |
| `L` | Load the embedder for Related                 |
| `I` | Import a folder (category from the folder path) |
| `<leader> d` | Today's daily note in the editor     |
| `/` | Full-text search: titles, bodies, tags, best match first, a `~ snippet` on each row (a title substring filter over a store without a text index) |
| `t` | Filter by tag substring                       |
| `C` | Filter by category substring                  |
| `s` | Vector search prompt ("**s**earch"): type, `Enter` runs it; `Up` / `Down` move through the hits (`j` / `k` are query text) |
| `R` | Reload from store (and sync the vault)        |
| `1` / `2`, `]` / `[` | The Notes / DB view (with `tab-db`) |
| `[[` (editor, insert) | Autocomplete titles / files: `Tab` / `Down`, `S-Tab` / `Up`, `Enter`, `Esc` |

## K2: decisions, repo-qualified code links, repo hubs, the graph's code rows

Plan: `docs/plans/kg-slice-2.md` sections 2-5.

- **`[[repo:path#symbol]]`** (`links.rs`): `parse_link` keeps `target`
  whole (the repo prefix included: backlinks and titles key on it) and
  adds `repo` / `path` (`split_repo`: the text before the first `:`
  when that comes before any `/`, holds no `.` / `\` / whitespace, and
  the rest doesn't start with whitespace - `Decision: x` stays a title).
  `resolve`: a note title (the whole target) wins; a `path` that
  `looks_like_file` asks `CodeLookup::symbol_in_index(repo, path,
  symbol)` (an empty symbol + a repo: the file in that repo's root,
  line 0 -> `None`), then the workspace walk as before. `code_link`
  is the one test "is this a code link" (`notes/code_links`, the
  graph). `CodeLookup` gained defaulted `symbol_in_index`,
  `file_symbols` (the `[[file#` autocomplete: `complete_symbols`),
  `code_node` and `uses` (the graph); `WorkspaceCode::with_index` holds
  the shared `Arc<Index>` (`NotesTab::with_index`, set by kludge-core):
  `Index::symbol(None, "path#symbol")` filtered by `repo_matches` (the
  root's last segment or the canonical path) and `path_matches`, the
  file's root from `indexed_roots()` (`root_for`), `symbols_in`,
  `edges_out` / `edges_in` (`index_uses`, 10 each). `file_symbols`
  caches the last `(repo, path)` answer, so typing after `#` narrows in
  memory.
- **`notes/code_links`** (`code_links.rs`, shape in
  `kludge_tab_api::code_links`): `build` over every note (one entry per
  (note, body line) under `(repo, path, symbol)` as written), `write`
  replaces the table (`clear` + `put_many`, `_gen` + 1) only when it
  differs from what is there (`read`), so a reload with nothing changed
  writes nothing and readers don't re-read. Called from `reload()`
  (every save / trash / restore / import / vault pass) and `add_note`.
  Not in `INDEX_TABLES` (`kludge db clear-index` leaves it).
- **The decision template** (`templates.rs`): `DECISION_TEMPLATE`,
  `expand_with_links` (`{{links}}` = `- [[link]]` lines),
  `decision_title` (`Decision: <subject>`), `decision_tags` (`decision`
  + `repo:<repo>`). The picker's ids lead with `BUILTIN_DECISION_ID`
  unless a template titled `decision` exists (`user_decision_template`);
  either pick runs `start_decision("", "", "")`.
  `[notes] decisions_category` (`decisions`) files it.
- **`Tab::open_target`** (`features::open_notes_target`, the Notes view
  in front first): `new:decision:<repo>:<path>#<symbol>` ->
  `start_decision` (the template, `{{links}}` the link, the tags, the
  category, the editor's cursor on the line under `## Context`);
  `note:<id>:<line>` -> the note selected, the detail focused, the
  viewer's search on that body line's text (a reload first when the id
  is new). While a note is being edited both are refused with a status
  line (nothing lost).
- **Repo hubs** (`hubs.rs`, public): `materialise(store, hubs) -> usize`
  writes `repo: <name>` (id `hub-<sha8 of the root>`, category `repos`,
  tags `repo:<name>` + `generated`) per `RepoHub`: a generated header,
  `## Languages`, `## Layout`, `## Entry points`, `## Dependencies`
  (`depends on: [[repo: x]]` for a dep naming another hub's package),
  `## Decisions` (`[[Title]]` of notes tagged `decision` + `repo:<name>`,
  newest first), then the existing note's `## Notes` section verbatim
  (`user_section`). Unchanged text -> not written (no re-embed); a hub
  gone -> its note left. `is_hub(tags)` is the `@ ` mark (the list, the
  graph) and the vault's `generated: true` (`render_file`; `parse_file`
  puts the tag back from the flag). Callers: kludge-core
  (`notes_cmd::materialise_hubs` / `hub_hook`, `Services::after_index`:
  the `KgIndex` handler, `!index`'s worker, `NotesAdd`; the upgrade
  pass's `on_run_done` is B1's, wired at the merge) and the tab itself
  (`refresh_hubs`: on `with_index`, `R` - when `any_stale` - and after a
  decision note is saved, forced) on a `kludge-notes-hubs` thread
  (`Msg::Hubs(n)` reloads).
- **The graph** (`graph.rs`): `GraphRow.kind: RowKind::{Note, Hub,
  Code { node, link }, Uses(CodeNode), Missing}` -> `* ` root, `-> ` /
  `<- `, `@ `, `# `, `? `; `LinkGraph::build` over `(id, payload)`,
  `tree(root, depth, code)` (`DEFAULT_DEPTH` 2, `MAX_DEPTH` 3; a code
  row expands to its `uses` rows while `depth < max`). `GraphView`
  keeps `root` / `depth`; `1` / `2` / `3` rebuild it (`graph_rows`),
  claimed through `claims_digit_key` while the graph is up; `Enter`
  (`graph_enter`): a note / hub selects it, `#` posts
  `TabAction::OpenAt`, an unindexed `#` falls back to `links::resolve`.
  Title `graph | depth N (1-3) | Enter jump  / filter  Esc back`.
- **`kludge notes add`** (`add.rs`): `NewNote { title, template, links,
  tags, category, body }`, `compose` (the user's template of that title
  in the templates category, else the built-in decision one, else an
  error; a body replaces the template text and gets `## Links` for
  links it lacks; decision tags for every repo the links name; the
  decisions category) and `add_note` (embed, upsert, rebuild
  `notes/code_links`).
- Tests: `links::tests::{repo_qualified_links_resolve_through_the_index,
  symbols_complete_after_the_hash, workspace_code_reads_a_real_index}`
  (a real SQLite index over a Python fixture: the symbol line, the
  file's symbols, `uses` both ways), `templates::tests::
  the_decision_template_expands_with_links`, `code_links::tests::
  code_links_are_keyed_by_repo_path_symbol`, `hubs::tests::
  {materialise_twice_keeps_the_users_section,
  the_vault_file_says_generated}`, `add::tests::{a_decision_note_from_the_cli,
  a_users_decision_template_wins}`, `graph::tests::{the_graph_tree_of_three_notes,
  code_and_hub_rows}`, `tab_tests::{code_links_follow_a_save_and_a_trash,
  open_target_makes_a_decision_and_opens_a_note_at_a_line,
  n_offers_the_decision_template,
  the_graph_shows_code_and_hub_rows_and_takes_the_depth_keys,
  help_lists_the_k2_keys}`; kludge-core `notes_cmd::tests::
  {add_args_parse, add_writes_a_decision_note_to_the_store}`,
  `server::tests::notes_add_and_the_hub_notes_run_in_the_server`, the
  glyph guard's `notes:graph` (a `#` row: the guard note links
  `[[guard:src/lib.rs#run]]`).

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
(`with_session(ctx)`, set by kludge-core): the file is written on the
key press, then `markdown::open_external` - a terminal viewer is posted
as `TabAction::SuspendAndRun` (`viewer_running`; `after_resume(false)`
puts `<name> exited with an error` in the status, other resumes go to
the DB view), the opener runs detached and `poll` puts its report in the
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
