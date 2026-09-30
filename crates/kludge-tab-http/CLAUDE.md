# kludge-tab-http — Bruno-style HTTP client

Addon tab (`tab-http` feature, default-on). Three-pane layout
inspired by Bruno: left collection sidebar, top method+URL+send
bar, tabbed middle pane for request fields, response pane
underneath.

## Persisted state

- `http/collections` — one row per collection (key = name): its
  requests (flat, each naming its `folder`: `""` = root, `a/b` nested),
  `folders` (every folder path, in display order), `vars`, and
  `linked_path` for a linked Bruno folder (each request then carries
  `source_path` + `source_hash`). `normalize()` (on load) lists every
  folder a request names. Every write bumps
  `import::collections_generation()`; another session's tab re-reads the
  rows off-thread (`drain_tree` / `adopt_collections`, refs re-pointed by
  name, a load older than the tab's own last write dropped).
- `http/history` — append-only request history (capped at 1024).
- Environments are **not** the tab's any more: they are the shared
  profiles in `kludge_storage::EnvStore` (`env/profiles`), also edited
  by the Settings tab. The old `http/envs` rows were moved into the
  profiles' `http` part once by `EnvStore::migrate_http_envs` and are
  deleted on the next start (`remove_legacy_http_envs`); `http/meta`'s
  `active_env` is no longer written or read (the active profile is per
  session).

All are KV-only — no vector embeddings. Slots themselves are
in-memory; their backing collection request (referenced via
`SidebarRef`) is what survives across restarts.

## Collections tree (`tree.rs`)

Rows (`SidebarRow::{Collection, Folder, Request}`, `tree_rows`): a
collection, then its folders (children first, `folders` order) and
requests; folder folds are per session (`tree.collapsed`, by name).
`tree_key` runs before the tab's single-letter globals in the
Collections view:

| Key | Does |
| --- | --- |
| `j/k g/G` | move |
| `Enter` / `l` | collection / folder: fold; request: load (`o`: new slot) |
| `a` | save the working request as a new one in the cursor's folder (footer prompt) |
| `n` / `N` | new request / folder in the cursor's folder (form) |
| `c` | clone the request (form, `<name> copy`) |
| `r` | rename collection / folder / request (form) |
| `m` | move the request to another folder or collection (picker) |
| `d` | delete collection / folder / request (footer `y/n`) |
| `J` / `K` | swap the request (or folder) with its next / previous sibling |
| `y` / `p` | yank the request into an in-tab slot / paste it at the cursor |
| `I` | import (form: path, link y/n) |
| `X` | export the collection to a new Bruno folder |
| `R` | re-read a linked collection |
| `v` | the collection's vars grid (below) |
| `H` / `L` | Collections / Profiles |

Shadowed in the Collections view only: global `y` (URL yank chord; `Y`
still works), `I` (curl from clipboard) and `v` (new profile). `E` stays
"focus Profiles" everywhere, which is why export is `X`. Names are asked
in `kludge_tab_api::Form`; a refused name keeps the form open with the
reason. Open requests are `SidebarRef` indexes, so every op captures
them by name first (`capture_refs` / `restore_refs`) and a clone, move,
delete, re-sort or refresh never leaves a slot pointing at the wrong
request.

**Import** (`import/`: `bruno.rs`, `postman.rs`, `openapi.rs`, pure
parsers into `Collection`): `import::read(path)` detects the format (a
dir with `bruno.json`; JSON with `info.schema`; `openapi:` / an
`"openapi"` key), `import_into_store(kv, path, link)` writes the row
(name made unique: `name (2)`) and merges Bruno environments into the
same-named profiles' `http` part (`merge_envs`: missing keys added,
existing ones kept and counted - never overwritten). Both `I` (on a
`kludge-http-tree` thread) and `kludge http import` use it. `.bru`: see
`import/bruno.rs`'s table; unknown blocks go to the request's `notes`.
Bruno scripts land in pre / post script as JavaScript (run by `node`
like any kludge script; the `bru` / `req` API is not emulated).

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

**Collection vars** (`coll_vars.rs`): no Vars sub-tab any more. On a
collection row (or after `v` anywhere in it) the lower sidebar shows the
collection's vars in `ProfileGrid::single` (`[vars]`, one section): `v`
focuses, the grid's keys edit, `w` saves (a disabled var keeps its flag),
`r` reverts, `h` / `Esc` back.

## Slot model

Up to N request "slots" open at once (tab-bar across the top).
Each slot is a full `RequestSlot` snapshot (URL, method, headers,
body, response, cursors). The live working copy sits on `HttpTab`
itself; switching slots calls `save_active_into_slot` then
`load_from_slot`.

The 35-field sync is macro-driven (`with_http_slot_fields!`) so
adding a per-slot field is a single line — save and load can't
drift. Each entry is tagged `copy` / `take` / `opt` to pick the
move semantic.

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

| Key       | Action (in WS response pane)                    |
| --------- | ----------------------------------------------- |
| `i`       | Enter the input bar (only while session `open`) |
| `Enter`   | Send the typed line as a Text frame             |
| `Esc`     | Leave input mode                                |
| `x`       | Close the socket + dismiss the WS pane          |

`captures_input` returns true while the input bar is active so
global keys don't eat keystrokes. The session lives at the tab
level (not inside a slot): hitting Send while a WS is open closes
the current one and starts a new one against whatever URL is
typed.

Out of v2 scope: binary frame composition, ping/pong UI,
per-message-deflate negotiation, reconnect-on-drop.

## Variables / profiles

`{{var}}` interpolation runs over URL, headers, params, body
(all variants including GraphQL query + variables), auth fields,
and cookies. Resolution (`merged_vars_map` over `active_env_vars_map`),
lowest first so later wins: collection vars, the `shared` profile's
`env` then `http` part (when it exists and isn't the active one), the
active profile's `env` then `http` part — so `http` beats `env` and the
active profile beats `shared`. `resolve_vars(text)` is the same map,
public for tests. `{{var}}` hover hint in the footer shows the resolved
value while editing — `********` for a secret (in either part).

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
`http_override` pins it: `Enter` in the Profiles list pins (`*`), `p`
posts `SetProfile` (the app one, `@`), `=` un-pins. Per session tab
state, not persisted. `Tab::profile_note` gives the shell ` http:<name>`
for the tab bar while they differ; the sidebar title says `Profiles
(http: follows app)` / `(http: qa)` (shortened to fit).

**The sidebar's Profiles view** (`profiles.rs`). The sidebar has two
views, `SideView::{Collections, Profiles}`, named in its border title
(`Collections | Profiles (http: ...)`, the open one highlighted); `H` / `L` in the
sidebar switch (the sidebar had no `H`/`L`; `[`/`]` stay pane cycling,
`Tab` stays the shell's), and `E` from any pane calls `focus_profiles`
(sidebar focus, Profiles view, list focus, cursor on the active
profile). The view is a list (`prof_cursor` into `envs`; `*` = this
session's; `Nh Me` var counts; at most a third of the height) above the
shared `kludge_tab_api::ProfileGrid` for the profile under the cursor
(`prof_grid`), both inside the sidebar (25% of the width). `ProfFocus::
{List, Grid}` says which has the keys: `profiles_key` runs before the
tab's single-letter globals whenever the sidebar shows Profiles (the
grid binds `S`, `I`, `E`, `y`, `p`, `v`...), and returns `false` for
keys it doesn't own so `[`/`]`, `s`, `x`, ... still work. List:
`j/k g/G` (refused while the grid is dirty), `Enter` pins the HTTP
profile, `p` posts `SetProfile`, `=` follows the app again, `l`/`Right`
-> grid, `n` new (the grid's form). Grid:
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
keeps the ctx it was built with), `KLUDGE_CTX` set after it.

Tests: `import::tests` (plan tests 1-2: the Bruno fixture's tree,
bodies, headers and profile vars; a linked re-import updating one
request and keeping history; Postman / OpenAPI counts and methods;
import -> export -> import equal; the `#[ignore]` release probe),
`tree::tests` (plan test 3 tree ops + persistence + refs; `I` in the
background and a second session following; plan test 8 `R` and the
watcher; the collection-vars grid; a sidebar sample), fixtures in
`tests/fixtures/`. `enter_pins_the_http_profile_p_sets_the_app_one_and_
equals_relinks`, `keys_resolve_http_then_env_then_shared`,
`profile_vars_come_from_the_store_and_secrets_stay_masked`,
`the_sidebar_profiles_view_sets_edits_and_saves`,
`e_from_anywhere_focuses_the_profiles_view`,
`raw_mode_round_trips_both_parts`, `the_profiles_sidebar_sample`
(`HTTP_DUMP=1` prints a 12-row sample), `scripts_get_the_session_child_
env` (skips without `python3`); the glyph guard's `http:sidebar-profiles`
/ `http:profile-add-form` / `http:sidebar-profiles-http-differs` /
`http:sidebar-collections-ops` / `http:import-form` / `http:move-picker`
in `kludge-core`.

## Pre / post scripts

`Scripts` request tab carries optional JS / Python snippets the
runner pipes the working state into; output is parsed for
`mut:env:NAME=value` / `mut:body=...` directives that mutate
either the env vars or the working request before / after send.
Logs surface in the `Logs` response tab.

## Auth

`Auth` request tab supports `None` / `Bearer` / `Basic` /
`ApiKey` (header or query) / `OAuth2` (client credentials,
authorization code, password, refresh_token). OAuth tokens
persist on the auth struct so subsequent sends in the same slot
reuse them.
