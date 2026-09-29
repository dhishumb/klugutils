# kludge-tab-http — Bruno-style HTTP client

Addon tab (`tab-http` feature, default-on). Three-pane layout
inspired by Bruno: left collection sidebar, top method+URL+send
bar, tabbed middle pane for request fields, response pane
underneath.

## Persisted state

- `http/collections` — collection tree (rooted requests).
- `http/history` — append-only request history (capped at 1024).
- Environments are **not** the tab's any more: they are the shared
  environment profiles in `kludge_storage::EnvStore` (`env/profiles`),
  also edited by the Settings tab. The old `http/envs` rows were moved
  there once by `EnvStore::migrate_http_envs`; `http/meta`'s
  `active_env` is no longer written or read (the active profile is per
  session).

All are KV-only — no vector embeddings. Slots themselves are
in-memory; their backing collection request (referenced via
`SidebarRef`) is what survives across restarts.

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

## Variables / envs

`{{var}}` interpolation runs over URL, headers, params, body
(all variants including GraphQL query + variables), auth fields,
and cookies. Resolution (`merged_vars_map`): collection vars, then the
`shared` profile (when it exists and isn't the active one), then the
session's active profile — later wins. `resolve_vars(text)` is the
same map, public for tests. `{{var}}` hover hint in the footer shows
the resolved value while editing — `********` for a secret.

Profiles come from `EnvStore`: `envs: Vec<Env>` is every profile (the
working copy; vars as `KvPair { secret }` so the Vars sub-tab reuses
the generic key/value editor), `env_active` is this session's name,
given by the shell through `Tab::env_changed` (at session start and
after `TabAction::SetEnv`). Loads run on a `kludge-http-env` thread
(`refresh_envs`) and merge in `poll` (`merge_envs`); nothing loads
before the first `env_changed`, and since `poll` runs only for the tab
in front, a session that never opens HTTP never reads the profiles. A
load older than the tab's last write (`env_writes`) or one landing
while a Vars cell is being edited is dropped and asked for again; a
moved `env_generation()` asks for one. Writes (`save_env`: vars edits,
script `mut:env` updates; `save_env_cookies`: the jar, no history) go
through the store synchronously on the key path, like the tab's other
KV writes.

`E` opens the environment picker (an `overlay::clear` popup: name, var
and secret counts, `*` on the active one; `j/k`, `Enter` posts
`TabAction::SetEnv`, `Esc`/`q`/`E` closes; captures input while open).
`v` creates a profile (name checked with `is_valid_profile_name`) and
posts `SetEnv` for it. In the Vars sub-tab a secret value draws as
`********` (one `*` per char while its value is edited); `Space` on an
env var says profile vars are always on (profiles have no disabled
flag). The env name is never a value, so the chat context and history
record it as before.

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
