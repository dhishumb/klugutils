# HTTP tab

A Bruno-style HTTP client. Collections, requests, environments, and
pre/post scripts persist in a sled database under `~/.kludge/db`.

## Layout

```
┌──────────────┬───────────────────────────────────────────┐
│ Collections  │ GET ▾  https://api.example.com/users   ⏎ │
│              ├───────────────────────────────────────────┤
│ ▾ users      │ [Params] [Headers] [Body] [Auth]          │
│   ● list     │         [Vars] [Scripts]                  │
│   ▸ create   │                                           │
│ ▸ orders     │   on  key                  value          │
│              │  [x]  limit                50             │
│              ├───────────────────────────────────────────┤
│              │ 200 OK · 142ms · 4.1 KB                   │
│              │ [Body] [Headers] [Cookies] [Logs]         │
│              │ {                                         │
│ env: dev 1/3 │   "users": [...]                          │
└──────────────┴───────────────────────────────────────────┘
   sidebar (25%)        request + response (Fill)
```

Four focusable panes: **Sidebar · URL · Request · Response**. The active
pane gets a magenta border. Method/URL fields highlight inverse when
focused.

## Pane focus

| Key  | Action                                            |
| ---- | ------------------------------------------------- |
| `]`  | Cycle focus forward (sidebar → URL → req → resp) |
| `[`  | Cycle focus backward                              |

`Tab` is reserved for app-level tab cycling, so the HTTP tab uses
`]`/`[` instead.

## Sidebar — collections + requests

The sidebar renders collections as headers with their requests indented
underneath. The currently-loaded request is marked `●`; an unsaved-edits
indicator `[+]` appears when you've changed any field.

| Key             | Action                                       |
| --------------- | -------------------------------------------- |
| `j` / `k`       | Cursor up / down (over flattened tree)       |
| `g` / `G`       | Top / bottom                                 |
| `Enter` / `l` / `o` | Collection: expand / collapse · Request: load |
| `a`             | New request inside the cursor's collection   |
| `A` (any pane)  | New collection                               |
| `r`             | Rename the cursor entry                      |
| `dd`            | Delete the cursor entry (with `y/n` confirm) |
| `S` (any pane)  | Save the currently-loaded request            |

`a` requires a collection to exist first — press `A` to create one.

## URL bar

| Key             | Action                                                 |
| --------------- | ------------------------------------------------------ |
| `h` / `←`       | Focus method                                           |
| `l` / `→`       | Focus URL field                                        |
| `Space` / `m`   | Cycle method forward                                   |
| `M`             | Cycle method back                                      |
| `e` / `Enter`   | Edit URL (`Esc` or `Enter` to stop)                    |
| `s` (any pane)  | Send the request                                       |

Methods: GET, POST, PUT, PATCH, DELETE, HEAD, OPTIONS.

## Request pane

The request body has six sub-tabs: **Params · Headers · Body · Auth · Vars
· Scripts**.

| Key   | Action                          |
| ----- | ------------------------------- |
| `H`   | Previous sub-tab                |
| `L`   | Next sub-tab                    |

(Capital — lowercase `h`/`l` is reserved for column nav inside KV
tables.)

### Params, Headers, Vars (KV tables)

Each row is `[on] key value`, where `[on]` is the enabled toggle.
Disabled rows are skipped on send.

| Key          | Action                                                  |
| ------------ | ------------------------------------------------------- |
| `j` / `k`    | Move cursor between rows                                |
| `g` / `G`    | Top / bottom                                            |
| `Space`      | Toggle the cursor row's enabled flag                    |
| `a`          | Add a new row (drops you into editing the key)          |
| `dd`         | Delete the cursor row                                   |
| `e` / `Enter` | Edit the cursor row (key field first)                  |
| `Tab`        | (while editing) swap key ↔ value                        |
| `Esc` / `Enter` | (while editing) commit and stop                      |

Vars edits the **active environment's** vars and persist immediately.
Headers / Params persist only when you press `S` to save the request.

### Body

The Body sub-tab carries a **kind selector** at the top — `t` cycles
forward (`T` cycles back) through:

| Kind   | What it does                                                                           |
| ------ | -------------------------------------------------------------------------------------- |
| None   | No body is sent. No `Content-Type` is auto-added.                                     |
| Raw    | Free-form text body. Press `c` to edit the `Content-Type`; `e`/`Enter` edits the body. |
| JSON   | Same multi-line editor as Raw; `Content-Type: application/json` is auto-set.          |
| Form   | KV table (same UX as Headers / Params). Sent as `application/x-www-form-urlencoded`.  |

| Key (Body sub-tab)       | Action                                          |
| ------------------------ | ----------------------------------------------- |
| `t` / `T`                | Cycle kind forward / back                       |
| (Raw) `c`                | Edit Content-Type                               |
| (Raw / JSON) `e` / `Enter` | Start editing the body                        |
| (editing body) `Enter`   | Insert a newline                                |
| (editing) `Esc`          | Stop editing                                    |
| (Form) `a` / `dd` / `Space` / `e` / `Enter` / `j` / `k` | Same KV editor as Headers/Params |

If you set `Content-Type` explicitly under Headers, that wins — kludge
won't overwrite it with the kind-default.

### Auth

The Auth sub-tab carries the same kind-selector pattern. `t` cycles
forward (`T` cycles back) through:

| Kind     | What it does                                                                       |
| -------- | ---------------------------------------------------------------------------------- |
| None     | No auth header / param.                                                            |
| Bearer   | Adds `Authorization: Bearer <token>`.                                              |
| Basic    | Adds `Authorization: Basic <base64(user:pass)>`.                                   |
| API key  | Adds `<name>: <value>` either as a header or query param (toggle in-place).        |

Every value runs through env-var substitution — `{{api_token}}` works
in the bearer field just like it does in the URL.

| Key (Auth sub-tab)       | Action                                              |
| ------------------------ | --------------------------------------------------- |
| `t` / `T`                | Cycle kind forward / back                           |
| `j` / `k`                | Move between fields                                 |
| `e` / `Enter`            | Edit the focused field                              |
| `Esc` / `Enter` (in edit) | Stop editing                                       |
| (API key) `Space`        | Toggle Header ↔ Query for the API key placement     |

User-set `Authorization` headers under the Headers sub-tab override
auth-generated ones (auth runs first, then user headers, last-wins).

### Scripts

Two stacked blocks: **pre-request** (top) and **post-response** (bottom).
Each block has a language tag (`[js]` / `[python]`).

| Key            | Action                                              |
| -------------- | --------------------------------------------------- |
| `j` / `k`      | Switch focus between pre and post                   |
| `e` / `Enter`  | Edit the focused script                             |
| `t`            | Toggle language for the focused script (js/python)  |

When you press `s` (send), the worker:

1. Runs the pre-script (if any) with `KLUDGE_CTX` env var holding a
   JSON blob: `{ phase: "pre", request, env }`.
2. Optionally applies mutations from the script's stdout (see below).
3. Substitutes `{{name}}` env vars in URL/headers/params/body.
4. Sends via `reqwest`.
5. Runs the post-script with the response added to the context.
6. Optionally applies post mutations.

To run a script kludge needs the matching binary on `$PATH`:
- JS: `node`
- Python: `python3`

### Script mutation contract

Anything your script writes to **stdout** that parses as JSON (the
whole stdout, or the last non-empty line) is treated as a mutation:

```json
{
  "set_vars":    { "k": "v" },
  "set_headers": { "Authorization": "Bearer ..." },
  "set_url":     "https://...",
  "set_method":  "POST",
  "set_body":    "..."
}
```

| Mutation       | When it applies   | Effect                                            |
| -------------- | ----------------- | ------------------------------------------------- |
| `set_vars`     | pre or post       | merges into the active env, persisted to sled     |
| `set_headers`  | pre               | merges into the in-flight request headers         |
| `set_url`      | pre               | replaces the URL                                  |
| `set_method`   | pre               | replaces the method                               |
| `set_body`     | pre               | replaces the body                                 |

Stdout / stderr appear under the response **Logs** sub-tab so you can
debug.

Example post-script (Python) that captures an auth token from a login
response and stashes it in env:

```python
import json, os
ctx = json.loads(os.environ["KLUDGE_CTX"])
token = ctx["response"]["json"]["access_token"]
print(json.dumps({"set_vars": {"token": token}}))
```

## Sending

| Key (any pane) | Action                          |
| -------------- | ------------------------------- |
| `s`            | Send                            |

While in-flight the response status line shows a `⋯ sending` chip.
When the response lands you get a colored badge with status code,
elapsed ms, and size.

## Response pane

Four sub-tabs: **Body · Headers · Cookies · Logs**.

| Key                  | Action                          |
| -------------------- | ------------------------------- |
| `h` / `l` / `H` / `L` | Cycle sub-tab forward/back     |

- **Body** — JSON gets pretty-printed when `Content-Type: …json`. Larger
  responses (>256 KB) truncate with a footer note.
- **Headers** — flat `name: value` list.
- **Cookies** — placeholder for now.
- **Logs** — pre/post script stdout & stderr with exit codes.

## Environments

The sidebar footer shows the current active env (`env: dev 1/3`).

| Key (any pane) | Action                              |
| -------------- | ----------------------------------- |
| `v`            | Create a new env (prompt for name)  |
| `E`            | Cycle the active env forward        |

### Variables

Edit them under the **Vars** request sub-tab. The KV editor is the same
as Headers / Params: `j/k` to move, `a` to add, `Space` to toggle, `e`
or `Enter` to edit a row, `Tab` while editing to swap key↔value, `dd`
to delete. Variable edits **persist immediately** to the `http/envs`
sled tree on every commit — no `S` save needed for env edits.

Once defined, a variable substitutes anywhere `{{name}}` appears at
send time:

- the URL
- query params (key and value)
- request headers (key and value)
- request body — Raw, JSON, and the Form sub-tab's KV pairs
- the `Auth` sub-tab — Bearer token, Basic username / password, API
  key name / value

So you can write things like:

```
URL:           https://{{host}}/api/v1/orders
Authorization: Bearer {{token}}        (Auth → Bearer)
Body (JSON):   { "user": "{{user_id}}", "ts": "{{now}}" }
```

…and switch entire deploys with one `E`.

The active env name is persisted across runs in the `http/meta` sled
tree, so kludge re-opens on the env you were last using.

## Saving / persistence

| Key | Effect                                                      |
| --- | ----------------------------------------------------------- |
| `S` | Save the currently-loaded request (method, URL, headers, params, body, scripts) to its collection |

Sled trees used:

| Tree              | Holds                                              |
| ----------------- | -------------------------------------------------- |
| `http/collections` | Per collection: `{ name, requests: [...] }`        |
| `http/envs`        | Per env: `{ name, vars: [{key, value, enabled}] }` |
| `http/meta`        | `active_env`                                       |

Old per-request entries from earlier kludge versions are migrated into a
synthetic `default` collection on first read.

## Help overlay

`?` from anywhere in the HTTP tab brings up a sectioned reference of
every HTTP-tab keybinding. Mode-aware: editing / prompt / KV-edit each
get their own subset.
