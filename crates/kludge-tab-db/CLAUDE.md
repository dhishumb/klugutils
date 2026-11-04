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

Browser over the embedded store (SQLite) plus a vector-search front end for
the coder index, with three writes to clean it up (`d` / `D` / `C`)
and a row editor (`e`, below). Three columns: **Trees** (left,
~22%) · **Entries** (middle, ~33%) · **Detail** (right, fill).

Trees are discovered via `KvStore::tables()` so anything new shows
up on refresh — no per-tab registration. Names containing `/` indent
under their parent (e.g. `coder/index/chunks` nests under
`coder/index/…`), and each row shows the cached `tree.len()` count and,
once `KvStore::tables_with_stats` has come back (a blocking task started
on the first `poll`, never in `new` - the thread audit counts), its size
on disk: `items (2, 2.7K)`.
Keys load lazily in batches of 100 (`KEYS_PAGE`); `M` fetches the next batch.
Only the value at the focused key is decoded, so big trees stay
snappy.

The Detail column tries JSON first (pretty-printed), then UTF-8 text
without a NUL as it is (a config document's TOML), and falls back to a
256-byte hex+ascii preview with a `(binary, N bytes)` header for the
rest (e.g. the HNSW bincode blob). Vector tables (`notes/items`,
`coder/index/chunks`) list their rows too since 4.0: the store's KV
surface reads a vector table as `(id, payload JSON)`, so the Detail
shows the payload (the embedding is not shown). `e` is still refused
for both (see the row editor), `d` deletes a row (a note leaves the
full-text index with it).

## Masked tables (`r` reveals)

**One rule with the CLI.** What is hidden is decided by
`kludge_storage::mask_value(table, bytes)` (`kludge-storage/src/mask.rs`),
which `kludge db rows` / `get` call too, so the two never drift: every
string of a `MASKED_TABLES` value; in any JSON row every var-shaped
object (string `key` + `value`, optional `secret`: a profile's vars, a
request's headers / params) by `kludge_profiles::is_masked_var` (flagged
or `is_secret_key`, an empty value hiding nothing - the `profile show`
rule), and a non-empty string under an `is_secret_key` object key (or in
an array there); in `env/profiles` every non-empty cookie value. `decode_value_at` returns `(body, masked)`: a `MASKED_TABLES` row
renders as below (`commented_json` over the masked value), another
masked row as the masked JSON pretty plus `(secret values masked: r
reveals)`, and any masked row gets the `Secret` detail (`r`, title,
footer, chat masked). Before the shared rule `env/profiles` showed its secrets in
plain text here. Tests: `write_tests::profile_secrets_are_masked_in_the_detail`,
`header_and_cookie_secrets_are_masked_in_the_detail`.

`kludge_storage::MASKED_TABLES` (`cloud/creds`, `cloud/valkey`,
`http/oauth_tokens`) list their keys and counts, but the Detail shows
the **shape, not the secrets**: `decode_value_at(table, value, now)`
(`decode_value` passes the clock) -> `mask_secret` -> `masked_json`,
pure: the JSON pretty-printed (2 spaces, serde_json's layout) with every
string value `"********"` - numbers, booleans, null shown, objects /
arrays recursed, keys kept. An integer under `expires_at` / `fetched_at`
/ `expiry` / `expires` between 10^9 and 10^11 (unix seconds) gets a
comment on its line: `"expires_at": 1792345678, // exp in 52m` /
`// expired 3m ago`, `"fetched_at": ..., // 7m ago` (`time_comment`,
`span`). Then a blank line and the note (`secret_note`): `(secret: r
reveals, o on the request in the HTTP tab clears it)` for
`http/oauth_tokens`, `... kludge cloud valkey rm removes it` for
`cloud/valkey`, `... kludge cloud logout removes it` for `cloud/creds`.
A value that is not JSON is `********` and the note with its byte count.
No byte of a string value is in the masked text.

`r` reveals: in the Detail of a masked row (`DetailView::secret`, a
`Secret { masked, revealed }`) it swaps the body for the real value
(`decode_plain`, read from the store again: pretty JSON, else text,
else hex) and back; in the Entries pane it opens the detail already
revealed (`toggle_reveal`). The revealed body is the plain JSON with no
note, so `Y` / `v` / `V` + `y` copy exactly the value; the state is in
the detail's title (` key  L1/6 read-only  masked ` / `revealed`) and
the footer (`masked  r reveal ...` / `revealed  r mask ...`). A reveal
lasts while that detail has the keys: `h` at column 0 / `Esc` / any
key that leaves the Detail (`handle_event` re-masks whenever focus is
not on it), moving to another entry (a new `DetailView`), a reload, and
`shed_caches` (a detached session) all mask it. `r` is handled before
the viewer sees it, and only on a masked row; elsewhere it stays inert
(it is not in `viewer::EDIT_KEYS`). The revealed text goes to the
screen and the registers only: `chat_context` attaches `Secret::masked`,
nothing reaches `last_status` or a log, nothing is written. `e` /
`Enter` stay refused on `cloud/creds` / `http/oauth_tokens`
(`refused_table`). Tests: `mask_tests` (shape, nesting, the expiry
comments, non-JSON, `span`), `write_tests::r_reveals_a_masked_row_while_its_detail_is_open`,
`r_on_a_plain_table_changes_nothing`,
`poll_tests::stored_cloud_credentials_are_masked`; the glyph guard's
`db:detail-masked` / `db:detail-revealed`.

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
| `M`            | Browse mode: load next 100 keys. Vector mode: double top-K (capped at 200) and re-run. |
| `/`            | Open inline filter prompt — live substring filter (case-insensitive) on keys; on `notes/items` (a store with a text index) full text over the notes instead, best first; `Esc` cancels, `Enter` confirms (filter persists) |
| `v`            | Open vector-search prompt over the coder index |
| `Enter` (vector mode) | Open the focused chunk's file in the Editor tab (via `TabAction::OpenInEditorTab`) |
| `Esc` (vector mode)   | Close the vector overlay and return to browse |
| `d` (Entries)  | Delete the selected row: `delete `k` from `t`? y/n` |
| `D`            | Drop the focused table: a `Form` wanting its name typed (rows), a y/n (empty); `PROTECTED` (`config/docs`, `env/profiles`) refused with a pointer to `kludge db drop --force` |
| `C`            | Compact the focused table (`KvStore::compact`) |
| `e` (Entries) / `Enter` (Detail) | Edit the row's text in the vim buffer (below) |
| `r` (Entries / Detail) | A masked table's row (`cloud/creds`, `cloud/valkey`, `http/oauth_tokens`): reveal / re-mask its values; from Entries the detail opens revealed. Inert elsewhere |
| Detail pane    | A read-only vim viewer over the value (below): motions, counts, `v` / `V` + `y`, `yy`, `Y`, `/` `?` `n` `N`, `za` / `zM` / `zR`; `h` at column 0 / `Esc` back to Entries |

## The Detail pane is a vim viewer

The root `CLAUDE.md` rule: `DetailView` keeps a
`kludge_buffer::json_view::ViewerPane` over the decoded body (JSON
pretty and foldable, else text; it used to be a wrapped `Paragraph`
that could not scroll). With the Detail focused (`detail_focused`: not
vector mode) `detail_key` runs before the tab's keys: `h` / `Left` at
column 0 -> Entries, `Enter` -> the row editor, `Tab` / `S-Tab` pass,
the rest is the vocabulary; an edit key (`d` delete is an Entries key
now) is swallowed. Yanks go to `regs` (the editor's `Registers`; tests
`set_registers(Registers::in_memory())`), a search count / yank to the
status line. While focused it claims digits (counts) and `?` (the Notes
wrapper asks it first), and `captures_input` while its `/` query is
typed (`DB_DETAIL_SEARCH_HERE`). The title reads ` key  L3/40
read-only `. Test: `write_tests::the_detail_is_a_vim_viewer` (plan
test 7); the glyph guard's `db:detail-visual`.

## Footer

A permanent one-line key row under the status line (`footer()`, drawn
by `render_footer`; `render` splits the area into panes / status /
footer), per pane and prompt:

| State | Footer |
| ----- | ------ |
| Trees | `j/k move  Enter open  D drop  C compact  / filter  v search  ? help` |
| Entries | `j/k move  Enter open  e edit  d delete  D drop  C compact  / filter  ? help` (a masked table: `r reveal` after `Enter open`) |
| Detail | `vim keys (read-only)  v/V y copy  / search  Enter edit  h back  F1 help` |
| Detail, masked row | `masked  r reveal  vim keys (read-only)  v/V y copy  / search  h back  F1 help` (`revealed  r mask ...` once revealed) |
| Detail `/` typing | `type to search the value  Enter search  Esc cancel  F1 help` |
| `e` row editor | `:w save  :wq save + close  :q close  :q! discard  Esc close (clean)  F1 help` |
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
runtime (default `top_k = 10`) and switches to a results list in
the index's hybrid order (vectors + full text + exact symbol names,
5.0). Each hit shows `score  kind qualname  path:start-end` (`score
path:start-end` for a chunk that is no symbol; `vector_row`, test
`vector_row_tests::a_vector_row_names_the_symbol`); the Detail pane's
title names the symbol too, its body is the chunk's snippet. `M`
doubles K and re-runs (10 → 20 → 40 …, capped at 200). `Enter`
resolves the hit's relative `path` to absolute via the chunks
tree's recorded `repo_root` and emits `OpenInEditorTab` so the chat
shell routes it to the Editor tab. `Esc` closes the overlay;
results that arrive late from a previous query are dropped (keyed
by `(query, top_k)`).

## Filter prompt

`/` overlays a `filter>` prompt above the list. Filtering is
**live** — each keystroke narrows the visible keys (substring match
against the lossy-utf8 form). On `notes/items`, when the store keeps a
text index (`KvStore::text_search`), it is the store's full-text search
instead (`refresh_text_hits`, on the key, never in `render`): the notes
whose title / body / tags / category match every word, best first; a
match not loaded yet is appended to the list. Test:
`text_tests::slash_on_the_notes_table_is_full_text`. `Esc` cancels and clears; `Enter`
keeps the filter in place but closes the prompt. Backspace works
as expected. Filter is per-tree and clears when you switch trees.

## Chat context

The DB tab contributes a `ChatContext { kind: "db", … }` summary
showing the tree count and the currently-viewed tree. When a Detail
value is loaded, it's attached as `Attachment::Text` so chat queries
about "this entry" have the decoded body in scope.

## Row editor (`e`, `edit.rs`)

`e` on the selected row (Entries; `Enter` in the Detail, not vector mode) opens its
payload in a `kludge_buffer::Buffer` - a scratch,
`scratch_host_persisted` (no `SharedDocs`: the row is not a file) -
drawn over the three panes (`render_edit`: a title row ` edit <table>
/ <key> ` + `json` / `text`, then the buffer with
`render_with_focus(.., true)`, so insert mode gets the real cursor).
The modeline starts on `:w save  :q close  (dirty: :q! discards)`.
`captures_input` is true while it is open: `?` is typed, `F1` is the
shell's help; digits don't switch the Notes views. `Esc` on a clean
buffer in normal mode closes (`handle_event_closing_on_esc`); dirty, it
stays with `ESC_DIRTY_MSG`; `:q!` discards; a clean `:q` / `ZZ` with
moved text saves and closes, like Settings raw mode.

**What opens** (`editable_text`): a payload that is UTF-8 without a NUL.
JSON (it parses) opens pretty-printed by `kludge_buffer::json::pretty`
(2 spaces, key order kept) with JSON highlighting; other text as is
(TOML highlighting for `config/docs`, else `txt`). **Refused**, with
`not editable: <why>` on the status line: not text (`not text (N
bytes)`); a whole table (`refused_table`, checked before any row):
`kludge_agents::index::INDEX_TABLES` (`coder/index/chunks`,
`coder/index/meta` and the 5.0 `kg/symbols`, `kg/names`, `kg/edges`,
`kg/meta`: `derived from files: re-run !index`),
`kludge_storage::NOTES_TABLE` (`edit in the Notes view (1)`: the Notes
view keeps the embedding in step), `cloud/creds` (secret temporary
credentials); `cloud/valkey` without a writer (the Cloud tab not
built) and `config/docs` without a validator are refused too. Vector
rows otherwise never list (see above), so there is no vector-row edit
path and no `put_payload` on `VectorStore`.

**`:w` / `:wq` / `:x`** are intercepted (the buffer's `command`, as in
Settings raw mode). Unchanged text: `no changes`, nothing written.
Otherwise `edit::prepare` checks on the session thread (parsing only)
and picks the writer - never a raw `put` for a table that has an owner:

| Table | Check | Write (blocking worker) |
| ----- | ----- | ----- |
| `config/docs` | `with_doc_validator` (core passes `config_hub::validate`, the real parsers) | `ConfigStore::save` (the replaced text to history); then `TabAction::ConfigChanged` so every session reloads |
| `env/profiles` | `EnvProfile` from the JSON, its `name` (normalized) = the row's | `EnvStore::save` (history; bumps `env_generation`) |
| a `with_row_writer` table (core: `cloud/valkey`, `cfg(tab-cloud)`) | the writer's `check` (`ValkeyConn::from_json` + `checked()`, named as the row) | the writer's `write` (`ConnStore::save`, the v2 shape; bumps `connections::generation`) |
| anything else | a JSON row must still parse (`not JSON: line L col C: ...`) and is stored compact (`compact_json`: whitespace between tokens dropped, key order and numbers byte for byte - `serde_json::to_vec` of a `Value` would re-sort keys); text as typed | `KvStore::put` |

A refused text: `not saved: <reason>` in the modeline and the status
line, the buffer stays open and dirty, nothing is written (`writes`
unchanged). Accepted: `saving t/k...`, the write and
`tables_with_stats` on `spawn_blocking`, `DbMsg::Saved` merged in
`poll` (`merge_saved`): `saved <table>/<key> (N bytes)` (N = the
stored payload's size, read back), `:wq` closes, `:w` leaves it open
and clean; the detail is re-read and the entry list re-fetched from 0
(`DbMsg::Entries { skip: 0 }` replaces the list, the cursor stays);
sizes refresh. A write failure is `not saved: ...` the same way. Gate:
none beyond `d`'s (which is ungated): the DB view is the place you go
to touch the store. Multi-client: the stores bump their generations
(env, connections) and config reloads through the hub, so other
sessions' Settings / HTTP / Cloud views follow; a generic table has no
watcher (its owner reads on next use).

Tests (`write_tests`): `e_opens_pretty_json_and_w_writes_it_back_compact`,
`invalid_json_is_not_saved` (+ dirty `Esc` stays, `:q!`),
`esc_closes_a_clean_buffer_only`, `config_docs_edits_go_through_the_config_store`
(TOML highlighting, bad TOML refused, history +1, `ConfigChanged`, no
validator -> refused), `env_profile_edits_go_through_the_env_store`
(generation bumped, a renamed `name` refused, not a profile),
`a_shell_writer_owns_its_table`, `rows_that_are_not_edited_here_say_why`
(binary, `cloud/creds`, coder, notes); `edit::tests`. kludge-core:
`tab_order_tests::notes_2_shows_the_db_view_which_deletes_and_compacts`
(`e` + vim keys + `:wq` through the store, `F1` from the editor),
`db_writer_tests` (the `cloud/valkey` writer), the glyph guard's
`db:edit-json` / `db:edit-refused`.

Out of scope: tree-level exports, schema-aware decoders per tree,
multi-key selection, adding rows.

## The `?` Here section

`DbTab::here` mirrors `footer()` state for state - tables, entries,
detail, the key filter, the vector prompt / hits, a confirm, the typed
drop, the row editor (`Here: editing a row`, `DB_EDIT_HERE`) - with full descriptions (`DB_*_HERE`), titled `Here: <state>`;
the footer row stays. Inside Notes the host appends `1 / 2` and `] / [`
(the views) while nothing is typed.
