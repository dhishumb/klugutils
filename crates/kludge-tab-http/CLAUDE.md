# kludge-tab-http — Bruno-style HTTP client

Addon tab (`tab-http` feature, default-on). Three-pane layout
inspired by Bruno: left collection sidebar, top method+URL+send
bar, tabbed middle pane for request fields, response pane
underneath.

## Persisted state

- `http/collections` — collection tree (rooted requests).
- `http/envs` — environment variable sets.
- `http/meta` — last-active env id + small misc.
- `http/history` — append-only request history (capped at 1024).

All four are KV-only — no vector embeddings. Slots themselves are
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
and cookies. Order: collection-level vars merge over env vars,
which merge over headers (in the order written). `{{var}}` hover
hint in the footer shows the resolved value while editing.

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
