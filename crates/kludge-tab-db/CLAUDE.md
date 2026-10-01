# kludge-tab-db — the DB view (inside the Notes tab)

Since the v3.15 feedback this is **not a tab of its own**: kludge-core
builds a `DbTab` and hands it to `NotesTab::with_db_view` as a
`Box<dyn Tab>`, and the Notes tab shows it as its second view (`1 Notes
| 2 DB` across the top, `1` / `2` or `]` / `[` switch; Notes forwards
`poll`, `config_changed`, `shed_caches`, `captures_input`,
`help_sections`, `hints`, `hint_row`, `help_here`, `chat_context` and
`take_pending_action`). Feature `tab-db`
still gates it and implies `tab-notes`. It still implements `Tab`
whole - keys, footer, help - so it doesn't know it is embedded.

Browser over the embedded LanceDB plus a vector-search front end for
the coder index, with three writes to clean it up (`d` / `D` / `C`). Three columns: **Trees** (left,
~22%) · **Entries** (middle, ~33%) · **Detail** (right, fill).

Trees are discovered via `KvStore::tables()` so anything new shows
up on refresh — no per-tab registration. Names containing `/` indent
under their parent (e.g. `coder/index/chunks` nests under
`coder/index/…`), and each row shows the cached `tree.len()` count and,
once `KvStore::tables_with_stats` has come back (a blocking task started
on the first `poll`, never in `new` - the thread audit counts), its size
on disk: `items (2, 2.7K)`.
Keys load lazily in batches of 200; `M` fetches the next batch.
Only the value at the focused key is decoded, so big trees stay
snappy.

The Detail column tries JSON first (pretty-printed), and falls back
to a 256-byte hex+ascii preview with a `(binary, N bytes)` header
for non-JSON payloads (e.g. the HNSW bincode blob).

## Keybindings

| Key            | Action                                  |
| -------------- | --------------------------------------- |
| `j` / `k` (or `↓` / `↑`) | Move cursor in the focused column |
| `Enter` (browse) | Trees: focus Entries (open the table); Entries: focus Detail |
| `?` / `F1`     | The help modal (the shell's): `?` in browse, `F1` while a prompt captures input |
| `h` / `l` (or `←` / `→`) | Move focus left / right between Trees ↔ Entries ↔ Detail |
| `Tab` / `S-Tab`| Cycle focus through the three panes     |
| `g` / `G`      | Top / bottom of the focused column      |
| `R`            | Re-discover trees and reload current tree |
| `M`            | Browse mode: load next 200 keys. Vector mode: double top-K (capped at 200) and re-run. |
| `/`            | Open inline filter prompt — live substring filter (case-insensitive) on keys; `Esc` cancels, `Enter` confirms (filter persists) |
| `v`            | Open vector-search prompt over the coder index |
| `Enter` (vector mode) | Open the focused chunk's file in the Editor tab (via `TabAction::OpenInEditorTab`) |
| `Esc` (vector mode)   | Close the vector overlay and return to browse |
| `d` (Entries)  | Delete the selected row: `delete `k` from `t`? y/n` |
| `D`            | Drop the focused table: a `Form` wanting its name typed (rows), a y/n (empty); `PROTECTED` (`config/docs`, `env/profiles`) refused with a pointer to `kludge db drop --force` |
| `C`            | Compact the focused table (`KvStore::compact`) |

## Footer

A permanent one-line key row under the status line (`footer()`, drawn
by `render_footer`; `render` splits the area into panes / status /
footer), per pane and prompt:

| State | Footer |
| ----- | ------ |
| Trees | `j/k move  Enter open  D drop  C compact  / filter  v search  ? help` |
| Entries | `j/k move  Enter open  d delete  D drop  C compact  / filter  ? help` |
| Detail | `h back  D drop  C compact  / filter  ? help` |
| vector results | `j/k move  Enter open in Editor  M more  Esc close  ? help` |
| `/` filter typing | `type to filter keys  Enter keep  Backspace erase  Esc cancel  F1 help` |
| vector query typing | `type a query  Enter search  Esc cancel  F1 help` |
| `d` / empty `D` confirm | `y confirm  any other key cancels  F1 help` |
| `D` name form | `type the table's name  Enter drop  Esc cancel  F1 help` |

While a prompt captures input `?` is a character, so those rows name
`F1` - the shell's global help key, which reaches the modal from an
input-capturing tab (`is_global_help_key`). `help_sections` lists every
key with a one-line description (`help_lists_every_key`). Tests:
`the_footer_names_the_keys_per_pane`, `help_lists_every_key`; in
kludge-core `tab_order_tests::notes_2_shows_the_db_view_which_deletes_and_compacts`
(`?` in browse and `F1` in the filter open the modal) and the glyph
guard's `db:tables-footer` / `db:filter-footer`.

## Writes

`d` / `D` / `C` open a `Modal` (confirm via `profile_grid::render_confirm`,
the typed name via `kludge_tab_api::Form` - both `overlay::clear`ed,
ASCII) that owns every key (`captures_input`). The write (`Write::{Delete,
Drop, Compact}`) runs in `spawn_blocking` with `run_write`, which
re-checks `PROTECTED`, then reads `tables_with_stats`; the `DbMsg::Done`
is merged in `poll` (`merge_done`: the status line, the deleted key
leaves the entry list, a drop rebuilds the tree, sizes refresh).
`render` merges nothing. The server's session thread owns the tab, so
these writes are "through the server" by construction.

Tests: `write_tests` over a recording in-memory `KvStore` (`RecKv`, a
multi-thread runtime): the size column, `d` + `n` / `y`, `D` typed
wrong / right / protected / empty, `C`; every popup screen ASCII. The
glyph guard's `db:delete-confirm` / `db:drop-name-form` states in
`kludge-core`.

## Vector search

`v` overlays a `vector>` prompt in the Entries column. Type a
query; `Enter` runs `Index::search(query, top_k)` on the tokio
runtime (default `top_k = 10`) and switches to a results list
ranked by cosine score. Each hit shows `score · path:start-end`;
the Detail pane shows the chunk's snippet plus its score. `M`
doubles K and re-runs (10 → 20 → 40 …, capped at 200). `Enter`
resolves the hit's relative `path` to absolute via the chunks
tree's recorded `repo_root` and emits `OpenInEditorTab` so the chat
shell routes it to the Editor tab. `Esc` closes the overlay;
results that arrive late from a previous query are dropped (keyed
by `(query, top_k)`).

## Filter prompt

`/` overlays a `filter>` prompt above the list. Filtering is
**live** — each keystroke narrows the visible keys (substring match
against the lossy-utf8 form). `Esc` cancels and clears; `Enter`
keeps the filter in place but closes the prompt. Backspace works
as expected. Filter is per-tree and clears when you switch trees.

## Chat context

The DB tab contributes a `ChatContext { kind: "db", … }` summary
showing the tree count and the currently-viewed tree. When a Detail
value is loaded, it's attached as `Attachment::Text` so chat queries
about "this entry" have the decoded body in scope.

Out of scope: `put`, tree-level exports, schema-aware decoders per
tree, multi-key selection.

## The `?` Here section

`DbTab::here` mirrors `footer()` state for state - tables, entries,
detail, the key filter, the vector prompt / hits, a confirm, the typed
drop - with full descriptions (`DB_*_HERE`), titled `Here: <state>`;
the footer row stays. Inside Notes the host appends `1 / 2` and `] / [`
(the views) while nothing is typed.
