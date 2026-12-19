# kludge-tab-http — Bruno-style HTTP client

Addon tab (`tab-http` feature, default-on). Three-pane layout
inspired by Bruno: left collection sidebar, top method+URL+send
bar, tabbed middle pane for request fields, response pane
underneath.

## Keybindings

The keys are written once, in `src/help.rs` (`HTTP_TABLES`: one
`HelpTable` per area, sub-tab, overlay, picker, form and prompt - the
keys every area answers first, then the sidebar's tree / forms /
pickers / collection vars / providers / Profiles / Cookies, the URL bar,
the request pane's sub-tabs (each ending with the shared `REQ_NAV`,
`REQ_SAVE`, `REQ_SEND` rows), the field editors and the body editor,
the send pickers, entries, the curl form, the response and its search /
filter / forms / diff / code picker, WebSocket, history, the runner, the
forms and prompts). Everything else is derived from them: the `?`
modal's Here section (`HttpTab::here_now` picks the state's table, in
`handle_key_inner`'s order) and categories, the "most used" list (the
first table's head), the chat's key reference and the generated
`docs/guides/keys.md#http`. A key change edits the table and the
handler together and re-blesses keys.md (`KLUDGE_BLESS=1 cargo test -p
kludge-core --bin kludge keys_md_is_current`). The user guide
(`docs/guides/http.md`) is task walkthroughs with no key tables
(kludge-core `guide_scan`). Tests: `help_tests::
the_help_is_derived_from_the_tables`, `here_follows_the_state`,
`the_tables_match_the_handlers`.

## Persisted state

- `http/collections` — one row per collection (key = name): its
  requests (flat, each naming its `folder`: `""` = root, `a/b` nested),
  `folders` (every folder path, in display order), `vars`, and
  `linked_path` for a linked Bruno folder (each request then carries
  `source_path` + `source_hash`), or `source_url` / `source_base` for an
  OpenAPI definition imported from a link (7.7; each request's
  `source_path` is then its operation, `GET /items/{id}` - see
  [Import from a link](#import-from-a-link-and-one-shot-auth-77)).
  `normalize()` (on load) lists every
  folder a request names. Every write bumps
  `import::collections_generation()`; another session's tab re-reads the
  rows off-thread (`drain_tree` / `adopt_collections`, refs re-pointed by
  name, a load older than the tab's own last write dropped). Open
  request tabs follow the rows (`follow_store`, below).
- `http/history` — append-only request history (capped at 1024): each
  `history::HistoryEntry` carries the request as sent from the tab and
  the response's status line and headers; the body is in
  `http/history_body` (same key, cut at `[http] history_body_kb`). See
  [HTTP pass 2](#http-pass-2).
- `http/oauth_tokens` — the OAuth token cache shared by every session:
  token presets' tokens (key `preset:<PREFIX>:<sha256>`) and manual
  configs' refreshed ones (`manual:<sha256>`). Masked in the DB view.
  Expired rows are pruned (a refresh token's row keeps only that). See
  [Auth](#auth).
- `http/entries` (8.1) - entries: key `<collection>\x1f<name>`, value
  `{v: 1, name, collection, request, vars, body, body_kind, headers,
  saved_at}`. See [Entries and the safe export](#entries-and-the-safe-export-81).
  Shown as **Flows** since 8.9 (no format change): see
  [Flows](#flows-flowsrs-flows_blockrs-89).
- `http/providers` - the providers block's entries, one row per
  provider (key = its name): `{v: 1, name, body, header, saved_at}`. See
  [Providers](#providers-providersrs-httpproviders).
- `http/tabs` — the request strip, one row per session directory (key =
  `SessionCtx::cwd`): each tab's request by `(collection, folder, name)`,
  its working copy when dirty (or when it has no request), its sub-tabs,
  and the active index. See [Request tabs](#request-tabs-tabsrs).
- Environments are **not** the tab's any more: they are the shared
  profiles in `kludge_storage::EnvStore` (`env/profiles`), also edited
  by the Settings tab. The old `http/envs` rows were moved into the
  profiles' `http` part once by `EnvStore::migrate_http_envs` and are
  deleted on the next start (`remove_legacy_http_envs`); `http/meta`'s
  `active_env` is no longer written or read (the active profile is per
  session).

All are KV-only — no vector embeddings. Slots themselves are
in-memory (their responses are never saved); the strip row is what a
later session in the same directory restores.

## Collections tree (`tree.rs`)

Rows (`SidebarRow::{Collection, Folder, Request}`, `tree_rows`): a
collection, then its folders (children first, `folders` order) and
requests; folder folds are per session (`tree.collapsed`, by name).
`tree_key` runs before the tab's single-letter globals in the
Collections view (its keys: `help.rs` `TREE`).

**How it starts** (`[http] tree_start`, `TreeStart`): `collapsed` (the
default) - `HttpTab::new` closes every collection and folder
(`fold_all(false)`); `open`; `remember` - each collection's folds come
from its `http/ui` row (`FoldRow { open, closed }`, key = the
collection's name), written by `save_changed_folds` after any key that
changed them (`handle_key` diffs `fold_snapshot()` before / after; only
in `remember`). Applied once, at the first `config_changed`
(`apply_tree_start`); a collection that turns up later starts as the
mode says (`adopt_collections`). Test helpers that walk the tree call
`apply_tree_start(TreeStart::Open)`. Tests: `tree::tests::
the_tree_starts_collapsed_and_zr_zm_open_and_close_all`,
`remember_round_trips_the_folds_through_http_ui`.

Shadowed in the Collections view only: global `y` (URL yank chord and
`yc`; `Y` still works), `I` (the curl import form; the tree's picker
offers it as row 1) and `v` (new profile). `E` stays
"focus Profiles" everywhere, which is why export is `X`. Names are asked
in `kludge_tab_api::Form`; a refused name keeps the form open with the
reason. Open requests are `SidebarRef` indexes, so every op captures
them by name first (`capture_refs` / `restore_refs`) and a clone, move,
delete, re-sort or refresh never leaves a slot pointing at the wrong
request.

**Import** (`import/`: `bruno.rs`, `postman.rs`, `openapi.rs`,
`insomnia.rs`, `har.rs`, pure parsers into `Collection`):
`import::read(path)` detects the format (a dir with `bruno.json`; JSON
with `info.schema`; `openapi:` / an `"openapi"` key; `_type: export` +
`resources` = Insomnia; `log.entries` = HAR), `import_into_store(kv, path, link)` writes the row
(name made unique: `name (2)`) and merges Bruno environments into the
same-named profiles' `http` part (`merge_envs`: missing keys added,
existing ones kept and counted - never overwritten). A **template**
environment (`template_base`: a name ending `.example` / `-example` /
`_example`, any case) makes no profile: `merge_template` fills profile
`<base>` (lowercase, created when missing) with the keys it lacks,
template values as given (empty included), secrets empty, after every
ordinary environment (so `qa-example`, sorting before `qa`, never
beats the real values); the line is `profile <base> [http]: +N from
<name> (template)` (`, K kept (already set)` when some were). Old
`*.example` profiles from earlier imports are not touched. Both `I` (on a
`kludge-http-tree` thread) and `kludge http import` use it. `.bru`: see
`import/bruno.rs`'s table; unknown blocks go to the request's `notes`.
**Terminal paste** (`handle_event`, `Event::Paste`): the profile raw
buffer, the body / script editor (whole text), the response form /
search / filter line, the name prompts (`NewRequest` / `NewCollection`
/ `NewEnv`), the WebSocket input, then `profiles_paste` (the Profiles
grid's popup, or the grid itself when focused - `ProfileGrid::handle_paste`),
the tree form, the collection-vars grid (sidebar focused), then the
field being edited (`insert_pasted_text`: a `curl ...` in the URL fills
the request; single-line targets take `paste_line`, the body / scripts
/ cells `paste_text`). Nothing being edited: dropped.

Bruno scripts land in pre / post script as JavaScript and run through
the Bruno shim (`scripts.rs`, below); `tests`, `assert`, `vars:*`,
`params:path` and `docs` land in their own fields (the scripting pass).

**Linking.** A linked import keeps `linked_path` (canonical) and each
request's file + hash. `R` (or a re-import of the same path) re-reads the
folder off-thread and `merge_linked` folds it in, in `poll`: changed hash
-> updated (timeout / redirects / OAuth tokens kept), new file -> added,
gone file -> removed, kludge-made requests kept; status `refreshed
<name>: +a ~u -d`. Nothing is ever written into a linked folder; `X`
refuses the linked folder itself and any non-empty directory.
`[http] watch_linked = true` (config, `Tab::config_changed`; app.rs
calls it once at construction) keeps a `notify` watcher on the linked
folders; its events go into the tree channel and refresh the collection
200 ms after the last one. The watcher is per session (and only polled
while the tab is in front); two sessions refreshing write the same row.

**Collection vars** (`coll_vars.rs`): not a sub-tab (the request pane's
`Vars` sub-tab is the request's own `vars:pre-request` /
`vars:post-response`). On a
collection row (or after `v` anywhere in it) the lower sidebar shows the
collection's vars in `ProfileGrid::single` (`[vars]`, one section): `v`
focuses, the grid's keys edit, `w` saves (a disabled var keeps its flag),
`r` reverts, `h` / `Esc` back.

## Navigation

Three areas: the sidebar, the request (the URL bar is its top: `k` /
`Up` at the top of the request pane goes up, `j` / `Down` in the URL bar
comes back - `request_at_top`) and the response. **`]` / `[` are the
only keys that move between them** (`cycle_focus`, wrapping). Arrows and
`h j k l` move *inside* the focused area and never leave it (the v3.15
user feedback: pass 2's "an arrow at the edge moves to the next area"
made `Right` in the tree jump panes; `move_focus` is gone). The
resolution (`nav_tests`):

| Where | `h` / `Left` | `l` / `Right` | `j k` / `Down Up` |
| ----- | ------------ | ------------- | ----------------- |
| Collections tree | fold the open collection / folder, else the row's parent (`tree_left`) | fold / open, a request into its tab (`open_selected`) | rows |
| Collection vars grid | back to the tree | the grid's own, else nothing | the grid's rows |
| Profiles list | nothing | the grid | profiles |
| Profiles grid | back to the list | the grid's own, else nothing | the grid's rows |
| URL bar | the method | the URL field | `j`: the request pane |
| Request pane | previous sub-tab (`step_request_tab`); `Left` on the Auth Preset token row: the previous preset | next sub-tab; `Right` on that row: the next preset | rows; `k` / `Up` at the top: the URL bar |
| Key / value table (Headers, Params, Form body) | `Left`: the key column, past it the previous sub-tab; `h`: previous sub-tab | `Right`: the value column, past it the next sub-tab; `l`: next sub-tab | rows |
| Response pane (Body) | the cursor a column left (a vim viewer; `zh` scrolls) | a column right (`zl` scrolls) | lines |
| Response pane (other sub-tabs, WS) | nothing | nothing | - |

The table's column cursor is `kv_col` (tab-level, reset to the key on a
sub-tab change), drawn underlined on the selected row; `e` / `Enter`
edit that cell. Nothing that is being edited sees any of this: the
one-line editors (`edit_target`), the tree / save forms, the profile
grids' popups and the body buffer run before `route_key`, so a field
being edited keeps every key.

`Tab` / `S-Tab` switch the request / response sub-tabs. The shell only
hands a plain `Tab` to a tab whose `Tab::claims_tab_key()` is true (the
HTTP tab: request or response focused, no WS session); elsewhere it
cycles kludge's tabs (`<leader> N` switches tabs from anywhere; there
is no Alt binding).

`g` is a prefix (`g_pending`, reported through `Tab::which_key` for the
sheet): `gt` / `gT` switch request tabs, `gg` and `g<other>` run the
`g` the pane had (top) - the leader's replay pattern - and `Esc`
cancels. Not armed while a sidebar grid is mid-chord. `]t` / `[t` from
the plan are **not** bound: `]` already moves focus at once, and `]` then
`t` (focus the request pane, cycle the body kind) is a real sequence, so
`t` after `]` can't mean "tab".

`handle_key` runs the popups / editors / prefixes, then `route_key`: the
response view (`resp_key`) when the response is focused, the URL yank
chord, the sidebar views, the globals, then the focused pane's handler.
The global `v` (new profile) yields to a GraphQL body (`v` = edit the
variables - it used to be shadowed).

## Request tabs (`tabs.rs`)

Each tab is a `RequestSlot` (the swap-on-switch model below): the live
fields on `HttpTab` are the active tab's, `switch_slot` parks them and
loads another. `open_request_tab(col, req)` (sidebar `Enter` / `o` / `l`,
a new request from `n`) focuses the tab that has the request, reuses a
blank active tab (no request, no URL, clean, no response) or opens a new
one - refused past `MAX_TABS` (12). `gt` / `gT` / `}` / `{` ->
`cycle_tab`, `x` -> `close_tab_key` (a dirty tab asks: `Prompt::CloseTab`,
`y/n`). The strip (`render_strip`) shows ` N METHOD name+ ` chips - the
request's name, else the URL path, else `(new)` - scrolled to keep the
active chip in view with `<` / `>` markers.

The response, `resp_view`, the sub-tabs and the cursors are slot fields,
so they follow the active tab. A send parks its `send_rx` in the slot
when you switch away; `drain_background_sends` (in `poll`) brings each
such tab up, drains it and puts it back, so cookies / history / the
response land without switching back.

**Persistence** (per session, like the editor's auto-workspace):
`save_strip` writes the `http/tabs` row for `ctx.cwd()` when a tab opens
or closes, from `poll` two seconds after the last key - edits and tab
switches, so `gt` is not a store write per press (`strip_touched`,
`save_strip_if_quiet`) - and on `Tab::checkpoint` (session end);
`restore_strip` runs in `HttpTab::new`. Requests are keyed by name
(`RefKey`), so a tab never re-points at another request; a request gone
since is dropped unless the tab had a draft. Two sessions in the same
directory: last writer wins, like the auto-workspace.

**Open tabs follow the store** (`tree.rs` `follow_store`, run by
`adopt_collections` and `merge_refresh` after `restore_refs`): the
session's own `collections` copy is each tab's baseline, so before a
re-read `stored_behind(capture_refs())` keeps what every tab's request
was, and after it each tab (the live one, index 0, and every parked
slot) whose stored request changed - compared as `tree::tab_fields`
(`fill_from_request!` then `request_of!`, so a linked file's hash or a
legacy `body_kind` is no change) - is handled by the root rule "a clean
copy is only a cache": **clean** -> `fill_from_request!` from the store
(response, `resp_view`, sub-tabs kept, cursors clamped, the live tab's
`fill_preset_memo`), status `<col>/<name> reloaded: saved in another
window`; **dirty, or mid-edit** (`body_edit` open or an `edit_target`
on that tab) -> kept, `dirty` and the slot flag `elsewhere` set (chip
`+!`, request-pane border ` saved in another window since your edit -
S overwrites it `); `S` / `load_request` clear it. A request gone
(deleted, renamed away) leaves the tab a draft (`dirty`, no `current`).
Any change touches the strip. The session's own save never reloads its
tab: `save_current` writes into `collections` first, so the reload of
that write finds no difference (and a load older than the write is
dropped by `tree.writes`). An import is a write like any other.
Unsaved is shown, not only marked: the request pane's border title is
` unsaved - S saves ` (LightYellow) while the tab in front is dirty, a
send from a dirty tab says `sent unsaved edits - S saves them for every
window` (and its result line carries it, before the checks / token notes), `S` says `saved - every
window has it now`, and the request pane's Here leads with the `S` row
(`REQUEST_SAVE_HERE`). Tests: `tree/follow_tests.rs`.

`request_of!` / `fill_from_request!` (lib.rs, top) copy between a
`SavedRequest` and a tab's fields - the live ones or a parked slot's,
which share field names - so saving, loading and the strip can't drift.
`RequestSlot::fresh()` is the empty tab (`Default` would give a 0 ms
timeout and no redirects - the old `new_slot` did).

## Slot model

Each slot is a full `RequestSlot` snapshot (URL, method, headers,
body, response, response view, cursors). The live working copy sits on
`HttpTab` itself; switching slots calls `save_active_into_slot` then
`load_from_slot`.

The per-slot sync is macro-driven (`with_http_slot_fields!`) so
adding a per-slot field is a single line — save and load can't
drift. Each entry is tagged `copy` / `take` / `opt` to pick the
move semantic.

## Editors (`body_edit.rs`)

`start_edit` sends the multi-line targets (`Body`, `BodyVariables`,
`PreScript`, `PostScript`) to `open_body_editor` instead of the one-line
editor: a `Buffer::scratch_host_persisted` in `body_edit` (tab-level; it
captures input, so the tab can't switch under it), drawn over the request
pane with a hint row (`render_body_edit`). Grammar (`syntax_ext`):
`json` for a JSON body / GraphQL variables, `graphql` for the query,
`js` / `py` for scripts by lang, a Raw body by `Content-Type`
(`json` / `xml` / `html` / `js` / `yaml` / `txt`). Keys follow the
Profiles raw mode: `:w` writes the text into the field (`body_edit_write`:
the tab turns dirty when it changed), `:wq` / `:x` write and close, `q`
/ `Esc` (`handle_event_closing_on_esc`) / `:q` close when clean, `:q!`
discards; `=` in settled normal mode re-indents JSON
(`json::pretty`, into `Buffer::set_text_edited` - one step, not
undoable). JSON fields are checked on `:w` with `json::error_at`
(`line L col C: message` from serde_json) and **saved anyway**: a
`{{VAR}}` placeholder makes a body invalid JSON legitimately. A paste
goes to the buffer.

`json.rs` is a re-export shim now: the helpers live in
`kludge_buffer::json` (shared with the Cloud tab's detail pane; the
path parser `Seg` / `parse_path` moved there too and `asserts.rs`
re-exports it). `pretty` validates with `serde_json::from_str::<IgnoredAny>`
and re-indents the source bytes at 2 spaces, emitting the line starts and
the object / array folds in the same pass. It keeps key order and copies
numbers as written - `serde_json::to_string_pretty` over a `Value` (no
`preserve_order` feature here) re-sorts keys and normalises `1.5e3`. For
ordered input with plain numbers the output equals serde_json's
(`matches_serde_pretty_for_ordered_input`). The response view's JSON
used to be `to_string_pretty` (re-sorted); it is `json::pretty` now.

## Response view (`response.rs`)

The model is shared: `RespDoc` is a type alias for
`kludge_buffer::json_view::JsonDoc`, and `RespView` wraps the shared
`DocView` (`core`, `Deref` / `DerefMut` to it) plus the HTTP-only tools
(`filter_input`, `filter`, `diff`). The row painter is
`DocView::body_lines` (`ascii = false` here). The keys (`resp_key`)
stay in this crate - they are tangled with the sub-tabs, streaming,
diff and curl. The Cloud tab hosts the same model with its own keys
(`kludge-tab-cloud/src/detail.rs`).

`RespDoc` (in `DoneResponse::doc`, an `Arc`) is built on the send
worker in `perform_send`: the display text (pretty JSON, or the body as
it came), `starts` (byte offset of each line) and the JSON folds; the
body limit is 16 MB (`RESPONSE_BODY_LIMIT`, was 256 KB). `RespView` is a
slot field (reset by `drain_send`, keeping `full`): cursor, top,
`hscroll`, a `kludge_buffer::folds::FoldState` (the editor's fold model,
so `za` / `zo` / `zc` / `zM` / `zR` behave the same) and its
`HiddenRows`, the `V` anchor, the `Search`, the `/` input, `full`, a
pending `z` / `y`.

**Windowed, never materialised as lines** (the Git review view's
`Document::rows` shape): `RespView::rows(doc, n)` walks the visible rows
from `top` with `HiddenRows::next_visible`, building only `n`
(`built` counts them; plan test 7 checks it equals the window), and
`render_resp_body` slices each row out of the text by its offsets, cuts
it to the width after `hscroll`, and colours JSON tokens
(`json_segments`) or the search hits of that row (a binary search in the
hit list). `scroll_to_cursor` (in render: the only `&mut` it takes is
the viewport) keeps the cursor in view with `visible_between`. Every
body is windowed, not only those over 2 MB.

`resp_key` runs first for a focused response pane (not WS). The Body is
a **read-only vim viewer** (the root `CLAUDE.md` rule): the response's
own keys go first unless a count / chord / `/` query is half typed - `f`
full size (`HttpTab::render` then draws the status line + response over
the whole body area; `captures_input` is true so `q` / `Esc` reach it),
`H` / `L` / `Tab` / `S-Tab` sub-tabs, `Y` body, `yh` headers / `yc` curl
(the viewer's pending `y` + `h` / `c`, or `RespView::y_pending` off the
Body sub-tab), `D` diff, `+` save as an example (was `e`: `e` is a
motion now), `Home` / `End`, `.` / `x` (JSON), `o`, `s` - then
`DocView::handle_key`: the motions (`h j k l w b e W B E 0 ^ $ gg G {
} %`, counts, `PgUp` / `PgDn`, `zz`; `h` / `l` move the cursor, `zh` /
`zl` scroll sideways), `v` / `V` + `y`, `yy` (a closed fold's whole
block), `y` + a motion, `/` / `?` (the input captures; `search_dir`
runs over the whole text - ASCII lowering keeps byte offsets, a capital
makes it exact, 10k hits kept - and jumps, opening folds that hide the
hit), `n` / `N`, `z` + `a o c M R`, `Esc` (selection, then search, then
the filter). While the Body has the keys (`resp_viewer_focused`) the
tab claims every digit (counts) and `?` (`claims_digit_key` /
`claims_help_key` in lib.rs), and the tab-level `g` prefix hands `gg`
to the viewer as two keys. The title reads `L3/40 json read-only`. `o`
(`TabAction::OpenScratch { name: "response <status> <method> <path>",
text, ext }`), `s` (the compact path `Form`, `resp_form`; `write_new` on a
`kludge-http-save` thread with `create_new`, relative to `ctx.cwd()`,
merged by `drain_resp_io` in `poll`). Keys it doesn't take fall through,
so with no response yet `s` still sends. Copies go through `self.clip`
(`Clip`, arboard in the app, `MemClip` in tests).

## Body kinds

| Kind        | Wire shape                                      |
| ----------- | ----------------------------------------------- |
| `None`      | No body                                         |
| `Raw`       | Custom Content-Type + freeform string           |
| `JSON`      | `application/json` + body verbatim              |
| `Form`      | `application/x-www-form-urlencoded` from KV     |
| `Multipart` | `multipart/form-data`, supports `is_file` rows  |
| `GraphQL`   | Auto-POST `application/json` `{"query":...,"variables":...}` |

`t` / `T` cycles forward / backward through the kinds.

### GraphQL specifics

- Split-pane body: query (top 2/3) + variables JSON (bottom 1/3).
- `q` (or `Enter`) edits the query, `v` edits the variables.
- Send forces POST regardless of the user's method-picker choice —
  the picker keeps its value so flipping back to e.g. JSON
  restores the previous method.
- Variables: blank → `{}`; invalid JSON bails with a clear error
  before the request fires (no mysterious 4xx from the server).
- `apply_vars` runs over both query and variables, so
  `{{ENV_VAR}}` interpolation works in either.

## WebSocket (`WS` method)

Picking `WS` from the method bar makes Send open a websocket via
`tokio-tungstenite` (rustls). The response pane is replaced with
a streaming transcript:

- `> sent` — outbound text frames.
- `< received` — inbound text frames (binary surfaces as
  `<binary N bytes>`).
- `- system` — connect / open / close / error status changes.

Keys: `help.rs` `WEBSOCKET` / `WEBSOCKET_INPUT` (`i` types, `Enter`
sends, `Esc` stops typing; out of input `Esc` closes the socket).
`handle_ws_response_key` also reads `x` as close, but `route_key`'s
global `x` (close the request tab) runs first, so it never gets there.

`captures_input` returns true while the input bar is active so the
shell's keys don't eat keystrokes; the tab's own letter globals in
`route_key` still run before the WS handler (an open question). The session lives at the tab
level (not inside a slot): hitting Send while a WS is open closes
the current one and starts a new one against whatever URL is
typed.

The transcript is bounded (the memory rule; `WsSession::push`, every
add goes through it): past `WS_MAX_MESSAGES` (5000) or `WS_MAX_BYTES`
(8 MB of text) the oldest are dropped down to three quarters and the
first row reads `(N older messages dropped)`; the newest is always kept,
even one message over the whole budget. Test:
`ws_bound_tests::the_transcript_is_bounded_and_keeps_the_newest`.

Out of v2 scope: binary frame composition, ping/pong UI,
per-message-deflate negotiation, reconnect-on-drop.

## Variables / profiles

`{{var}}` interpolation runs over URL, headers, params, body
(all variants including GraphQL query + variables), auth fields,
and cookies. Resolution (`merged_vars_map` over `active_env_vars_map`),
lowest first so later wins: collection vars, folder vars (outer to
inner, `inherit.rs`), the `shared` profile's `env` then `http` part (when it exists and isn't the active one), the
active profile's `env` then `http` part — so `http` beats `env` and the
active profile beats `shared`. `resolve_vars(text)` is the same map,
public for tests. `{{var}}` hover hint in the footer shows the resolved
value while editing — `********` for a secret (in either part). A
placeholder (a key created in another profile, copied here empty;
`EnvVar::is_unset`) is left out of `active_env_vars_map` like an empty
seeded cloud key, so `shared` and the collection vars still answer;
`--var`, a script's update and an extract (`x`) clear the flag. The
Profiles grid's `w` and raw mode save through `save_env_edit`
(`EnvStore::save_edit`: the new keys reach the other profiles; the
status adds `copied_note`); script updates keep `save_env`. Test:
`a_placeholder_overrides_neither_shared_nor_a_collection_var`.

Profiles come from `EnvStore`: `envs: Vec<Env>` is every profile (`Env
{ name, http, env, cookies }`, the cookie jar parsed), `env_active` is
this session's name, given by the shell through `Tab::profile_changed`
(at session start and after `TabAction::SetProfile`). Loads run on a
`kludge-http-env` thread (`refresh_envs`) and merge in `poll`
(`merge_envs`, then `sync_prof_grid`); nothing loads before the first
`profile_changed`, and since `poll` runs only for the tab in front, a
session that never opens HTTP never reads the profiles. A load older
than the tab's last write (`env_writes`) is dropped and asked for again;
a moved `env_generation()` asks for one. Writes (`save_env`: grid saves,
script `mut:env` updates - into the part the key lives in, else `http`;
`save_env_cookies`: the jar, no history; `prof_create` / `prof_delete`)
go through the store synchronously on the key path, like the tab's other
KV writes.

**Two profiles per session.** The *app* profile (`app_profile`, from
`profile_changed`: the tab bar's `profile:<name>`, whose `env` part
spawned processes get) and the *HTTP* profile (`env_active`: `{{KEY}}`,
cookies, history). The HTTP one follows the app one unless
`http_override` pins it: `Enter` in the Profiles list sets the **app**
profile (posts `SetProfile`; marked `@`), `s` pins an HTTP-only profile
(marked `*`, only while pinned), `=` un-pins. Per session tab state, not
persisted. `Tab::profile_note` gives the shell ` http:<name>` for the
tab bar while they differ; the sidebar title says `Profiles (http:
follows app)` / `(http: qa)` (shortened to fit).

**The sidebar's Profiles view** (`profiles.rs`). The sidebar has two
views, `SideView::{Collections, Profiles}`, named in its border title
(`Collections | Profiles (http: ...)`, the open one highlighted); `H` / `L` in the
sidebar switch (the sidebar had no `H`/`L`; `[`/`]` stay the area keys,
`Tab` in the sidebar stays the shell's), and `E` from any pane calls `focus_profiles`
(sidebar focus, Profiles view, list focus, cursor on the active
profile). The view is a list (`prof_cursor` into `envs`; `@` = the app
profile, `*` = an HTTP-only pin; `Nh Me` var counts; at most a third of the height) above the
shared `kludge_tab_api::ProfileGrid` for the profile under the cursor
(`prof_grid`), both inside the sidebar (25% of the width). `ProfFocus::
{List, Grid}` says which has the keys: `profiles_key` runs before the
tab's single-letter globals whenever the sidebar shows Profiles (the
grid binds `S`, `I`, `E`, `y`, `p`, `v`...), and returns `false` for
keys it doesn't own so `[`/`]`, `x`, ... still work (`s` sends only
from the grid: in the list it pins). List:
`j/k g/G` (refused while the grid is dirty), `Enter` sets the app
profile (`SetProfile`), `s` pins the HTTP profile, `=` follows the app
again, `l`/`Right` -> grid, `n` new (the grid's form), `Esc` -> the
Collections view; `[`/`]` leave like any area. A permanent footer, one
line (8.16; `profiles::profiles_footer(focus, width)`): the focused
half's table (`profiles_table`) through `kludge_tab_api::table_line`,
`... 1/n` when it does not fit the sidebar, `? keys` last - `Enter app
s http-only  = follow  n new  l edit ...` in the list; no key string
written for it. Test: `the_profiles_footer_and_its_keys`
(`PROFILES_FOOTER_40`). Grid:
the shared grid's keys; `h`/`Left`/`Esc` -> list. Either: `w` saves the
grid's working copy into `envs[i]` + the store (the jar as last known
stays), `r` reverts, `R` opens raw mode (`prof_raw`: the vim buffer
from `kludge-buffer` over the request + response panes; `:w`/`:wq`/`:x`
-> `ProfileGrid::apply_raw` + save, `q`/`Esc`/`:q` leave when clean,
`:q!` discards). `I` / `E` file work runs on a `kludge-http-profile-io`
thread (`ProfIo`, merged by `drain_prof_io` in `poll`); relative paths
resolve in `SessionCtx::cwd`. Grid popups draw over the whole tab
(`render_popup` last in `render`). `captures_input` is true while the
grid captures (a popup, a range, a pending `z`) or raw mode is open.
The clipboard is `arboard` (`profiles::SystemClip`); tests inject one.

The old `E` picker and the Vars sub-tab are gone (the sub-tab since the
HTTP-maturity pass 1: collection vars are in the sidebar). `v` still creates a
profile (a footer prompt) and posts `SetProfile` for it. The profile
name is never a value, so the chat context (`profile:`) and history
record it as before.

Pre/post scripts run with the session's child env
(`SessionCtx::child_env`, the active profile's `env` part; the tab
keeps the ctx it was built with), `KLUDGE_CTX` set after it. Scripts
stay external (`node` / `python3` on `$PATH`, no embedded engine).

Pass 2 tests: `nav_tests` (rewritten for the v3.15 feedback: only `]` /
`[` cross areas - `Right` from the sidebar never leaves it, `]` does;
`Left` / `Right` / `h` / `l` switch request sub-tabs; the URL bar's ends;
the key / value column (`left_right_in_a_kv_table_pick_the_column`); the
tree's `h` (`h_folds_or_goes_to_the_parent_in_the_tree`) and `l` /
`Right`; `Tab` sub-tabs and `claims_tab_key`; arrows and `h` / `l` inside
the one-line editors, a cell and the body buffer), `tabs::tests` (plan test 5:
three tabs, `gt` / `gT`, Enter focusing an open one, `x` with the
response following, the dirty `+` and its `y/n`, the strip restored in
a new session in the same directory and not in another; the 12 cap and
the scrolled strip), `body_edit::tests` (plan test 6: `=` on
`{"a":1,"b":[1,2]}`, `:w` / `:q`, a multi-line paste, invalid JSON saved
with its position, the grammars), `response::tests` (plan test 7: a
5.6k-line JSON full size, `built` == the window, `za` / `zM` / `zR`, `/`
with `n` / `N` and the count, a hit in a closed fold, `yy` / `Y` / `yh` /
`Vjy` (the viewer rule's plan test 7: two lines, the cursor back on the
first, `i` inert; `0wvey`, `?`, `3j`, digits and `?` claimed, the
title's `json read-only`), `o`'s `OpenScratch`, `q`; `s` through the form and its refusal to
overwrite; a plain-text body; the `#[ignore]` release probe
`probe_two_mb_response`), `json::tests`. In kludge-core:
`open_scratch_lands_in_the_editor`, `a_claimed_tab_key_stays_in_the_tab`
and the glyph guard's `http:body-editor` / `http:request-strip` /
`http:response-full` / `http:response-search-input` /
`http:response-search` / `http:response-visual` / `http:response-folded` /
`http:save-response-form`.

Tests: `import::tests` (plan tests 1-2: the Bruno fixture's tree,
bodies, headers and profile vars; a linked re-import updating one
request and keeping history; Postman / OpenAPI counts and methods;
import -> export -> import equal; the `#[ignore]` release probe),
`tree::tests` (plan test 3 tree ops + persistence + refs; `I` in the
background and a second session following; plan test 8 `R` and the
watcher; the collection-vars grid; a sidebar sample), fixtures in
`tests/fixtures/`. `enter_sets_the_app_profile_s_pins_http_and_equals_relinks`,
`the_profiles_footer_and_its_keys`, `keys_resolve_http_then_env_then_shared`,
`profile_vars_come_from_the_store_and_secrets_stay_masked`,
`the_sidebar_profiles_view_sets_edits_and_saves`,
`e_from_anywhere_focuses_the_profiles_view`,
`raw_mode_round_trips_both_parts`, `the_profiles_sidebar_sample`
(`HTTP_DUMP=1` prints a 12-row sample), `scripts_get_the_session_child_
env` (skips without `python3`); the glyph guard's `http:sidebar-profiles`
/ `http:profile-add-form` / `http:sidebar-profiles-http-differs` /
`http:sidebar-collections-ops` / `http:import-form` / `http:move-picker`
in `kludge-core`.

## Everyday extras (HTTP-maturity pass 3)

**Inheritance** (`inherit.rs`). `Collection` gained `auth`, `headers`
and `folder_settings: BTreeMap<folder path, FolderSettings { auth,
headers, vars }>` (all skipped when empty, so old rows load and save
unchanged); `AuthKind::Inherit` is new (serde `inherit`; the default
stays `None`). Resolution, outermost first: vars = collection < folders
(outer to inner) < `shared` < active profile (`vars_map_for`, used by
`merged_vars_map`); headers = collection < folders < the request, by name
any case, enabled rows only, an enabled request header replacing the
inherited one (`effective`); auth = the request's unless `Inherit`, then
the innermost folder that sets one, else the collection's (`auth_for`;
a token preset is an auth and comes with it - see [Auth](#auth)).
`live_job` / `job_for(col, &SavedRequest) -> SendJob` is the one place
a send (a request tab's, a runner step's, `yc`'s) is snapshotted, so
all three agree. Drawn dimmed `(from <label>)` on Headers and Auth. `e`
in the tree -> `open_settings_editor` (a `BodyEdit` with `settings:
Some(SettingsFor)`), `:w` -> `bruno::parse_settings` (refuses unknown
blocks) -> `apply_settings_text` -> `save_collection`. Folder rename /
delete re-key / drop `folder_settings`. Bruno: `parse_settings` /
`settings_text` are the `collection.bru` / `folder.bru` reader and
writer (import, export, the editor); `merge_linked` takes the fresh
auth / headers / folder settings (the files are the source) and keeps
kludge's vars.

**Checks** (`asserts.rs`): `SavedRequest::asserts` (text, a slot field,
in `request_of!` / `fill_from_request!`), the `Assert` sub-tab (after
`Scripts` in `REQUEST_TABS`; `Vars` and `Docs` follow it, so the old
indexes hold), edited in the vim buffer (`EditTarget::Asserts`).
Grammar in the module doc: `subject op [value]`; subjects `status`
`time` `size` `body` `body<path>` `headers.<name>`; ops `== != < <= > >=
contains !contains matches !matches exists !exists`. Bruno's form
(`res.status: eq 200`, a subject ending in `:`) and all of Bruno's
operators parse too (`parse_bruno_subject`, `Op::parse` takes both
vocabularies); `to_bruno` writes a line back for a `.bru` export
(`size` has no Bruno word: dropped); `res_value` evaluates a
`vars:post-response` path. Script `test(...)` results join
`DoneResponse::checks` as outcomes whose `line` starts with
`TEST_PREFIX` (`test: `); `render_asserts` lists them under `script
tests`, the runner's report and `tally` count them like any check. `run` happens in `execute` on the send worker
after the post script; `DoneResponse::checks` carries the outcomes. Body
paths go through `json::Index` (each container on the path scanned once,
only the value parsed) - a `serde_json::Value` of a 100 KB body alone
is 0.75 ms, most of the 1 ms gate (`probe_asserts`).

**Runner** (`runner.rs`): `ask_run` -> `Prompt::Run` -> `start_run`:
one `SendJob` per request (`requests_in_order`, the tree's order
ignoring folds) and a `run_all` task that awaits `execute` for each,
feeding script `set_vars` into the next step. `RunMsg` rows merge in
`poll` (`drain_run`, cookies and env updates applied as they land);
`Esc` aborts the task (`AbortHandle`). `Runner` is per tab (per session):
the last 20 `RunReport`s, the view (`render_runs`, drawn instead of the
request + response panes; `captures_input` while open), `gr` reopens.
`run_tick` asks for a redraw every 250 ms only while a run shows.

**cURL** (`curl.rs`): `to_curl(state, vars, cookies, conn)` renders a
`SendJob`; `yc` in the global `y` chord and in the response view's.
`parse_curl` (lib.rs) gained `-F`; `apply_curl` is the URL-field paste's
(`paste_curl_into_url`, in `insert_pasted_text`: it fills the open
request, nothing saved) - `I` opens the curl import form since 8.6.
`import::Format::Curl` (a file starting `curl`) through `kludge http
import <path>` adds a request to the `curl` collection (`add_curl_request`
-> `curl_import::place_request` with the default options; its report
ends `to save it as a flow of a collection: kludge http import --curl -
--collection <name> < <path>`); the tab's path form opens the curl form
for such a file instead.

**`kludge http import --curl`** (`import/curl_import.rs`, re-exported
from `import`): `import_curl(kv, text, &CurlImportOpts { collection,
folder, name, replace }) -> CurlImported { collection, folder, name,
path, created_collection, replaced }`. `CurlImportOpts::checked` tidies
and refuses (empty / `/` in the collection, an empty folder level, an
empty name; the message names the flag - the CLI's usage error, the
server's refusal). `place_request`: the collection matched exactly, then
any case, else made (`created_collection`); the folder level by level in
any case (`resolve_folder`), else made; the name `--name` else `METHOD
/path`; a clash in that folder (any case) is overwritten in place with
`replace`, refused when the name was given (``request `x` already
exists in <coll>/<folder> (--replace overwrites it)``), made unique
(`unique_name`) when it is the default. `path` = `collection/folder/name`,
`list_headless`'s. One `save_row` (the generation bump). The CLI has
no temp file any more: the command goes over the wire
(`ClientMsg::HttpCurlImport`, protocol 18) or straight to the store.
`preview_curl(text, name) -> CurlPreview { method, url, name, headers,
query, body: PreviewBody { kind, preview }, auth }` is `--dry-run`:
nothing read or written; each header / query pair through
`kludge_storage::mask_value` as a `{key, value, secret}` object (the DB
view's rule: `is_masked_var`, the credential headers), a JSON body
through `mask_value` then compact, a form body pair by pair, a URL's
userinfo password masked, the preview cut at `PREVIEW_CHARS` (200, `...`
included); `kind` `json` / `form` (urlencoded, `--data-urlencode`,
multipart) / `text` / `none` (a Raw body without a Content-Type is
sniffed: JSON, then `k=v&...`); `auth` `bearer` / `basic` / `None` of
what is kept - `None` since 8.3.1. **No credential is imported**
(`curl_request` = `curl_request_kept(text) -> (request, dropped)` through
`without_credentials`): `CREDENTIAL_HEADERS` (`Authorization`,
`Proxy-Authorization`, any case; `--oauth2-bearer` and `-U` become those
headers in `parse_curl`), a `-u` Basic auth and a URL's `user:pass@`,
each named once in `dropped` - `CurlImported::dropped`, `CurlPreview::dropped`,
an entry's `dropped` (first, before the request's own headers) and
`add_curl_request`'s report line; the tab's URL-bar paste (`apply_curl`)
keeps them (a request typed in, not imported). `parse_curl` reads its
tokens through `curl_tokens`: `--name=value` split, combined short
flags spread (`-sSL`), an attached value split (`-XPOST`,
`CURL_SHORT_ARG`), a flag's value never re-read as flags; `--url` /
`--url-query` / `-b` / `-I` / `-m` read, `CURL_NO_ARG` passed over (any
other flag is taken to have a value). Tests:
`the_long_forms_other_clients_write_are_read`,
`credentials_are_left_out_and_named`. `is_curl_command` is the
format detection's rule. Tests: `import::curl_import::tests`
(`the_options_are_checked_and_tidied`,
`a_name_folder_and_collection_place_the_request`,
`the_default_name_is_made_unique_a_given_one_is_refused`,
`the_preview_masks_and_names_the_auth`).

**Response tools** (`resp_tools.rs`): `RespView` gained `filter_input`,
`filter` (its doc replaces the body: `resp_doc()` is filtered,
`base_doc()` isn't) and `diff`. `.` -> `run_filter` on a
`kludge-http-filter` thread (`json::value_range` finds the slice, no
tree); `x` -> `start_extract` (`value_at`: the line's key and value) ->
the compact `Form` -> `EnvProfile::set` + `save_env`; `+` -> example
form -> `SavedRequest::examples` (+ `save_collection`, 2 MB cap); `D` ->
`diff_docs` (`similar`, unified, 3 lines of context) on a
`kludge-http-diff` thread, drawn windowed by `render_diff`. The Git
review renderer is in `kludge-tab-git` and `kludge-tab-api` doesn't
expose it, so this is a local unified diff. `resp_form_kind` says what
`resp_form`'s Enter does (`Save` / `Example` / `Extract`). Filter and
diff results merge in `poll` (`drain_resp_tools`).

**Streaming** (`stream.rs`): `perform_send` reads the body by chunks
(`BodyReader`); an SSE response (or one with no length still arriving
after 300 ms) sends `SendMsg::Head` then `SendMsg::Chunk`s (whole UTF-8
characters) ahead of `Done`. `drain_send` loops over every message;
`ResponseState::Streaming` holds an `Arc<RespDoc>` appended in place
(`RespDoc::append`, `Arc::make_mut`; no re-layout), the cursor follows
the tail. `stop_stream` (`Esc`, any pane) aborts the task through
`send_abort` (a slot field) and keeps what arrived; closing the tab
aborts too, and a dropped receiver ends the read. The timeout bounds
the headers and, except for SSE, the body - from when the request goes
out, not the client build. `poll` ticks every 250 ms while streaming.

**Connection settings** (`conn.rs`): `Conn::resolve(request settings,
profile lookup)` over the reserved `[http]` keys `_timeout_ms`,
`_redirects`, `_proxy`, `_tls_verify` (active profile, else `shared`).
`Conn::client()` caches one `reqwest::Client` per setting tuple
process-wide (the old code built one per send: ~0.1 s debug, seconds the
first time for the TLS roots).

Keys added: `yc` (not in the Collections tree); `gr`; tree `Enter` (run,
collection / folder) and `e`; Assert `e` / `Enter`; response `.`, `x`
(JSON body only - else the global close-tab `x`), `+` (was `e`, a
motion in the viewer now), `D` (`E` stays
"focus Profiles"), `Esc` stops a stream; the run view's `j/k g/G Enter
H/L Esc q`; the diff's `n/N < > D q`.

Pass 3 tests: `extras_tests` (curl both ways incl. the `--curl` import;
inherited auth + headers on the wire via a local server; a 3-request
folder run's table, `H`, `Enter`, `gr`; `Esc` cancels a run; `x`; the
filter, `e`, `D`; SSE incremental + the counter + `Esc`; a slow chunked
JSON streams then lays out; `_timeout_ms`; the Assert sub-tab after a
send; the tree's `e` + folder rename), `import::tests::bruno_collection_
and_folder_settings_are_inherited` (fixture `bruno-inherit`),
`asserts::tests`, `inherit::tests`, `conn::tests`, `curl::tests`
(round trip through `parse_curl`), `json::tests::value_range_...`,
`resp_tools::tests`, `stream::tests`; probes `probe_asserts`,
`probe_stream_frames` (`#[ignore]`, release); the glyph guard's
`http:example-diff` / `http:streaming-response` / `http:assert-subtab` /
`http:runner-table` (via `show_diff_sample` / `show_stream` /
`show_checks` / `show_run_sample`, `#[doc(hidden)]`). Test sends go to
`test_support::serve` (a std-thread HTTP/1.1 server on 127.0.0.1:0) on
`net_rt()` (a 2-worker runtime).

## Pre / post scripts (`scripts.rs`, the Bruno shim)

The Scripts sub-tab has three blocks: pre-request, post-response and
tests (`ScriptField::{Pre, Post, Tests}`; `SavedRequest::tests` runs in
`post_lang`). Collections and folders carry `pre_script` /
`post_script` / `tests` too (`Collection`, `FolderSettings`; JavaScript,
`collection.bru` / `folder.bru`'s blocks, edited by the tree's `e` with
the rest of the settings: `settings_text` / `parse_settings`; a `#` at
column 0 is a comment there, so a script's own `#` lines survive).

`job_for` collects `scripts::Segment`s in Bruno's order -
`inherit::script_layers` gives the collection then each folder outer to
inner: pre = layers' pre, request pre; post = request post, layers' post
inner to outer, request tests, layers' tests inner to outer.
`execute` runs `scripts::groups` (contiguous runs of one language) one
process each - `node -e assets/bru.js` / python3 importing
`assets/bru.py` (`include_str!`; `py_module` writes it once to
`$TMPDIR/kludge-shim/kludge_bru_<hash>.py` so python caches the
bytecode - compiling it was ~3 ms a run - else `-c`) - with `{"ctx",
"segments"}` on stdin (`KLUDGE_CTX` also set while the context is under
120 KB). The python prelude imports neither `json` nor `re` up front
(~12 ms here): it reads the payload, kludge's own serde_json output,
with a builtins-free `eval` (JSON's literals and escapes are Python's
once `true` / `false` / `null` are named; `json.loads` if that fails)
and writes its line with `_dump`. Measured (`probe_shim_overhead`, the
old `node -e` / `python3 -c` run against `run_group`, both through
tokio): +1.1-1.3 ms node, +1.5-2.1 ms python3. The prelude runs each
segment as an `AsyncFunction(bru, req, res, test, expect, require,
console, process)` (python: `exec` with a fresh globals dict), so a
syntax error is one segment's, and prints `__KLUDGE_SHIM__ {json}`
(`ScriptMutations`) at the end when anything was set. `parse_output`
strips that line from the Logs and merges it over the legacy
last-line JSON, so pre-shim scripts work unchanged. Between groups the
mutations apply (`apply_mutations_pre`: url / method / body / headers /
timeout, `set_vars` into this send's `env_vars` and `env_updates`), so
the next group's context sees them. Unknown API names throw through a
`Proxy` (python: `__getattr__`) naming the call.

Order in `execute`: pre groups -> `dynvars::expand_send` -> the OAuth
check (`oauth::ensure_fresh`) -> `perform_send` -> `vars_post`
(`post_var_value`) -> post groups (tests collected) -> `asserts::run` +
the tests as outcomes. `SendMsg::{Done, Error}` carry `oauth` and
`flow` (`scripts::Flow`: `setNextRequest`, `stopExecution`);
`skip_request` returns an `Error` before the send. Request vars:
`vars_pre` folds into `env_vars` in `job_for` over everything else;
`vars_post` are `(name, res.path)` pairs. Both are slot fields, edited
as `.bru` blocks (`EditTarget::Vars`, `bruno::request_vars_text` /
`parse_request_vars`; another block refuses the `:w`).

Path params are Params rows named `:id` (`resolve_path_params` in
`job_for`: whole `/:name` segments only, the rows leave the query), so
the send, the runner and `yc` agree. `{{$...}}` dynamic vars
(`dynvars.rs`) expand once per send, after the pre scripts, over the
request and the `env_vars` values; the tab's fields keep the text.

Logs surface in the `Logs` response tab (each group's stdout; a
`[js]` / `[python]` header when a phase ran more than one process).
Scripts run with the session's child env (`SessionCtx::child_env`).
`bru.cwd()` is the linked collection's folder, else `ctx.cwd()`.

## Auth

`Auth` request tab supports `None` / `Inherit` / `Bearer` / `Basic` /
`ApiKey` (header or query) / `Digest` / `NTLM` / `AWS SigV4` ([HTTP
pass 2](#http-pass-2)) / `OAuth2` (grants: client credentials,
password, authorization code, refresh token - `OAuthGrant::RefreshToken`,
whose Refresh token field is editable). OAuth tokens persist on the auth
struct so later sends reuse them; `f` fetches by hand (`fetch_oauth_token`,
`oauth::refresh_form` for the refresh-token grant).

**Refresh on send** (`oauth.rs`): `execute` calls `ensure_fresh` when the
auth is OAuth2 and `needs_token` (no access token, or `expires_at - 30
s` passed): a refresh token -> the `refresh_token` grant (failing that,
client credentials / password re-run their grant); none -> those two
re-run, refresh-token can't, authorization code returns an error (the
send goes on with the old token). A process-wide map of per-config
`tokio::sync::Mutex<Option<Refreshed>>` (key: `manual_cache_key`, the
cache's) keeps one refresh in flight: a waiter takes the token the
first got when it differs from its own and is still good. A slot nobody
holds whose token is gone or expired is removed by the server's
5-minute `oauth` sweep (`sweep_expired_tokens` -> `oauth::sweep_in_flight`;
it used to stay until the next refresh of that config). Test:
`oauth::tests::the_sweep_drops_expired_in_flight_slots_and_keeps_good_or_held_ones`. The result
rides `SendMsg::Done::oauth` with the `AuthSrc` (`Request`, `Folder`,
`Collection`; `inherit::auth_origin`), and `apply_oauth_result` puts it
there - the live request (a clean tab also saves it into the stored
request, a dirty one just stays dirty), or the folder's / collection's
auth, saved; a runner row applies it to the step's stored request. The
status adds `| token refreshed` (or `| token refresh failed: ...`).
Before refreshing, `execute` looks the config up in the shared token
cache (`http/oauth_tokens`, key `oauth::manual_cache_key`: a SHA-256 of
the resolved token URL, client, secret, grant, scope, user, password)
and stores what it refreshed there, so another tab / session with the
same config takes it. KV calls from the worker go through
`spawn_blocking` (store calls are blocking file I/O: never on a
runtime thread).

**Tokens are per user** (one client id and token URL, a different
`USERNAME` per profile - local / dev / qa at work). `OAuth2State::token_key`
(serde default, skipped when empty) is the `manual_cache_key` the
request's tokens were fetched or cached under; `Refreshed` carries it and
`apply` stamps it (a send's result, the `f` fetch - which also stores its
token in the shared cache now). `oauth::owns_tokens` trusts the request's
own tokens only with no token URL (a pasted bearer) or `token_key ==
manual_cache_key(o, vars)` for this send's vars; `oauth::own_tokens` is
the auth with the rest dropped (the access token unless it is a whole
`{{KEY}}`; the refresh token unless it is the refresh-token grant's input,
or an older build's authorization-code one with no `token_key`), and is
what `execute`, `fresh_manual`, `token_of_job` (`kl http token`),
`to_curl` (`yc`), `codegen::resolve` (`yC`, `kl http show`) and the Auth
pane use - the pane reads `(no token for this profile yet)` for another
user's token. Untrusted: the shared cache by this config's key, else a
fetch; another user's refresh token is never sent, and `apply` does not
keep it beside a new key's access token. An older build's request (empty
`token_key`, token URL set) does one cache lookup or fetch per profile
after the upgrade. A hand-typed access token (`OAuthField::AccessToken`'s
edit path, `stamp_typed_token`; no key reaches that field today) takes
the key of the profile it was typed under. The Postman export writes
`accessToken` only when `own_tokens` with no profile keeps it (no token
URL, or a `{{KEY}}`); hurl never writes a token (`{{kludge_token}}`,
filled by `token_of_job`). The authorization-code grant's key names no
user (the identity is the browser login): it stays token URL, client,
secret, grant, scope. Presets were already per user (`PresetConfig::
cache_key` hashes the resolved inputs; the request holds no preset
token). Tests: `user_token_tests` (a profile switch fetches b's and
never sends a's, back on dev a's cached one with no fetch; the same
headless; an older build's token; a's refresh token never refreshes b;
one user in two profiles shares one token; a pasted token with no URL; a
hand-typed one; the preset version; the in-flight memo keyed like the
cache).

**Token presets** (`oauth.rs` bottom half; the engine is the
`kludge-oauth` crate - read its CLAUDE.md). There is no preset table: a
preset is a key prefix the profile defines (`kludge_oauth::discover` over
`active_env_vars_map()`; `discovered_presets`). `Auth::preset` (serde
`oauth_preset`, skipped when empty) stores the prefix (any case; the old
table's names were the prefixes, so nothing migrated); it rides `auth`, so the
slot / `request_of!` / strip / save paths needed nothing. Request state.
**Service accounts** (one endpoint and client, several users) are
presets that extend a base: `B2B_ADMIN_OAUTH_EXTENDS=B2B` +
`B2B_ADMIN_OAUTH_USERNAME` / `_PASSWORD`, one per account; the picker
lists `B2B Admin`, `B2B Reader` and hides a credential-less `B2B`.
All of it is `kludge-oauth`'s (`discover` / `from_profile`); picking the
account is picking the preset, so nothing in this crate changed for it.
**A folder / the collection carries one too** (their `Auth::preset`,
written in the `e` text / `folder.bru` / `collection.bru` as a
`kludge:oauth_preset: <PREFIX>` line in the `auth` block -
`parse_settings` / `settings_text`; Bruno reads only `mode`). A preset
alone is an auth: `Auth::is_unset` is `None` / `Inherit` **and** no
preset, so the level is not skipped by `auth_for`, survives serde
(`skip_serializing_if`) and keeps `FolderSettings::is_empty` false;
Postman's export still writes no scheme for it (`level_auth`).
`inherit::effective` hands an `Inherit` request the inherited auth with
its preset, the request's own preset over it (also with no collection);
`preset_for` / `HttpTab::live_preset` give the preset and its origin
(`folder <path>` / `collection <name>`, `None` = the request's own) for
the UI: `f` / `o` on the Auth tab of any non-OAuth kind with a live
preset (`handle_auth_normal`), the Headers row (`(JWT preset from
folder a)`), `fill_preset_memo`, `clear_request_tokens`, the Auth
tab's `inherits token preset JWT from folder a` (`inherited_preset_lines`)
and the `f` status (`preset JWT from folder a: token fetched ..`; the
origin rides `preset_rx`). Tests: `preset_tests::a_folder_preset_reaches_an_inheriting_send`,
`a_collection_preset_reaches_an_inheriting_send`,
`the_requests_own_preset_wins_and_none_gets_nothing`,
`the_runners_send_an_inherited_preset_token`,
`f_on_an_inheriting_request_fetches_the_inherited_preset`,
`the_settings_text_carries_a_folder_preset`;
`inherit::tests::a_preset_is_an_auth_and_rides_the_inheritance`.
`job_for` resolves the **effective** auth's preset (`effective`'s, so
the send, the runners and `kludge http run` agree) with
`preset_config_for` against
`active_env_vars_map()` (the merged HTTP profile, `shared` under it;
collection vars do not apply; never `std::env`) into
`SendJob::preset: Option<Result<PresetConfig, String>>`, and the job
carries `kv`. `execute`, after `dynvars`: a preset replaces the auth -
`oauth::preset_token(cfg, kv, false)` (the process-wide `IN_FLIGHT`
lock per cache key, the cached row while `expires_at - 30 s` is ahead,
else the cached refresh token's grant, else the preset's grant; stored
back, `tokens_generation()` bumped) and `state.auth` becomes an OAuth2
auth holding only that token; a failure (unresolved key, endpoint error)
returns `SendMsg::Error` before the request. `SendMsg::{Done, Error}`
carry `preset: Option<PresetOutcome { name, cache_key, expires_at,
fetched }>` - never the token; `note_preset` puts the expiry in the
per-session `preset_memo` and the status suffix (`| JWT preset token`
/ `... fetched`). `preset_memo` is dropped when `tokens_generation()`
moves (`sync_token_generation`, at the top of `poll` - before the
drains, since a fetch bumps the generation before its result is sent).
**The memo is filled from the store** (`fill_preset_memo`): when it has
no entry for the request's preset's cache key, one `cached_token` get
puts the row's `expires_at` there (`0` = no token, a remembered miss),
so the rows show `token exp in ..` / `expired` after a restart or in a
second session. It runs in `poll` after the drains (a send's outcome
fills the memo first) and after `merge_envs` (the cache key is the
resolved profile's, so on the poll where the profile vars land - a
restart, a second session - that same poll fills it; before it the
preset does not resolve and nothing is read), in `cycle_preset`,
`load_request` and at the end of `restore_strip` - never in `render`;
once per key per token generation (a write from another
process does not move this one's generation: a remembered miss stays
until something here writes or clears). Per poll with a preset set it
costs the preset's resolution and cache-key hash (~5-20 us, `#[ignore]`
`probe_preset_memo_cost_per_poll`). The token never reaches the
collection row, the strip, history, the status or a `Debug` (the
`CachedToken` / `PresetOutcome` / `kludge_oauth` `Debug`s are
hand-written); `yc` leaves it out.

**Expired tokens leave the store** (`oauth::prune_expired(kv, now) ->
Pruned { deleted, cleared }`, exported from the crate root). A row is
stale when `CachedToken::still_good` is false: no access token, or
`expires_at - EARLY_SECS <= now`, or (`expires_at == 0`) `now -
fetched_at >= NO_EXPIRY_REUSE_SECS` (60 s). A stale row without a
refresh token is deleted (an unreadable row too); one with a refresh
token is rewritten holding only it (`access_token` empty, `expires_at`
0, `fetched_at` kept: `settle_stale`) - an already cleared row is left
alone, so a prune does not rewrite it each time. Deletes compact the
table (`KvStore::compact`); anything changed bumps
`tokens_generation()` once. A row whose preset fetch holds its
`IN_FLIGHT` slot is skipped (`try_lock`), and a row rewritten since the
scan is left. It runs: **at server start** (kludge-core
`server::prepare_rows`, beside the cloud creds' `prepare`; one log line
from `Pruned::log_line`, counts only); **periodically** from `poll`
(`maybe_prune_tokens`: at most once per `PRUNE_EVERY` = 5 min per
process - `prune_due` takes the shared `PRUNE_STAMP` before the
`kludge-http-tokens` thread starts, so ten sessions prune once; the
tab's `prune_stamp` is `None` under the crate's own `cfg(test)`, and a
test gives a tab a private stamp); **on use** (`take_cached`, in
`preset_token` and `manual_cached`: a stale row is settled before the
fetch, so a failed fetch leaves no expired token; the row as read still
lends its refresh token - `preset_token` tries the refresh grant with
it, and the manual send path, when `manual_cached` answers
`ManualCache::Stale { refresh_token }` and the auth has no refresh
token of its own, gives it to `ensure_fresh`). `o` (`forget_tokens`) is
unchanged. Tests: `oauth::tests::prune_expired_deletes_clears_and_keeps_good_rows`,
`prune_expired_skips_a_row_with_a_fetch_in_flight`, `prune_due_once_per_window`;
`preset_tests::a_stale_preset_row_is_settled_before_the_fetch`,
`a_stale_manual_row_lends_its_refresh_token_and_is_cleared`,
`the_periodic_prune_runs_once_per_window_across_sessions` (the counting
`KvStore`'s token-table scans); kludge-core
`server::tests::startup_prunes_expired_oauth_tokens`.

UI: the OAuth 2.0 field list has `OAuthField::Preset` after `Grant`,
**one line** (`preset_auth_spans(budget)`): `Preset token  off [Azure]
B2B DX ...` - `off` then `preset_options()` (the discovered presets,
plus the request's own when the profile doesn't define it), the choice
in brackets (yellow; red when `from_profile` fails), configured ones
plain, unconfigured dimmed; `preset_window` keeps the choice in view
with at most 9 items and `< ` / ` >` where more are hidden, clamped to
the pane width (no wrap); the token's expiry follows when it fits.
Nothing discovered: `none - add <PREFIX>_OAUTH_CLIENT_ID to the HTTP
profile`. `Enter` / `e` / `Right` -> `cycle_preset(true)`, `Left` ->
`cycle_preset(false)` (`handle_request_key` takes `Left` / `Right` on
that row - `on_auth_preset_row` - before they step the sub-tab): off ->
every option -> off, wrapping; an unconfigured one is chosen too and
the status line says `preset Azure: set AZURE_OAUTH_CLIENT_ID in the
HTTP profile` (the row stays one line). `f` with a preset set ->
`fetch_preset_token` (`preset_token(cfg, kv, false)` on `preset_rx`:
the cached token while it is good, as a send - `preset JWT: token cached
(exp in 52m)` / `token fetched (exp in 59m)`; it used to force a
fetch, so every `f` minted a new token). **`o` then `f` forces a new
one.** `o` ->
`clear_request_tokens` (the auth's tokens, the manual and preset cache
rows - `forget_tokens` - and the manual config's in-flight memo,
`forget_inflight`). Headers: `preset_row_visible()` (a preset set,
or one discovered) draws `preset_header_line` above the table - `[x]
Authorization  Bearer ********  (JWT preset)` (the display name; +
`token exp in ..` from the memo) or `(token preset off - Enter: JWT /
...)` (the discovered presets).
`handle_preset_row_key` runs first in `handle_request_key` on Headers:
`k` at row 0 sets `preset_row_focus`; on the row `t` / `Enter` cycle, `f`
gets the token (cached while good), `o` clears, `j` leaves, `k` / sub-tab keys pass (so
`request_at_top` - row 0 *and* the row focused - goes to the URL bar),
`a` leaves and adds, the rest are swallowed. Not a slot field (view
state). Bruno: `to_bru` writes `kludge:oauth_preset: <name>` into
`meta`, `parse_bru` reads it (`kludge_meta`: the dictionary splits at
the first `:`, so the key is `kludge`).

Tests: `preset_tests` (the Auth row is one line with the choice in
brackets and the next field on the next screen row, `e` / `Enter` /
`Right` / `Left` cycle every discovered preset incl. an unconfigured one
with its status message, `_OAUTH_NAME` / `_OAUTH_ORDER`; the `none -
add ...` wording and an undefined stored preset; scrolling with 14
presets and a narrow pane; `preset_window`; the Headers row appears /
cycles / disables, lists discovered presets and `k` / `j` around it; a send through
`serve`'s fake token endpoint + API for a discovered `JWT_OAUTH_*` set - `Bearer` injected, reused on the
second send, re-fetched inside the margin, `o` clears, `f` reuses, a
401 with the secret echoed is masked, a missing key fails the send, and
no `tok-` / secret on the TestBackend screen, the status, history,
collections or the strip; the preset saved with the request, not its
token; Bruno `to_bru` / `parse_bru` and an `export_folder` -> `read`
round trip; the `env::var` grep guard; the manual config cache shared
by two tabs; service accounts extending a template `B2B` are exactly
the picker's `B2B Admin` / `B2B Reader`, configured, the admin's user
resolved; reuse until expiry: `f` twice is one token request and says
`token cached`, `o` then `f` fetches - on the Auth row and the Headers
row (`f_reuses_the_cached_token_and_o_then_f_fetches_a_new_one`); a new
tab over the same store shows the expiry before any send, its send makes
no token request, a stored token gone stale reads `expired` and the next
send fetches (`a_second_session_reuses_the_stored_token_and_shows_its_expiry`);
a remembered miss costs one store read for 100 polls and 5 renders,
bounded by the generation moves (`the_memo_reads_the_store_once_per_generation_not_per_poll`,
a counting `KvStore`); a 3-step folder run is one token request, a second
run none (`a_runner_run_shares_one_preset_token_across_its_steps_and_runs`);
`run_headless` stores what it fetched and reuses it, and a tab built
afterwards does too (`the_headless_runner_stores_and_reuses_the_preset_token`)), kludge-core's glyph guard `http:auth-preset-row` /
`http:headers-virtual-auth` (`show_preset_sample`).

## HTTP pass 2

Plan `docs/plans/http-pass-2.md`. Modules: `auth/` (`digest.rs`,
`ntlm.rs`, `mod.rs`: SigV4), `cookies.rs`, `history.rs`, `popup.rs`,
`codegen.rs`, `export/` (`postman.rs`, `openapi.rs`), `import/insomnia.rs`,
`import/har.rs`; `resp_tools.rs` (the diff), `runner.rs` (options,
report, headless), `conn.rs` (TLS keys). The SigV4 signer is the
`kludge-sigv4` crate (moved from `kludge-tab-cloud`, which re-exports
it: `pub use kludge_sigv4::*` in its `auth/sigv4.rs`).

**Popups** (`popup.rs`): one `HttpTab::popup: Option<Popup>` -
`Popup::Form { form, kind: FormKind::{Cookie(Option<usize>),
RunOptions(TreeTarget), RunReport(run), Export { col, format }} }` and
`Popup::Pick { title, items, cursor, kind: PickKind::{Diff(sources),
Codegen, Export(col)} }`. It captures every key (checked right after the
prompt in `handle_key_inner`), draws last over the whole tab
(`render_popup_pass2`), takes pastes (`popup_paste`), counts for
`captures_input` (and not `allows_leader`), and holds a tree reload
(`drain_tree`'s `held`). A form's Enter dispatches to `submit_cookie` /
`submit_run_options` / `submit_run_report` / `submit_export`; an `Err`
keeps the form with the reason. A picker: `j k g G`, `Enter` / `l`, `1`..`9`,
`Esc` / `q`. Here titles `Popup::here_title`, rows `popup_hints`.

**Auth kinds** (`AuthKind::{Digest, Ntlm, AwsV4}`, serde `digest` /
`ntlm` / `awsv4`; `AUTH_KINDS` is the `t` order): Digest and NTLM reuse
`basic_username` / `basic_password`; `ntlm_domain` and the `aws_*` fields
are new on `Auth` (skipped when empty), edited through
`EditTarget::AuthExtra(AuthField)` (`AWS_FIELDS` order; `Auth::field` /
`field_mut`). The send (`perform_send`) is now `build_request` (method,
URL, query, auth headers - `auth_header` overrides -, cookies, headers,
body; rebuilt for a second round since a multipart body can't be cloned)
+ `execute_by` (the deadline) + `read_response` (head, streaming, body).
NTLM sends `NTLM <negotiate()>` first; SigV4 calls `auth::sign_aws` on
the built request (`AwsKeys::of` resolves the fields, a missing one
fails the send); a `401` runs `second_round_auth` (Digest:
`digest::challenges` -> `authorization`; NTLM: `challenge_in` ->
`parse_challenge` -> `authenticate`), drains the 401's body (the NTLM
connection goes back to the pool) and sends once more. MD5 comes from
`md-5`; MD4 is `ntlm::md4` (RFC 1320).
`curl.rs` writes `--digest` / `--ntlm` / `--aws-sigv4`, Bruno's
`auth:digest` / `auth:ntlm` / `auth:awsv4` import / export
(`bruno::bru_mode`), Postman / Insomnia read and write them. The Auth
selector windows the nine kinds to the pane (`auth_kind_selector_line`).

**TLS** (`conn.rs`): `_client_cert` (PEM: cert chain + key unless
`_client_key`), `_client_key`, `_ca_cert` (a PEM bundle,
`Certificate::from_pem_bundle`, added to the built-in roots), and
`_client_cert_password` / a `.p12` / `.pfx` -> an error naming the
`openssl pkcs12` conversion (rustls only: no PKCS#12). Any TLS key
selects rustls (`use_rustls_tls`): the full build also has reqwest's
`default-tls` (fastembed -> hf-hub `native-tls`), which reqwest would
pick and which takes no PEM identity - the in-crate tests don't see
that, `cargo test --workspace pass2_tests` does. Paths
`Conn::rooted(ctx.cwd())` (`~/` = home); the client cache key includes
each file's mtime (`cert_stamp`). Settings shows them in
`from_profile`; `yc` adds `--cert` / `--key` / `--cacert`. Test server:
`test_support::serve_tls(require_client)` (tokio-rustls, ring) over
`tests/fixtures/tls/` (a test CA, a server cert for `127.0.0.1` /
`localhost`, a client cert; EC P-256, valid to 2125; the CA key is not
kept - regenerate all three with `openssl req -x509 ...` to change one).

**Cookies** (`cookies.rs`, `SideView::Cookies`): the active HTTP
profile's jar (`jar()`), rows in `cookie_order()` (domain, path, name),
`CookieView { cursor, reveal }`. Keys (`cookies_key`, before the
globals in `route_key`): `j k g G`, `v`, `e` / `Enter`, `n` (the form),
`d`, `D` (the domain), `X` (`Prompt::ClearJar`, `y`), `H` / `L`, `Esc`.
Writes go through `edit_jar` -> `save_env_cookies` (no history, like a
`Set-Cookie`). `parse_expiry` / `date_time` (UTC, via
`kludge_sigv4::civil_from_days`). The title (`side_tabs_title`) adds
`| Ck` only when it fits, and in the Cookies view shortens the others.

**History** (`history.rs`): `append_history(&DoneResponse) ->
Option<ts>` (the response's `history_ts`, so `D` leaves the shown one
out) writes the entry and the capped body, trims both tables. The
entry's `url` is `DoneResponse::url` = `DoneResponseRaw::url`, which
`perform_send` takes from the built `reqwest::Request` (`req.url()`, before
it goes out: `{{VARS}}` resolved, the Params rows and a query API key in
it - 6.12.0 and older stored `apply_vars(state.url)`, the URL without
its Params); it is stored whole and masked wherever it is shown
(`kludge_storage::mask_query`: the overlay's list, the `loaded ...`
status, `hay_of` - so `/` never matches a secret - `history_headless`,
`history_entry_headless`, `SendOutcome::url`), and `fts_http_history`
indexes the masked URL (kludge-storage). Old rows keep what they had.
Test: `pass2_tests::history_records_the_url_as_sent_and_the_overlay_masks_it`;
kludge-core `http_cmd::tests::history_keeps_the_query_as_sent_and_masks_it_unless_revealed`
(a Params request, `import --curl` and a Postman `url.raw` import, the
server's path, `history` / `show` plain / `--json` / `--reveal`, the
full-text index on SQLite).
`open_history` loads every entry (small rows) and builds `HistState {
query, filter, coll, shown, hay, confirm_clear }`; `hay_of` is the
lowercased search text, `filter_indices` the search (every word, the
collection). Since 4.0 `refilter_history` adds the store's full-text
matches (`text_matches`: `KvStore::text_search` -> `search(http/history,
q, 1000)` over method, URL, status and the kept body - FTS5, kept in
step by the store on every put / delete of `http/history` and
`http/history_body`), so `/` finds a word in a response body; such a row
shows ` ~ <snippet>` when the line itself does not match
(`hist.snippets`). Test: `history::tests::search_reaches_the_bodies_through_the_store`.
`load_history_entry` fills the tab (`fill_from_request!`)
and the response (`body_of`). `history_of_request(n, url)`: this
request's entries with a response. Measured (`probe_history_search`,
release): see the plan's Measurement.

**Diff** (`resp_tools.rs`): `diff_sources()` = the request's last 20
history responses (not the shown one) + its examples, newest first ->
`PickKind::Diff`; `diff_against` / `run_diff(sources, idx, swapped)`
reads a history body on choice and diffs on `kludge-http-diff`.
`DiffView { source, sources, swapped, .. }`: `D` swaps, `<` / `>` walk,
`q` / `Esc` close. `HTTP_DIFF_HERE`.

**Runner** (`runner.rs`): `RunPlan { iterations, data, delay_ms, bail }`
(`count()`: the data's rows, else iterations), `run_all(tx, jobs, plan)`
(row `it * n + step`; the data row's vars over the job's, the script
updates over those; the delay between requests; bail sends
`RunMsg::Bailed(from)`), `row_state` (shared with the report),
`RunReport::{apply, junit, json, report_for}` (the tab's `drain_run`
and the headless runner merge through `apply`). `o` on `Prompt::Run` ->
`ask_run_options` (the form) -> `submit_run_options` (`read_data_file`:
`parse_data`, CSV or a JSON array, relative to `ctx.cwd()`, 16 MB max).
`s` in the view -> `ask_run_report` -> `submit_run_report` (a
`kludge-http-save` thread, `response::write_new`, into `resp_io`).
**Headless**: `pub run_headless(kv, rt, &HeadlessRun) -> HeadlessOutcome
{ tally, exit_code, report_for, text }` builds an `HttpTab`,
`load_profiles_now`, `resolve_run_target` (`collection[/folder]`, exact
then any case), `run_steps`, `rt.block_on(run_all)` - nothing written
back. `kludge http run` (kludge-core `http_cmd.rs`) is its CLI.

**Headless, one request** (`headless.rs`, the `kl http` quick-access
verbs). `open_tab(kv, rt, &HeadlessReq { profile, cwd, providers, valkey,
vars, history_body_kb })` is the one way in (`run_headless` uses it
too): `HttpTab::new`, `load_profiles_now` (the name lowercased; empty =
`local`), the profile's `[env]` part as the ctx's child env (scripts),
`providers_fill_headless`, `with_valkey`, `--var`s over the active
profile's `[http]` part in memory. `request_of_path` resolves
`collection/folder/name` (`collection_of_path`, split out of
`resolve_run_target`, then `folder/name` exact, then any case; a miss
names ten candidates); `load_path` = `load_request` (never
`open_request_tab`: that saves the strip). Then, through the tab's own
code: `list_headless` (`requests_in_order`, no profile read; a
`RequestRow { method, path, url, collection, folder, name }` -
`folder` `None` at the root - so a caller never splits `path`: a name may
hold `/`),
`show_headless` (`codegen::resolve` over `live_job`; masked unless
`reveal`: every value of a secret var - flagged or `is_secret_key` - of
the active profile, `shared` and the collection, `Authorization`
credentials, a header / query value whose name looks secret, and the
body through `masked_body` - `history show`'s rule; `ShownRequest::masked`
is `!reveal`; test kludge-core `http_cmd::tests::show_masks_the_body_unless_revealed`),
`send_headless` (`--provider`: `provider_body_blocking` - the entry, else
the schema via `read_schema_blocking` - then `apply_provider_body_to(..,
persist: false)`; `live_job` -> `execute` -> `append_history`; `Err` for a
`SendMsg::Error`; `send_edited_headless(.., edit: Option<&RequestEdit>)
-> Result<_, SendError::{Edit, Send}>` is the same with a one-shot edit -
below), `token_headless` (the preset's `preset_token`, else a
manual OAuth's `oauth::fresh_manual` - the block `execute` now calls too
- else a Bearer value; `TokenSource::{Cache, Fetched, Request}`; the
`Debug` masks the token; the body is `token_of_job`, shared with hurl's
`--run`), `token_preset_headless` (`kl http token --preset`: a preset's
token with no request - `preset_config_for`, `cache_key`,
`oauth::preset_token`, so the same cache and in-flight lock; the body
`preset_outcome`, shared with `token_of_job`; an unknown prefix names
the presets), `presets_headless -> Vec<PresetInfo { prefix, name,
grant, host, expires_at }>` (`kl http presets`: `discover` order, the
tab picker's; `host` is `url_host` of the resolved token URL, empty
while a `{{KEY}}` remains; `expires_at` a still-good cached token's
expiry, else 0; reads the cache only, never fetches; no secret), `export_headless(.., ExportFormat::{Curl, Code(CodeLang),
Hurl}) -> Exported { text, warnings }` (`to_curl` / `codegen::render`;
hurl below),
`history_headless(kv, n, query, reveal)` (`history::matching`, shared
with the overlay's `/`) / `history_entry_headless(kv, id, reveal)` -
masked unless `reveal` through `show`'s path: `masked_header` (one rule
for both verbs - `kludge_storage::is_secret_header`, the credential
headers incl. `Cookie` / `Set-Cookie` and `is_secret_key` names; an
`Authorization` keeps its scheme; an empty value hides nothing),
`kludge_storage::mask_query` (via `masked_url`; moved there so the
full-text index uses the same rule), `masked_body` (JSON: `json_secrets` -
the strings `mask_value(HTTP_HISTORY_BODY_TABLE, ..)` hides - replaced
in place as JSON string values, never a key, by `replace_json_values`;
re-printed pretty from the masked value only when a string's encoding
is not found as written or the result would not parse; not JSON:
`mask_text`); a list row's snippet gets its body's `json_secrets` and
`mask_text` (`mask_row`). `HistoryRow::masked` (flattened into
`HistoryDetail`) says whether anything was hidden. `providers_headless` /
`provider_body_headless` (`provider_names_blocking`: one `SCAN`; the
listing is the row's - `adaptv2:dev:not-a-provider` is a name under the
prefix, so it is listed as the row lists it), `saved_provider_names(kv)`
(the `http/providers` entries' names, sorted: a store read only, never
Valkey - kludge-core's shell completion offers them). The schema read's order
is one function, `schema_after`, for `poll_schema` and the blocking
read. Writes: the token cache (as any send) and a send's history row;
no cookie, profile, collection or strip write. Tests:
`headless::tests` (`ls_is_tree_order_and_paths_resolve`,
`show_resolves_and_masks_unless_revealed`,
`history_masking_keeps_the_body_layout_and_the_scheme`,
`send_records_history_and_curl_matches_yc`,
`providers_without_a_reader_need_the_cloud_addon`); the CLI's in
kludge-core `http_cmd::tests` / `cli_out::tests`.

**One-shot edits** (`request_edit.rs`, 7.3; `kl http send <path> --edit
-`). `RequestEdit::parse(text)` reads one JSON object through an
order-keeping visitor (`Ordered`: no `preserve_order` here, so header
order comes from the parse) into `{method, url, headers: Vec<(name,
Option<value>)>, body: Option<Option<String>>, body_kind}`; every
problem is one line from `request_edit::problem` (or `EDIT_EMPTY`) -
the CLI prefixes `kludge: http send --edit: `, exit 2. The `Debug` is
hand-written (fields given and header names, never a value; test
`the_debug_names_fields_never_values`). `HttpTab::apply_edit(col, edit)`
runs on the live fields after `load_path` and the provider's fill,
before `live_job` (so `{{KEY}}` in an edited value resolves), checking
everything before it changes anything: a header matching a request
header (any case) sets the first row in place and enables it, later
rows of the name dropped; `null` removes every row of the name; a new
one is appended. `body: null` = kind `none`; a text body for a `form` /
`multipart` kind is refused; a body for kind `none` becomes `raw` (the
`fill_from_request!` rule). **Masked passthrough** (`passthrough`): a
field equal to its current value, to `MASK` (headers), or to its masked
form - `edit_masked_header` / `edit_masked_url` / `edit_masked_body`,
the same functions `HttpTab::editable_request` uses for `show --json`'s
`ShownRequest::edit` (`EditableRequest { method, url, headers:
[EditableHeader { name, value, enabled }], body, body_kind }`) - keeps
the current value; one that still holds `MASK` otherwise is refused.
The edit form masks unresolved text: a value that is only `{{KEY}}`
placeholders (an `Authorization` scheme before them allowed,
`only_placeholders`) is shown as is; else `masked_header` / the secret
values (`mask_values`) / `mask_query` per pair / `masked_body_keeping`.
`body_kind` names are what `BodyKind` serializes to (`none raw json form
multipart graph_q_l`, `BODY_KIND_NAMES`, kept equal by a test). Nothing
is saved; `append_history` records what was sent. `auth` (7.7) is the
one-shot auth below. Tests:
`request_edit::tests`; kludge-core `http_cmd::edit_tests`.

**Hurl** (`export/hurl.rs`; `kl http hurl`, the tree's `X` picker and
the `yC` picker). `HttpTab::hurl_plan(target)`: a request path, else a
folder / collection (`resolve_run_target`, `requests_in_order`), then
`hurl_of(title, picks)`: one `job_for` per `(collection, request)` -
the runner's jobs, so inheritance, path params, the effective preset
and the inherited scripts are the send's - then `hurl::write(title,
&[(path, job)]) -> Hurl { text, warnings, vars }`. In the tab: `X` ->
`Hurl` (`export::Format::Hurl`, the fourth row) -> the path form
(`<collection>.hurl`) -> `submit_export` builds the text on the key
path (`hurl_of` over the collection's `requests_in_order`, titled with
its name - the same text `hurl_plan("<name>")` gives) and `write_new`
(`create_new`) writes it on the `kludge-http-tree` job; status
`exported N request(s) to <path>` + `hurl::warning_note` (`, 1 warning:
<w>` / `, N warnings: <first>`; WebSocket requests are left out of N).
`yC` -> its last row (`codegen::HURL`) -> `copy_as_hurl`: `live_hurl()`
= `hurl::write` over `live_job()` (the working copy, an unsaved edit
included, as a send / `yc` takes it), headed by the request's tree path
(`request` when unsaved); status `copied as hurl (N lines; {{KEY}}
kept)` + the same note. Both hold no profile value (the writer's rule).
`{{KEY}}` kept (`{{$uuid}}` / `$guid` / `$randomUUID` -> hurl's
`{{newUuid}}`; another `{{$x}}` warns). Auth: a preset / OAuth 2.0 /
literal Bearer -> `Authorization: Bearer {{kludge_token}}` (one
variable per distinct source: `kludge_token_2` ...), Basic ->
`[BasicAuth]`, an API key a header / query row; a credential already
`{{KEY}}` stays, a literal one (Basic password, API key, a header /
query value whose name `is_secret_key`) becomes `{{kludge_password}}` /
`{{kludge_api_key}}` / `{{kludge_secret}}`; Digest / NTLM / SigV4 a
`#` comment + one warning. Every script segment (pre, post, tests -
inherited ones too) a comment, one warning per request. Checks:
`asserts::to_hurl` (`status`, `duration`, `header`, `jsonpath`, `body`
only where hurl means the same; `size`, `in`, `between`, `contains` on
a JSON value -> comment + warning each); `vars:post-response` `res.`
paths -> `[Captures]` (`asserts::hurl_query`). A JSON body that parses
is written as is, else a string; GraphQL a ```` ```graphql ```` block with
`variables`; `[Options] location: true` when the request follows
redirects (hurl does not by default). `Hurl::vars` lists every variable
read with its `Fill::{Var, Token, Secret(raw)}`; `hurl_run_headless`
resolves them (`apply_vars` over that request's map; `token_of_job` for
a token, the shared cache first), writes them to `variables` (mode 0600)
in a `PrivateDir` (0700, removed on drop) with the `.hurl` (unless `-o`),
and runs `hurl --test --variables-file <f> --file-root <cwd> [args]
<file>` with `ctx.apply_child_env` - nothing secret in argv; `NotFound`
-> `HURL_MISSING`. Tests: `export::hurl::tests` (`the_golden_file`
against `tests/fixtures/hurl/users-create.hurl`, byte for byte -
`HURL_GOLDEN=1` prints the text; `scripts_and_sigv4_are_comments_and_no_secret_is_written`;
`the_variables_a_run_fills`; `#[ignore]` `real_hurl_runs_the_golden_file`,
a real `hurl` against `serve`, skipped without one),
`asserts::tests::checks_convert_to_hurl`,
`export::tests::x_exports_the_collection_as_hurl_without_a_profile_value`
(the file equals `hurl_plan`'s text, no profile value or literal
password, the script's warning in the status, an existing path
refused), `pass2_tests::yc_capital_hurl_copies_the_live_request` (the
clipboard is `live_hurl`'s text with the unsaved URL, no profile value,
the warning in the status); kludge-core
`http_cmd::tests::hurl_exports_and_runs_a_fake_hurl` and the glyph
guard's `http:export-picker` / `http:codegen-picker` (each asserts its
hurl row is drawn).

**Export** (`export/`): `start_export` (`X`) -> the format picker ->
`ask_export_path` (Bruno: the tree's own form, `start_bruno_export`) ->
`submit_export` -> `write_file` (hurl: `write_new` over the text built
on the key path, above) on a `kludge-http-tree` job
(`TreeIo::Exported { path, result, warnings }`). `postman::export` (v2.1, round-trips through
`import/postman.rs`, which now also reads path variables, Digest / NTLM /
AWS v4 / OAuth auth, folder / collection events and `response`
examples), `openapi::export` (3.0.3; `split_base`, `templated`, security
schemes; `effective_auth` resolves `Inherit`).

**Codegen** (`codegen.rs`): `resolve(state, vars, cookies) -> Resolved {
method, url, headers, body: Body, challenge }` from `live_job()` (SigV4
signed at copy time), `fetch` / `python` / `httpie` / `go` / `rust`,
`TARGETS`, `render(i, r)`. `yC` (the global `y` chord and the response
view's) -> `start_codegen` -> `PickKind::Codegen` -> `copy_as_code`.
The picker's rows are `picker_rows()` = `TARGETS` then `HURL`; `render`
knows only `TARGETS`' indexes (the CLI's `CodeLang::target` too), so
`copy_as_code(i)` sends `i >= TARGETS.len()` to `copy_as_hurl` first.

Keys added (all in Here tables, `help_sections`, `hints`): tree `C`,
`X` (picker), `H` / `L` (three views), run question `o`, run view `s`,
Cookies view `j k g G v e Enter n d D X H L Esc`, history `/ f X Esc`,
response `D` (picker) and the diff's `D < >`, `yC` (global and response),
the Auth kinds in `t`. Here tables: `HTTP_COOKIES_HERE`,
`HTTP_HISTORY_HERE`, `HTTP_DIFF_HERE`; rows added to `HTTP_TREE_HERE`,
`HTTP_RESPONSE_HERE`, `HTTP_RUNNER_HERE`, `HTTP_GLOBAL_HINTS`. Help
sections `HTTP - cookies`, `HTTP - history`, `HTTP - response diff`.
The `y` chord got a which-key sheet (`Y_CHORDS`, level `http/y`: `yy
yh yp yq yc yC`) from `Tab::which_key` while `yank_pending`.

Tests: `pass2_tests` (plan tests 1-4, 6 through the tab:
`cookie_crud_through_the_view_and_the_jar_on_the_next_send`,
`client_cert_and_ca_reach_the_client`, `a_pkcs12_certificate_says_how_to_convert`,
`digest_answers_the_challenge_with_md5_and_sha256`,
`ntlm_handshake_on_the_wire`, `a_sigv4_send_has_the_right_headers`,
`the_new_auth_kinds_draw_and_round_trip_through_bruno`,
`history_search_filter_and_reload`, `diff_two_responses_and_an_example`,
`folder_scripts_edit_export_reimport_and_order`,
`runner_iterations_csv_delay_bail_and_junit`,
`headless_run_exit_code_and_report`, `yc_capital_copies_the_request_as_code`,
`help_lists_every_new_key`), `auth::digest::tests` (RFC 7616 vectors),
`auth::ntlm::tests` (RFC 1320 MD4 suite, RFC 2104 HMAC-MD5, MS-NLMP
4.2.4 NTLMv2 vectors, type 1/2/3 layouts), `auth::tests` (the SigV4
suite through a reqwest request, S3), `export::tests` (plan test 5:
the Insomnia / HAR fixtures, the Postman / OpenAPI shapes and re-import,
`X` through the tab), `codegen::tests` (plan test 6: snapshots per
target, forms / multipart / challenges, SigV4 at copy), `runner::plan_tests`,
`cookies::tests`, `history::tests` (+ `#[ignore]` probe
`probe_history_search`); kludge-core: `http_cmd::tests::run_args_parse`
/ `run_exit_code_and_report`, the glyph guard's `http:cookies-view`,
`http:cookie-form`, `http:history-search`, `http:diff-picker`,
`http:codegen-picker`, `http:run-options-form`, `http:export-picker`,
`http:auth-sigv4`, `http:auth-ntlm`, `http:settings-tls`
(`show_pass2_sample`). The SigV4 vectors live in `kludge-sigv4`.

## Opened from the CLI (`open_target.rs`, 7.4)

`kludge --tab http --request <path> [--profile <p>]` / `kl http open
<path> [--profile <p>]` (Pluck's "Open in Kludge") reach the tab as
`Tab::open_target` calls, right after the session builds it, in order:

- `pin:<p>` (`kludge_tab_api::TARGET_PIN`): `EnvStore::list` (one small
  read, once per open) has it -> `set_http_profile` (what `pin_profile` /
  the Profiles list's `s` do), status `http:<p> for {{KEY}} here`; else
  nothing pinned and the status ``open: no profile `p` (there are: ...)
  - nothing pinned`` (`runner::no_profile`, the headless verbs' text).
- `request:<path>` (`TARGET_REQUEST`): `request_of_path` - `kl http
  show`'s resolver (collection by the longest name, then `folder/name`
  exact, then any case; a name may hold `/`). Found: the sidebar back on
  Collections (providers block and edits left), `select_req` (unfolds its
  way), `open_request_tab` - the `Enter` state - status `opened
  <collection>/<folder>/<name>` (a full strip's refusal is ``open: 12
  request tabs open: x closes one``). Not found: ``open: <http show's
  miss>`` - ``no request `x` in api (there are: ...)`` / ``no collection
  `x` (there are: ...)``; the tab stays as it was.
- Anything else is ignored. Nothing is sent or saved; the strip is saved
  as any `Enter` saves it.

The notes of one open join on the status line (`a | b`, an error keeps
the red): `open_note` is set by `note_open` and cleared by the next
`handle_event`. Tests: `open_target::tests`
(`a_request_path_is_selected_and_opened_like_enter`,
`a_missing_request_names_the_candidates_and_opens_nothing`,
`a_profile_pins_and_an_unknown_one_says_so`,
`a_pin_then_a_request_and_an_unknown_target`); kludge-core
`env_tests::open_tab_targets_open_the_request_and_pin_the_profile`.

## The `?` Here section (`HttpTab::here_now`)

`here_table` returns `here_now()` (`help.rs`): the state's table, tested
in the order `handle_key_inner` hands keys out - a prompt (name, run?,
confirm), the providers filter, the flows filter, a popup (entries, the curl form, the
token form, a form, a picker by `PickKind`), the tree's move picker /
form, the raw `.env`, the body editor, a response form, the runner, a
field being edited (one-line / key-value cell / multipart part /
number), the history (its search, its clear confirm), the JSON filter /
response search, then the focused area (Cookies, Profiles list / grid,
providers, collection vars, the tree; the URL bar; the request
sub-tab, with the Headers token preset row; the response, its diff,
WebSocket). The permanent Profiles footer stays, drawn from the same
table (`profiles_footer`).

`Tab::profile_pin_label` is `Some("HTTP")` (the palette's "Set HTTP
profile..."), `pin_profile(name)` does what the Profiles list's `s`
does. `{{KEY}}`: an empty seeded cloud key (`kludge_storage::
CLOUD_SEED_KEYS`) is left out of `active_env_vars_map` - unset, so it
neither overrides `shared` / collection vars nor substitutes as `""`;
any other empty value still substitutes as `""`, as before. A Bruno
environment named `QA` merges into `qa` (names are case-insensitive);
a new one is created lowercase with the empty cloud keys. Tests:
`import::tests::an_uppercase_environment_merges_into_the_lowercase_profile`,
kludge-core `picker_tests::help_opens_on_the_here_section` /
`the_palette_sets_the_app_or_pins_the_http_profile`.

## Scripting pass (vs Bruno)

Plan `docs/plans/http-scripting.md`. Sub-tabs `Vars` (request vars) and
`Docs` (`SavedRequest::notes`, `EditTarget::Docs`, markdown grammar)
after `Assert`; the Here table's response line no longer advertises a
Timeline sub-tab (there is none: `RESPONSE_TABS` is Body / Headers /
Cookies / Logs). The runner follows `Flow` (`next_step`: by name, exact
then any case; at most `MAX_STEPS_PER_REQUEST` steps per request);
`SendJob` / `WorkingState` are `Clone` so a step can run again.

Tests: `scripts::tests` (plan test 1: the node and python shims -
`bru.setVar`, `req.setHeader`, `res.getBody().token`, a passing and a
failing `test`, unknown calls named, the legacy JSON line; both skip
with a message when the interpreter is missing; `#[ignore]` probe
`probe_shim_overhead`), `asserts::tests::every_bruno_operator_evaluates`
/ `checks_convert_to_bruno`, `dynvars::tests` (plan test 5),
`oauth::tests` (plan test 4: one refresh for two concurrent sends,
client-credentials re-fetch, auth code asks), `url_split_tests::
path_params_fill_their_segments`, and `scripting_tests` end to end over
the `bruno-scripted` fixture (plan tests 2, 3, 4, 5, 6: nothing in the
notes and an export round trip; `/users/:id` -> `/users/42`, the request
var sent, `res.body.token` into the profile, the asserts; collection
pre -> folder pre -> request pre -> request -> request post -> folder
post -> collection post (node); `setNextRequest` in a run (node); a
refresh before the send; the refresh-token grant in the form; two sends'
`$uuid`s; the Docs / Vars sub-tabs' `e` and the `docs` export). kludge-core's
glyph guard: `http:docs-subtab`, `http:vars-subtab`,
`http:scripts-tests-block`, `http:assert-script-tests`
(`show_scripting_sample`).

## Providers (`providers.rs`, `[http.providers]`)

A block above the collections tree, its own cursor
(`ProvidersState::cursor`: `Some(0)` the head row, `Some(i + 1)` shown
row `i`, `None` = the tree has it). **Drawn like the Flows block**
(8.14; presentation only, the keys and the on / off state machine
unchanged): the head `+ providers` while off (`ProvidersState::on`
false; no count - nothing is listed yet), `- providers  listing...`,
`- providers  (3)`, `- providers  (2 of 3)  /add` while filtered,
`- providers  (none under <prefix>)` for an empty listing, `- providers
(the listing failed: r lists again)` after a failed one
(`ProvidersState::failed`, set by `poll_providers`'s error arm, cleared
by the next `list_providers`; the status line still says why), and
unavailable `+ providers  (set [http.providers] valkey, prefix)` /
`(needs the Cloud addon)` in dark gray; rows `  <name>` with `  saved`
dim beside a provider that has an entry. The drawing and the filter are
`side_block.rs`, shared with the Flows block: `sel` (the cursor row
style), `head_label` (`- name` / `+ name`), `count_spans` (`  (N)` or
`  (k of n)  /q` plus the cursor mark while typing), `row` (`  name` in
LightGreen, then a dim `  second`), `narrow` (case-insensitive
substring), `query_key` (the `/` line's keys). Test:
`flows_block::tests::both_blocks_draw_heads_and_rows_with_the_same_structure`
(the same columns and styles for heads, counts, names and second
columns), `providers::tests::every_state_draws_like_the_flows_block`. Hooked in four places:
`tree_key` hands every key to `providers_key` while the block has the
cursor (it returns `false` only for the area / global keys `] [ } { x s
S A E H L C Y '` `Esc` `Tab` - `s` on a provider row and `Esc` with a
kept filter are the block's), and `k` on the tree's first row (any
`j`/`k` on an empty tree) moves up into it; `handle_key_inner` gives
every key to `providers_query_key` while the `/` filter is typed
(`providers_typing`, also in `captures_input` / `allows_leader`'s typing
set, `here` = `Here: providers filter`, `hints` =
`HTTP_PROVIDERS_FILTER_HINTS`; a paste goes into the query);
`render_sidebar` draws it first (`render_providers`, the children at
most half the sidebar, scrolled) and dims the tree's highlight while the
block has the cursor; `poll` merges its replies (`poll_providers`).
State is per session (the tab).

Keys: `m` / `Enter` on the providers row toggle; `r` (`R` too) lists
again and re-reads the entries, the filter kept; `/` (block open) types
the filter - `ProvidersState::query`, every key text, `Enter` keeps it
(`filter`), `Esc` clears both; `refilter` recomputes `shown` (indexes
into `names`, case-insensitive substring) and clamps the cursor, so `j`
/ `k` move over the shown rows only; the head row reads `- providers
(<shown> of <total>)  /<q>` (the cursor mark at its end while typing).
On a provider row: `Enter` / `l` / `o` fill (`open_provider`), `s` saves
the entry (`save_provider_entry`), `d` asks `Prompt::ProviderDelete(name)`
(the footer ` delete  provider entry <name> ? (y deletes, any other key
keeps it)`; `y` / `Y` -> `delete_provider_entry`, any other key cancels).

**The target** (`find_provider_target` -> `Target::{Slot(i), Saved(col,
req)}`, `provider_target(name)` brings it to the front): the active tab
when it shows a saved request whose live URL `is_runprovider` (last path
segment `runprovider`, any case, trailing `/`, query, fragment
ignored); else another open tab's (tab order, `switch_slot`); else the
first such request of `providers_col()` (`[http.providers] collection`,
any case); else of any collection in list order (both
`open_request_tab`). A tab without a saved request never counts (the
header goes on its collection). None: `provider <name>: no runprovider
request open or in a collection - make one first (POST
{{BASE}}/runprovider)`, checked before any Valkey read and again when
the schema read lands (`fill_from_schema`). Nothing is ever created or
saved: `apply_provider_body(col, body, HeaderSet)` runs
`provider_setup(col)` on the target's collection (saved only on a
change), sets `body` / `body_kind = Json`, the request's own `<header>`
per `HeaderSet::{Keep, Set(v), Remove}`, and sets `dirty` +
`strip_touched` when anything changed (a hand edit's rule). URL,
method, auth, notes and name are never touched.

**Entries** (`TREE_PROVIDERS` = `http/providers`, key = the name,
`ProviderEntry { v: 1, name, body, header: Option<String>, saved_at }`,
serde defaults): `load_entries` at `HttpTab::new` and on every listing;
`saved` beside the name = an entry. `Enter` with one: its body, `HeaderSet::Set(header)` or
`Remove` when `None`, no Valkey read, status `provider <name>: body from
the saved entry`. `s`: the target's body and its own enabled `<header>`
value (the active tab's live fields, another slot's, or the saved
request's - `s` opens nothing), status `provider <name>: entry saved (N
bytes)`. `store_provider_entry(kv, name, body) -> ProviderSaved { name,
replaced, bytes }` (8.4, `kludge http providers save`; the server's
`HttpProviderSave` and the no-server CLI both call it) writes the same
row with the body as given and the old entry's `header` kept (`None` for
a new one); the caller checks the name. Every entry write - `s`, `d`,
`store_provider_entry` - bumps `providers_generation()`, and
`poll_providers` re-reads the entries when it moved
(`ProvidersState::seen_gen`), so a save through the server shows its
`[x]` in every open tab without `r`. Test:
`a_stored_entry_keeps_the_header_and_an_open_tab_marks_it_on_poll`.

Valkey goes through `kludge_tab_api::ValkeyReader` (`with_valkey`;
kludge-core's `CloudValkeyReader` behind `tab-cloud`, none in the slim
build: the row says `(needs the Cloud addon)`). `set_profile(app
profile)` before each call. Listing: one `scan(valkey, "<prefix>*")`,
names by `provider_names` (after the prefix, up to `:` / `/`, deduped,
sorted any case). Schema: `key_type` -> `hash`: `read(base,
Some(schema_field))`; else `read(base:field)`, then `read(base/field)`
(`SchemaRead` / `Step`). `body_from_schema(name, schema) -> (body,
leaves, Filled::{Schema, Sample, Text, Empty})`: parsed into
`schema::Json` (an order-keeping value: this crate's `serde_json` has
no `preserve_order`, and turning it on would re-order every crate's
`Map` through feature unification); `schema::is_json_schema` (an object
with `$schema type properties items $ref oneOf anyOf allOf $defs
definitions`, each holding what a schema holds there: `"type":
"equity"` is not one) -> `schema::sample`, else `blank_strings` on the
text (every string value `""`, keys / order / numbers kept); a result
with an `input` key gives its `input`; body = `json::pretty({"input":
.., "providername": ..})`. `schema::sample` per node: `default` /
`examples[0]` / `example` / `const` / `enum[0]`; local `$ref` (any JSON
pointer, `~0` / `~1`; unresolvable -> null); `allOf` merged (objects key
by key, later wins in place, else the first); first of `oneOf` /
`anyOf`; `type` string or array (first non-`null`), no `type` with
`properties` = object, `items` = array; every property in order, one
array element (a tuple's first), `"" 0 false null`; `DEPTH` 12 caps a
cycle (`{}` / `[]` / null). Status `provider <name>: body from the schema
(N fields; s saves it as the entry)` / `no <field> under <prefix><name>
- empty input` / `<field> is not JSON - put in as text`.

The shared header: `provider_setup(col)` gives the collection the
header `<header>: {{<header>}}` (unless it has one) and the variable
`<header>` = `[http.providers] security_context`;
`sync_providers_collection` runs it from `config_changed`
(`providers_config`) and on every toggle-on over `provider_cols()` (the
collections carrying `<header>: {{<header>}}`), writing only on a
change. The headless runner (`HeadlessRun::providers`, set by `kludge
http run` from the config) fills the variable in memory when the row's
copy is empty (`providers_fill_headless`, over `provider_cols()` and
`providers_col()`). A request's own header wins (`inherit::effective`).
Never drawn whole: `cut` (80 in the `{{var}}` hover, 512 per header
value in `chat_context`).

Tests (`providers_tests.rs`, `MockValkeyReader`):
`names_come_from_the_three_key_shapes`,
`a_sample_still_blanks_and_a_json_schema_gives_a_sample`,
`the_runprovider_url_is_its_last_segment`,
`unconfigured_or_without_the_cloud_addon_the_row_is_inert`,
`enter_fills_the_runprovider_request_in_front_in_place` (hash /
`:schema` / `/schema`; no request added, nothing saved, the tab marked
modified, the header + variable on its collection),
`the_target_is_opened_found_anywhere_or_named`,
`s_saves_the_entry_enter_fills_from_it_and_d_deletes_it`,
`slash_filters_the_provider_rows`,
`m_lists_once_with_entry_marks_and_r_lists_again`,
`a_missing_schema_gives_an_empty_input_and_errors_are_one_line`,
`a_json_schema_field_gives_a_sample_in_the_request`,
`the_config_keeps_the_shared_variable_and_a_request_header_wins`,
`the_headless_runner_sends_the_shared_header`,
`the_here_table_and_help_name_the_keys_and_the_override`,
`a_long_context_is_never_drawn_whole`,
`only_valkey_and_prefix_are_required`; `providers/schema_tests.rs`
(every sample rule, a realistic schema, a self-referencing `$ref`,
`is_json_schema`, `Json` order and leaves); probe
`probe_long_context_render_and_poll` (`#[ignore]`). kludge-core's glyph
guard: `http:providers-off`, `http:providers-list`,
`http:providers-filter`, `http:providers-delete`,
`http:providers-unconfigured` (`show_providers_sample`).

## Import from a link and one-shot auth (7.7)

Plan `docs/plans/http-import-url-and-edit-auth.md` (a contract with
Pluck: the flags, exit 3 and the JSON names are fixed).

**Fetch** (`import/url.rs`, `headless::fetch_definition_headless(kv, rt,
&HeadlessReq, url, &UrlAuth)`): in the CLI process, with a reqwest
client from `conn_for` (the profile's `_proxy` / `_tls_verify` /
certificates, `Conn::resolve`). `discover`: GET the URL - a body whose
top-level `openapi` starts `3.` (JSON, else YAML: `openapi::kind_of`)
is the definition, a top-level `swagger` is refused; an HTML page's
address (`spec_address`: Swagger UI's `SwaggerUIBundle({...})` `url` /
the first `urls` entry - `js_string_key`, quoted keys, non-string values
passed over -, ReDoc's `spec-url` / `Redoc.init(..)`), resolved against
the page and checked the same; else `FALLBACK_PATHS` on the URL's origin
(`/openapi.json`, `/v3/api-docs`, `/swagger.json`, skipping one already
tried). A 401 / 403 anywhere is `FetchError::NeedsAuth { url, status }`
(the CLI's exit 3, `FetchError::line`); a refused connection on the
given URL ends it; nothing is `Failed("no OpenAPI 3 definition found
(tried ...)")`. The token (`UrlAuth::Preset` through
`token_preset_headless`, `UrlAuth::Token`) goes out as `Bearer` only to
URLs on the given URL's origin (`origin_of`); `UrlAuth`, `Fetched` hand-
written `Debug`s; nothing is written but a preset's cached token.

**Store** (`import::import_spec(kv, text, definition, source) ->
SpecReport`; the CLI's direct path and the server's
`ClientMsg::HttpUrlImport`): `openapi::parse_with(ParseOpts { base_var:
"BASE", base_url: Some(server_url(..)), op_keys: true })` - the file
import keeps `parse` (`baseUrl`, no keys). `server_url`: `servers[0].url`
joined to the definition URL, else its origin, no trailing `/`. Each
request gets `source_path` = `op_key` (`GET /items/{id}`) and
`source_hash` = the hash of the request the spec made (before the key).
No collection with `source_url == definition`: a new one, `info.title`
made unique (`unique_name`), `source_url` / `source_base` set. One: 
`merge_spec(old, fresh, base) -> (Collection, RefreshCounts, kept)` -
`merge_sourced` (shared with `merge_linked`): same hash -> the old
request as it is (the user's edits stay), another hash -> updated
(`updated_from_file`: timeout / redirects / OAuth tokens kept), gone ->
removed, new -> appended, no key -> kept (counted as `kept`); the
collection's name, vars, auth, headers, folder settings and scripts
kept; var `BASE` set to the new server only while it equals
`source_base`, and `source_base` moves on; folders = the spec's, then
old ones still holding a request or carrying settings. `SpecReport {
collection, source, definition, created, requests, added, updated,
removed, kept, paths }` (`paths` in `requests_in_order`, as `kl http ls`
prints them). Clone / move / paste in the tree clear `source_path` as for
a linked request, so a copy is never the spec's operation.

**One-shot auth** (`request_edit::AuthOverride::{Preset, Bearer}`, a
hand-written `Debug`): `RequestEdit::auth` (`{"preset": "<PREFIX>"}` /
`{"bearer": "<token>"}` / `null`; `parse_auth` refuses another key, both,
`{}`, an empty value, a non-string, a line break, a bearer holding
`********` - `problem::auth_*`), `apply_edit` checks a preset against
`discovered_presets` (`problem::auth_unknown_preset`, the canonical
prefix kept) and sets `HttpTab::send_auth`. `HttpTab::send_job` (the
tab's `send_request` and `send_edited_headless`; `live_job` stays pure
for show / `yc` / hurl) takes it: every `Authorization` header dropped
from the job, `state.auth` = the preset (`job.preset =
preset_config_for`) or a Bearer, and `sent_auth` =
`AuthOverride::recorded` (the preset, or `Bearer ********`), which
`append_history` puts in the row (no `Authorization` header). Nothing is
saved. Tests: `spec_url_tests::edit_auth_*`, kludge-core
`http_cmd::edit_tests::the_edit_auth_sends_a_bearer_or_a_preset_token_once`.

**`show --json`'s `edit.auth`** (`EditableAuth { type, preset, from,
token }`, `HttpTab::editable_auth`): `inherit::effective` over the live
request, `auth_kind_name` (`none bearer basic api_key oauth2 digest ntlm
awsv4`; a leftover `Inherit` is `none`), `from` `request` unless the
request inherits (then `inherit::auth_origin`: `folder <path>` /
`collection <name>`), `token` `MASK` for a stored literal bearer / OAuth
access token (not one that is only `{{KEY}}`s), whatever `--reveal` says.

**The `w` picker** (URL bar / request pane; `route_key`): `popup::
PickKind::SendAuth(prefixes)` - `as saved (<type or preset> [from
<origin>])`, `preset <PREFIX>[ - <name>]` per discovered preset, `paste a
token...` (`FormKind::SendToken`: one `masked_field`). A choice sends at
once through `send_once_with` (`send_auth` then `send_request`; a send
that did not start drops it, so it never reaches a later one); status
`sending with preset JWT (this send only, not saved)`. In the URL bar's
and request pane's Here rows and the help section. Tests:
`spec_url_tests` (`a_fastapi_docs_page_leads_to_its_definition_and_the_paths_are_ls_paths`,
`redoc_a_bare_yaml_spec_the_fallbacks_and_nothing`,
`swagger_2_is_refused_and_a_401_or_403_needs_auth`,
`a_token_goes_to_its_origin_only_and_is_never_stored` (a store scan,
`MemKv::holds`, after the import and after a send),
`a_preset_token_fetches_the_definition`,
`a_reimport_of_the_same_definition_updates_one_collection`,
`edit_auth_puts_the_preset_or_the_bearer_on_the_wire_once`,
`edit_auth_refusals_are_one_line_each`,
`show_json_edit_auth_names_the_kind_its_origin_and_never_the_token`,
`the_w_picker_sends_once_with_the_choice_and_saves_nothing`),
`import::url::tests`; kludge-core `http_cmd::url_tests`,
`server::tests::http_url_import_is_saved_before_the_reply`, the glyph
guard's `http:send-auth-picker` / `http:send-auth-token-form`.

## The curl import form (8.6)

`curl_import_form.rs`: `Popup::CurlImport(Box<CurlImport>)`, opened by
`HttpTab::open_curl_import(text, fallback)` - from `I` outside the tree
(`import_curl_from_clipboard`: `self.clip` read in the key handler, an
empty clipboard / no `is_curl_command` text is a status line, the open
request's collection the fallback), the tree's `I` picker row 1
(`start_import` reads the clipboard to preselect the row;
`import_chosen`; no curl: ``the clipboard holds no curl command - copy
one, or pick 2 (a file or folder)``, nothing opened) and the path form
given a file holding a curl (`submit_tree_form`, the cursor's collection
the fallback). The form never reads the clipboard; tests hand it text.
`self.clip` is a `MemClip` in this crate's tests (`SystemClip` is
`cfg(not(test))`), and `set_clip` is pub so kludge-core's sweep swaps it.

Fields: `collection` (a choice over the tab's collections in tree order,
`curl` added when missing; drawn as a window around the chosen one,
labelled `collection (i/n)` when cut; `t` / Left / Right cycle it -
`curl_import_key` handles them itself), `name`, `replace` (toggle).
Focus starts on the name. The **verdict** (`Verdict::{Flow(EntryImported),
Request { collection, created, name, near }, Refused}`) is
`import_curl_matched(.., dry_run = true)` with `profile` = `env_active`
(the tab's HTTP profile: the pin, else the session's), recomputed on
every collection change and drawn in a box under the form
(`Verdict::line`): `flow of cfaas/executeflow - FLOWID=...; 2 headers,
body` (an `is_secret_key` var `********`), `new request in cfaas[ (a
new collection)][ - nearest <path>: <why>]`, or the refusal (the CLI's
flag words said the tab's way, `tab_words`). The start collection: the
first in tree order (only those with a request of the curl's method are
asked) where the dry run is a `Flow`, else the fallback, else `curl`.
The name starts as `Verdict::default_name` (the dry run's entry name -
the first capture - or `METHOD /path`) and follows a new verdict until
typed into (`prefilled` vs the field).

8.9: a flow endpoint's curl (`FLOW_TARGETS`) is a flow whichever
collection is picked - `import_curl_matched` routes it to the one
collection holding its `{{FLOWID}}` request, so the verdict reads `flow
of cfaas/...` with `curl` chosen too.

`Enter` (`submit_curl_import`): a flow - `check_name`, a taken entry
name without replace is ``entry <name> exists in <c> - another name, or
turn on replace``, then `import_curl_matched(.., entry: Some(name))`; a
new request - `name: Some(..)` only when typed (else the default, made
unique), a typed taken name without replace ``request <name> exists in
<c> - another name, or turn on replace``. An error stays in the form:
the hint line says `not saved - why is under the verdict`, the reason in
red in the box (`CurlImport::error`, cleared by the next key). Saved:
`tree.writes` bumped, `refresh_collections`, the generation adopted;
status ``flow <name> saved to Flows of <c> - Enter there opens it
(body; left out Authorization: the request's auth sends the token)``
(`flow_detail`: the vars only when they are not just the name, the
credentials only - it must fit a 48-character FLOWID at 140 columns),
the new flow selected in the Flows block (`select_flow`, 8.9: the
sidebar focused, the block unfolded); a request: `new request <path>` (+ ` (a
new collection)`, `; left out Authorization (your presets and profiles
supply credentials)`), selected and opened in its request tab. Store
calls are the store's sync row reads / writes on the key path. Here:
`CURL_IMPORT_HERE` (`Here: import curl`); the picker's `Here: import`;
the URL bar's / request pane's row `IMPORT_CURL_KEY_HERE`. Glyph guard:
`show_curl_import_sample("picker" | "form" | "close")` -
`http:import-picker`, `http:import-form` (`2` from it),
`http:curl-import-form` (a flow verdict, a secret var masked).

Tests (`curl_import_tests.rs`, the Postman fixture
`tests/fixtures/live-cfaas.postman.json` and the user's two curls, values
made up): `both_live_curls_become_flows_of_their_requests`,
`n_runs_a_flow_with_the_requests_token_and_o_lets_you_edit` (a local
server: the path ends `/executeFlow/<FLOWID>`, the flow's body, the
request's `Bearer {{TOKEN}}`; `o` + an edited header + `s`),
`a_curl_that_matches_nothing_is_a_new_request_and_a_near_miss_says_so`,
`a_taken_flow_name_stays_in_the_form_until_replace`,
`every_way_into_the_form`, `the_verdict_and_the_name_follow_the_collection`;
`curl_import_form::unit_tests`.

## Entries and the safe export (8.1)

Plan `docs/plans/http-export-and-entries.md` (a contract with Pluck: the
flags, exits, stderr lines and JSON names are fixed).

**Entries** (`entries.rs`, KV `http/entries`, key `<collection>\x1f
<name>`): `Entry { v, name, collection, request, vars: BTreeMap, body:
Option, body_kind: Option (BODY_KIND_NAMES: none json text xml form
multipart graphql), headers: BTreeMap, saved_at }`, a hand-written
`Debug` (names, the body's length). `save(kv, e, replace)` checks the
name (`check_name`: 1-80 characters, no `\x1f` / line break), refuses a
`NEVER_HELD` header (`Authorization`, `Cookie`, `Host`,
`Content-Length`: ``an entry never holds ...``) and a taken name in any
case unless `replace` (``entry `x` exists in flows (--replace
overwrites)``); `delete` / `find` (exact, then any case) / `load_for` (by
name) / `load_all`; `no_entry` is the ``no entry `x` in flows (there are:
...)`` line. Every write bumps `entries_generation()`. `move_collection`
(the tree's collection rename, its `request` paths too) and
`drop_collection` (the tree's delete, `import::remove_collection`).
`Entry::applies_to(r, path)`: a `{{K}}` of its vars in the request's URL
or an enabled param's value (`url_vars`, `placeholders`), or `request ==
path`. `apply_to(r)`: the body (`apply_body`: the kind's name to a
`BodyKind` - `text` / `xml` are `Raw`, a form `k=v&...`, multipart
`name=value` / `name=@file` lines) and each header by name in any case
(`set_header`: the first row set and enabled, later ones dropped, else
added). `json(reveal)` / `row(reveal)` mask `is_secret_key` vars,
`is_secret_header` headers and the body's `mask_value` fields.
`profile_vars(kv, profile)` is `active_env_vars_map` over the store
(`shared` under it), for the curl match.

**Applied** through `HttpTab::entry_vars` (a layer of `vars_map_for` over
the profile's, under the request's own `vars:pre-request`) and the live
fields: `apply_entry_live(e)` (`request_of!` -> `apply_to` ->
`fill_from_request!`, the vars minus `cli_var_keys` - `--var` wins).
Headless: `HeadlessReq::entry` -> `open_tab` sets `cli_entry` /
`cli_var_keys`, `load_path` (`pub(crate)`) applies it after
`load_request` through `entry_for(col, req, name)` (``... does not apply to
flows/x (it sets FLOW_ID)`` / `no_entry`), before `apply_edit`;
`ShownRequest::entry` (skipped when `None`); `secret_values` adds the
entry's secret vars. `entries_headless(kv, rt, target)` answers `kludge
http entries`: a request path first (`request_of_path`), then a
collection.

**The curl match** (`import/curl_match.rs`, `import_curl_matched(kv, text,
opts, dry_run) -> Result<CurlDone, CurlError>` in `curl_import.rs`;
`CurlImportOpts` gained `entry` / `profile`): `matches` per request of
the collection (`requests_in_order`): the same method; the URL with `:id`
params filled, resolved over `inherit::vars_for` + the profile's except a
leading `{{VAR}}` (`leading_var`, 8.5: kept, so it absorbs the curl's
origin and leading segments whether or not the profile resolves it - the
host is the environment's); `Url::parse` keeps the origin (scheme, host,
port - default by scheme - lower-cased) of a URL typed out, which must
equal the curl's; segments from the right - literal
equal (counted in `literals`), else `glob` over `pieces` (each var one or
more characters, the shortest first) capturing; query params that are
one `{{VAR}}` capture the curl's value of that name, a literal one must
equal; a var captured twice must agree. `best`: the most `literals`, then
the one whose fully resolved origin is the curl's (`Match::home`); still
tied, the first two (`CurlError::Failed`). No match: `nearest` -> `Near {
path, why }` (`CurlDone::WouldAddRequest::near`, `CurlImported::near`, the
`--entry` refusal's `(nearest <path>: <why>)`): among the method's
requests whose miss is close (`Miss::close`: a segment agrees and every
differing one is a near spelling - `similar`, edit distance <= 2 any case;
so only the host, the count or a query param may differ otherwise), the
most agreeing segments from the right; `why` names the first reason -
`host dev.test is not localhost:8002` / `origin https://h is not http://h`
/ `4 segments, the curl has 6` / `segment 3: runFlwo is not runFlow` (the
saved side first) / `query token: the curl's value differs` (never a
value). Tests: `curls_from_two_environments_match_a_resolved_host_var`,
`the_curls_own_origin_breaks_a_tie`, `near_names_the_closest_request_and_why`. A match ->
`entry_of_match`: vars = the captures (URL order), the body when it is
not `same_body` (JSON-equal or trimmed) as the request's with the vars
substituted (a `text` body that parses as JSON is `json`), the headers
minus `NEVER_HELD`, a `-u` (`Authorization`), any equal (name any case,
value exact after the vars) to the request's effective headers
(`inherit::effective`) and a JSON body's own `Content-Type` - each named
in `dropped`; the name `--entry`, else the first capture (`check_name`),
else `CurlError::Usage` (a dry run: `None`). `CurlDone::{Request,
WouldAddRequest { collection, created_collection }, Entry(EntryImported)}`;
`CurlError::{Usage (exit 2), Failed (exit 1, kludge: prefix), Request (the
pre-8.1 refusals, http import: prefix)}`. `--name` skips the match;
`--entry` with `--name` is a usage error (`checked`).

**The safe export** (`export/safe.rs`): `safe(c, entries, profile_vars)
-> Safe { collection, entries, profile, secrets_omitted }` - the module
doc's table, applied to the collection's, each folder's and each
request's auth (`safe_auth`: a preset at any level is Bearer
`{{P_TOKEN}}`, OAuth 2.0 Bearer `{{KLUDGE_TOKEN}}`), headers
(`is_secret_header`), query / form / multipart rows and `vars:pre-request`
(`is_secret_key` or flagged), a URL's userinfo password, JSON / raw /
GraphQL-variables bodies (`safe_body`: `mask_value`'s hidden strings with
the key they sit under - a `{key, value}` row named by its `key` -
replaced in place through `headless::replace_json_values`; a body that
does not parse by its `"key": "value"` pairs; other text `mask_text`),
and examples (`********`). `only_placeholders` keeps a value that is only
`{{X}}`s (a scheme word allowed). `Safe::vars()` = every `{{NAME}}` in the
copy and its entries plus the defined names; `with_profile_vars()` adds
the profile's the file reads. `applied(r, e)` / `plain_vars(e)`: the
request an entry sends (its non-secret vars substituted). Writers:
`postman::export_with(c, entries)` (`entry_example`: `originalRequest`,
`code` 0, `_kludge`) and `curl_sh::write(safe, now) -> Script` (see its
module doc), and `HttpTab::hurl_export(col, safe, now) -> HurlExport`
(`export/hurl_safe.rs`, `--format hurl`): `export_collection_headless`
swaps the safe copy into its own throwaway tab's `collections[col]`, so
each request's `job_for` is the send's (inheritance, path params,
scripts, checks) over no secret; `hurl::write_blocks(&[Block { title,
job, options }])` is `hurl.rs`'s entry writer with `Writer::safe` set
(credentials written as they are - the safe copy's `{{NAME}}`s -, never a
`kludge_token` / `kludge_password` / `kludge_api_key` / `kludge_secret`
slot; a preset / OAuth that got through reads `{{P_TOKEN}}` /
`{{KLUDGE_TOKEN}}`) and each block's options as `variable: K=V` lines in
its one `[Options]` (after `location: true`; `variable_value` writes a
value bare only when hurl reads it back as the same text - a name-like
word or an integer without a leading zero - else quoted: `007` bare is a
hurl parse error). `kl http hurl` passes no options and keeps `safe`
off: its output is byte for byte as before (`the_golden_file`). Tree
order, WebSocket requests left out; after each request one block per
entry that applies (`applies_to`), the entry applied (`apply_to`), its
`plain_vars` renamed `<VAR>_<slug(entry)>` in the job's texts
(`substitute`: URL, query, headers, form, multipart, body, GraphQL
variables, auth fields) and defined in the block's `[Options]` - hurl 8.1
keeps an `[Options]` variable for every later request of the file
(measured: after `variable: FLOW_ID=1234` the next block's `{{FLOW_ID}}`
was 1234, not the `--variable`), so the entry's own name would leak. A
request's `vars:pre-request` are substituted in place (the curl
script's rule, the same leak). The head: `# Variables: hurl --variable
<name>=<value|...> ... --secret <name>=... file.hurl` over the names the
blocks read from outside (`Written::reads`, first use; captures and a
block's own options excluded), `--secret` for a `secrets_omitted` /
`is_secret_key` name, a known plain value (the collection's, its
folders', the profile's) shell-quoted, `...` for one holding `{{` or a
control character; the writer's warnings as `# warning:` lines (the
export's stderr stays its one line). `vars` = the reads, the captures and
the options' names. Tests:
`entries_tests::the_hurl_export_holds_no_secret_and_runs` (the 8.1
fixture: none of its five secrets, `secrets_omitted`, the entry block's
`[Options] variable:`; with `hurl` on PATH the file runs against `serve`
with the head's own arguments - the entry block sends 1234, the blocks
around it the `--variable`) and
`the_hurl_export_writes_form_multipart_and_graphql_bodies` (a skipped
run prints `skipped the hurl run: no hurl on PATH`),
`export::hurl_safe::tests`; kludge-core
`http_cmd::entries_tests::export_hurl_writes_no_secret_and_never_clobbers`. `export::export_collection_headless(kv, rt, req, name,
CollectionFormat) -> CollectionExport` is the CLI's; the tab's `X` >
Postman goes through `safe_of(col)` (`profile_var_list`: `shared`, then
the active profile, `env` then `http`), and `write_file`'s Postman arm
through `safe` with no entries. Import: `import/postman.rs` turns a
`response` with `_kludge.entry` into an `Imported::entries` entry
(`entry_of`: non-empty vars, body / headers of `originalRequest` that
differ from the request's with the vars substituted, minus `NEVER_HELD`;
`request` = `folder/name`), one per name; `import_into_store` saves them
under the stored collection's name.

**The picker** (`entries_picker.rs`, `n` in the URL bar / request pane,
the `w` picker's slot: `Popup::Entries(Box<EntriesPicker>)`, so it takes
every key, draws last over the tab and holds a tree reload): the saved
request's entries that apply to the live URL (`reload_entries_into`,
again on `poll` when `entries_generation` moved). Keys (`HTTP_ENTRIES_HERE`,
the `Here: entries` section and the `HTTP - entries` help section; the
URL bar's / request pane's rows gained `n entries`): `j k g G`, `Enter`
(`send_once_with_entry`: snapshot `request_of!`, `apply_entry_live`,
`send_request`, put the fields and `dirty` back, `entry_vars` cleared;
`As saved` a plain send), `o` (`fill_with_entry`: vars into
`vars_pre`, body, headers; `dirty`, the strip touched), `d` then `y`
(anything else keeps it), `s` (a `Form` name prompt -> `save_tab_as_entry`:
the tab's request vars, its body when it differs from the saved
request's, its headers that differ, `NEVER_HELD` left out and named on the
status line; a taken name refused in the form), `/` (filter by name or
var; `Enter` keeps, `Esc` clears), `Esc` / `q` close. A tab without a
saved request says `S` saves it first. Tests: `entries::tests`,
`import::curl_match::tests`, `import::curl_import::tests::{a_matching_curl_is_an_entry_with_its_dropped_headers,
dry_runs_refusals_and_the_request_fallback}`, `export::safe::tests`,
`export::curl_sh::tests`, `entries_tests` (the export holds none of the
fixture's secrets, imports back, `sh -n`; the apply order; the picker's
keys and the screen ASCII); kludge-core `http_cmd::entries_tests`,
`server::tests::http_curl_entries_are_saved_and_deleted_through_the_server`,
`completions::tests::http_entry_and_format_complete_the_entries_and_the_formats`,
`cli_out::tests` rows, the glyph guard's `http:entries-picker` /
`http:entries-save-form`; `kludge-ipc`
`a_curl_import_debug_never_shows_a_value`, `the_protocol_is_23`.

## Flows (`flows.rs`, `flows_block.rs`, 8.9)

Plan `docs/plans/kludge-flows-section.md` (a contract with Pluck 3.37.0:
the verbs and JSON names are fixed). Flows are the entries above, given
a section of their own like Providers; storage, format and the apply
rules are the entries'.

**Core** (`flows.rs`): `targets_of(c, e)` - the requests of `e`'s
collection it applies to (`applies_to`, WebSocket left out, tree order);
`flowid_var` / `flowid` (the `FLOWID` / `FLOW_ID` var any case, else the
first; masked by `is_secret_key`); `list(kv, filter) -> Vec<FlowListed>`,
`find`, `targets -> Vec<FlowTarget>`, `show` (the entry's JSON plus
`flowid` / `targets`) for `kludge http flows`. **Adopt**: `candidates` -
per collection with a template (`flow_template_var`: `<word>/{{VAR}}`),
each request whose URL is `flow_literal` (`<word>/<literal>`) with the
same word becomes `Entry { name = id, vars {VAR: id}, request = the
template's path, body / headers = what_a_flow_holds(c, template, r, ..)
}` (the curl import's rule, shared with `entry_of_match`); `State::{New,
Saved (an identical flow is there: only the request goes), Skip(why)}`
(a bad name, a name holding another flow, a name two requests claim
differently). `adopt(kv, dry_run, backup)`: nothing movable or a dry
run returns the list; else `backup()?` first, then per candidate save
(New), read back (`find`), compare (`same_flow`: vars, body, kind,
headers), and only the read-back ones are removed from their
collection row (one `save_row` per collection). `adoptable(kv)` counts.
The backup is the binary's (`install_backup(http_cmd::flows_backup)` in
`main`; `installed_backup()` - none in this crate's tests, so the TUI's
`a` there says `no store backup here`).

**The block** (`flows_block.rs`, `FlowsState` on the tab): drawn by
`render_flows` after `render_providers` through `side_block` (rows: `-
flows  (N)` / `+ flows  (N)`, a row per flow `name  collection` at most a third of the
sidebar, scrolled; with `adoptable` two dim lines `N flows saved as
requests:` / `a moves them into Flows`). Its cursor (`Some(0)` head,
`Some(i + 1)` flow): `tree_key` gives keys to the providers block, then
the Flows block, while either has the cursor; `k` on the tree's first
row enters Flows' last row, `k` on its head the providers' last
(`providers_last_row`), the providers' `j` past its last enters Flows'
head (8.9; it went to the tree), Flows' `j` past its last goes to the
tree. Keys (`help::FLOWS`): `j k g G`, `m` / `Enter` on the head fold,
`Enter` / `l` / `o` on a flow `open_flow` (no target: a status; one:
`apply_flow_on` = `open_request_tab` + `fill_with_entry` +
`say_flow_applied`; several: `Popup::Pick` `PickKind::FlowTarget {col,
flow, reqs}` -> `flow_target_chosen`, `help::FLOW_TARGET_PICKER`), `d`
-> `Prompt::FlowDelete(c, n)` (`y` -> `delete_flow`), `a` ->
`Prompt::FlowsAdopt(n)` (`y` -> `adopt_flows`: `flows::adopt` on a
`kludge-flows-adopt` thread, the result merged by `poll_flows` ->
`adopt_done`: the collections re-read, one status line), `r` / `R`
re-read; `PASS_KEYS` and `Esc` / `Tab` go to the tab. `poll_flows`
re-reads when `entries_generation()` or `collections_generation()`
moved (`load_flows`; first use `ensure_flows`).

**The filter** (8.14; before it `/` on the block was swallowed by
`flows_key`'s catch-all and did nothing, and there is no tab-level `/`
on the tree): the providers' `/`, through `side_block`. `/` on an
unfolded block sets `FlowsState::query` (folded: the status `flows:
folded (m unfolds them)`); while it is `Some` (`flows_typing`, in
`captures_input` / `allows_leader`'s typing set, `here_now` ->
`help::FLOWS_FILTER` = `Here: flows filter`, a paste goes into it) every
key goes to `flows_query_key` (`side_block::query_key`: text,
Backspace, `Enter` keeps it as `filter`, `Esc` clears both) and
`refilter`. `refilter` narrows `shown` (indexes into `flows`) by `hay` =
`name collection flowid` - the id from `flows::flowid_var`, left out
when `is_secret_key` names it, so no secret value is ever matched - and
clamps the cursor; `rows()` / `at()` go through `shown`, so `j k g G`,
`Enter`, `d` act on what is drawn. `load_flows` (every re-read: a store
write, `r`, `poll_flows`) keeps the filter and re-narrows; the providers'
`r` / `refilter` never touch it. `Esc` on the block with a kept filter
clears it (the cursor stays); with none it passes to the tab as before.
`select_flow` (after a curl import) clears a filter that would hide the
new flow. The head reads `- flows  (2 of 5)  /night`.

**The picker on open** (`entries_picker.rs` `on_open`): the tree's
`open_selected` on a request calls `open_flow_picker_on_open` after
`open_request_tab`: with flows that apply, the entries picker opens at
once (title ` flows of <path> - which one? `, `help::FLOWS_ON_OPEN`,
`Here: which flow`): `Enter` / `o` fill the tab with the flow
(`fill_with_entry` + `say_flow_applied`), `As saved` / `Esc` / `q`
close with `as saved: no flow applied`, `s` is inert; the rest as `n`'s.

Tests: `flows::tests` (`the_flow_endpoints`,
`the_list_spans_collections_with_their_targets`,
`a_flow_curl_is_a_flow_through_every_import`,
`an_ambiguous_flow_curl_names_the_candidates_and_saves_nothing`,
`adopt_moves_skips_a_conflict_and_runs_once`), `flows_block::tests`
(`opening_executeflow_from_the_tree_opens_the_flow_picker`,
`a_request_without_flows_opens_without_the_picker`,
`enter_on_a_flow_with_two_targets_asks_which`,
`after_an_import_the_new_flow_is_selected`,
`the_block_moves_deletes_and_offers_the_move`,
`slash_filters_the_flow_rows_and_survives_a_re_read`,
`both_blocks_draw_heads_and_rows_with_the_same_structure`),
`side_block::tests`; kludge-core
`http_cmd::flows_tests` (the CLI: two collections, targets / show /
delete, a flow curl never a request, the ambiguous collection, adopt's
dry run byte-identical, the real run with a real backup and a second
run, a conflict skipped, `http entries` still answering),
`completions::tests::http_entry_and_format_complete_the_entries_and_the_formats`
(`flows`), the glyph guard's `http:flows-list`, `http:flows-delete`,
`http:flows-adopt`, `http:flows-target`, `http:flows-on-open`,
`http:flows-filter`;
`kludge-ipc` `the_protocol_is_26`.
