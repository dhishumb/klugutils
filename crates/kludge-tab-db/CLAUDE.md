# kludge-tab-db — DB tab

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
