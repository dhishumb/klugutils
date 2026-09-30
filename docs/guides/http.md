# HTTP tab

A Bruno-style HTTP client. Collections, requests and pre/post scripts
persist in the LanceDB store under `~/.kludge/lance/` (KV tables
`http/collections`, `http/history`). `{{KEY}}` comes from kludge's
shared **profiles** (`env/profiles`, edited in the sidebar's Profiles
view and in the Settings tab) — see [profiles.md](profiles.md).

## Layout

```
┌ Collections | Profiles ─┬────────────────────────────────┐
│              │ GET v  https://api.example.com/users   ⏎ │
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
│ profile: dev │   "users": [...]                          │
└──────────────┴───────────────────────────────────────────┘
   sidebar (25%)        request + response (Fill)
```

The sidebar has two views across its top, **Collections | Profiles**:
`H` / `L` in the sidebar switch them, and `E` from any pane jumps to
Profiles (see [Profiles](#profiles) below).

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

## Cursor editing in text fields

Every editable text field (URL, body, auth, KV cells, scripts) supports
cursor-based editing:

| Key                  | Action                                  |
| -------------------- | --------------------------------------- |
| `Left` / `Right`     | Move cursor by character                |
| `Home` / `End`       | Jump to start / end                     |
| `Backspace`          | Delete the char before the cursor       |
| `Delete`             | Delete the char at the cursor           |
| `Tab` (in KV cells)  | Swap key ↔ value (cursor moves to end)  |

The URL bar shows the cursor as an inverse-style block at its actual
position; mid-string insert / delete works as you'd expect.

## Sidebar — collections + requests

The sidebar renders collections as headers with their requests indented
underneath. The currently-loaded request is marked `*`; an unsaved-edits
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

The request body has seven sub-tabs: **Params · Headers · Body · Auth ·
Vars · Scripts · Settings**.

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

Headers / Params persist only when you press `S` to save the request.

The Vars sub-tab edits the current request's **collection** vars
(per collection), persisted immediately on commit — no `S` save
needed. They are the base at send time; the active profile's vars
override them on conflicts. Profiles themselves are edited in the
sidebar's Profiles view (they used to be a Vars scope before v3.11).

### Recursive variable substitution

`{{name}}` references can reference other vars. kludge re-substitutes
up to 8 passes:

```
host = api.example.com
url  = https://{{host}}/v1
auth = Bearer {{token}}
```

…then `{{url}}/users` resolves to `https://api.example.com/v1/users`.
Cycles cap at 8 passes and bail out — no infinite recursion.

### Body

The Body sub-tab carries a **kind selector** at the top — `t` cycles
forward (`T` cycles back) through:

| Kind   | What it does                                                                           |
| ------ | -------------------------------------------------------------------------------------- |
| None   | No body is sent. No `Content-Type` is auto-added.                                     |
| Raw    | Free-form text body. Press `c` to edit the `Content-Type`; `e`/`Enter` edits the body. |
| JSON   | Same multi-line editor as Raw; `Content-Type: application/json` is auto-set.          |
| Form   | KV table (same UX as Headers / Params). Sent as `application/x-www-form-urlencoded`.  |
| Multipart | Multi-part form-data. Each part is text or a file path. Boundary auto-set by reqwest.  |
| GraphQL | Split-pane query + variables JSON. Send auto-forces POST + `application/json` and wraps as `{"query":..., "variables":...}`. |

| Key (Body sub-tab)       | Action                                          |
| ------------------------ | ----------------------------------------------- |
| `t` / `T`                | Cycle kind forward / back                       |
| (Raw) `c`                | Edit Content-Type                               |
| (Raw / JSON) `e` / `Enter` | Start editing the body                        |
| (editing body) `Enter`   | Insert a newline                                |
| (editing) `Esc`          | Stop editing                                    |
| (Form) `a` / `dd` / `Space` / `e` / `Enter` / `j` / `k` | Same KV editor as Headers/Params |
| (Multipart) `a` / `dd` / `Space` / `e` / `Enter` / `j` / `k` | Add / delete / toggle / edit a part |
| (Multipart) `f` | Toggle the cursor row between text and file part |
| (Multipart) `c` | Edit the cursor row's `Content-Type` (file parts) |
| (Multipart-edit) `Tab` | Cycle Name → Value → Content-Type within the row |
| (GraphQL) `q` / `Enter` | Edit the query                                 |
| (GraphQL) `v`            | Edit the variables JSON                         |

#### GraphQL

Picking GraphQL splits the body pane vertically — top 2/3 is the
query, bottom 1/3 is the variables JSON. `q` (or `Enter`) edits
the query; `v` edits variables. On send, kludge overrides the
method to POST (regardless of what the picker is showing), sets
`Content-Type: application/json` (unless you've overridden it
under Headers), and POSTs the wrapped payload:

```json
{ "query": "<your query>", "variables": <parsed variables> }
```

Blank variables sends `{}`. If the variables field isn't valid
JSON the send fails before fires with a clear error in the
status line — you don't get a mysterious 4xx from the server.

`{{var}}` interpolation runs over both the query and variables
strings, so collection / env vars can drive parameterised
queries.

The method-picker selection is preserved — flipping body kind
back to JSON / Raw keeps your original method.

Out of scope for v2: introspection / autocomplete, persisted
queries (`apq`), GraphQL-over-WS subscriptions.

For file parts, set the row's value to the path to upload. The file
is read at send time; if the file is missing or unreadable, the send
fails with a clear error in the status line. `Content-Type` is
auto-guessed from the path extension when blank (png, jpeg, json, …
fall back to `application/octet-stream`).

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
| OAuth 2.0 | Fetches an `access_token` via Client Credentials / Password / Authorization Code, then attaches `Authorization: Bearer <token>`. |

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

#### OAuth 2.0

Three grants are supported. Set the **Grant** field with `Space`, then
fill in the per-grant fields and press `f` to fetch tokens. After a
successful fetch the `access_token` (and `refresh_token` when the
server returns one) appears under the read-only fields and is
attached to outgoing requests as `Authorization: Bearer <token>`.

| Grant               | Required fields                                                  |
| ------------------- | ---------------------------------------------------------------- |
| Client credentials  | Token URL, Client ID, Client secret, Scope                       |
| Password            | Token URL, Client ID, Client secret, Username, Password, Scope   |
| Authorization code  | Auth URL, Token URL, Client ID, Client secret, Redirect URI, Scope, PKCE, Auth code |

For Authorization Code, the flow is paste-back:

1. Press `g` on the cursor row (when not on the `Grant` row) — kludge
   builds the full auth URL with `state`, scope, and (if PKCE is on) a
   freshly generated `code_challenge`, copies it to the clipboard,
   and shows it in the status line.
2. Paste it into your browser, complete the login, and copy the
   browser's redirect URL (or just the `code` query parameter).
3. Paste it into the **Auth code** field. kludge accepts either the
   bare code or the full redirect URL — it'll pull the `code` param
   out automatically.
4. Press `f` — kludge POSTs to the Token URL with `grant_type=
   authorization_code`, sending `code_verifier` automatically when
   PKCE is enabled.

| Key (Auth → OAuth 2.0) | Action                                                  |
| ---------------------- | ------------------------------------------------------- |
| `Space` (on Grant)     | Cycle Client credentials / Password / Authorization code |
| `Space` (on PKCE)      | Toggle PKCE on / off                                    |
| `e` / `Enter`          | Edit the cursor field                                   |
| `f`                    | Fetch token (any grant)                                 |
| `g`                    | Generate auth URL → clipboard (Authorization code)     |
| `o`                    | Clear stored access / refresh tokens                    |

Stored tokens are saved with the request (LanceDB `http/collections`
table) and apply on subsequent kludge runs. Press `o` to clear them when
they expire or when you want a fresh fetch. Vars substitution applies
to every OAuth field, so `client_id = {{prod_client_id}}` and similar
work as expected.

The token fetch uses HTTP Basic auth for `client_id`/`client_secret`
when both are set (RFC 6749 §2.3.1) in addition to including them in
the form body — most OAuth servers accept either.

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

### Settings

Per-request knobs that aren't a header or body:

| Setting             | Default | Notes                                       |
| ------------------- | ------- | ------------------------------------------- |
| Timeout (ms)        | 30000   | `0` disables the timeout entirely           |
| Follow redirects    | true    | When false, `3xx` responses surface as-is   |
| Max redirects       | 10      | Only used when "Follow redirects" is true   |

| Key             | Action                                          |
| --------------- | ----------------------------------------------- |
| `j` / `k`       | Move between rows                               |
| `Space` (row 1) | Toggle "Follow redirects" on / off              |
| `e` / `Enter`   | Edit the cursor row's number (digits / `Esc`)   |

These persist with `S` along with the rest of the request.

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
| `set_vars`     | pre or post       | merges into the active env, persisted to LanceDB  |
| `set_headers`  | pre               | merges into the in-flight request headers         |
| `set_url`      | pre               | replaces the URL                                  |
| `set_method`   | pre               | replaces the method                               |
| `set_body`     | pre               | replaces the body                                 |

Stdout / stderr appear under the response **Logs** sub-tab so you can
debug.

Example post-script (Python) that captures an auth token from a login
response and stashes it in the active profile:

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

While in-flight the response status line shows a `... sending` chip.
When the response lands you get a colored badge with status code,
elapsed ms, and size.

## WebSocket

Pick **`WS`** from the method picker (cycle past the standard
verbs with `Space` / `m`). On `s`, kludge upgrades to a
WebSocket via `tokio-tungstenite` (rustls). The normal response
pane is replaced with a streaming transcript:

- `> sent` — outbound text frames you typed.
- `< received` — inbound text frames from the server (binary
  frames render as `<binary N bytes>`).
- `- system` — connect / open / close / error status changes.

| Key (response pane in WS mode) | Action                          |
| ------------------------------ | ------------------------------- |
| `i`                            | Enter the input bar (only while session is `open`) |
| `Enter` (in input)             | Send the typed line as a Text frame |
| `Esc` (in input)               | Leave input mode                |
| `Backspace` (in input)         | Delete one char                 |
| `x` / `Esc` (out of input)     | Close the socket + dismiss the WS pane |

Single session per tab — hitting `s` again with `WS` selected
closes the current connection and opens a new one against
whatever URL is in the URL bar.

Out of scope for v2: binary frame composition, ping / pong UI,
per-message-deflate negotiation, auto-reconnect on drop.

## Response pane

Four sub-tabs: **Body · Headers · Cookies · Logs**.

| Key                  | Action                          |
| -------------------- | ------------------------------- |
| `h` / `l` / `H` / `L` | Cycle sub-tab forward/back     |

- **Body** — JSON gets pretty-printed when `Content-Type: …json`. Larger
  responses (>256 KB) truncate with a footer note.
- **Headers** — flat `name: value` list.
- **Cookies** — the active env's cookie jar grouped by domain. Each
  entry shows `name = value`, expiry-relative-to-now (`exp in 2h` /
  `(session)` / `(expired)`), and `secure` / `httponly` flags.
  Already-expired cookies render crossed-out so you can see them
  before the next send drops them.
- **Logs** — pre/post script stdout & stderr with exit codes.

### Cookie jar

`Set-Cookie` response headers are parsed and stashed on the active
profile. On every send, kludge picks the matching cookies (exact-or-suffix
domain match, expiry-aware) and injects them as a single `Cookie:`
header — unless you set one explicitly under Headers, in which case
yours wins. The jar lives in the profile's row alongside its vars, so
it survives restarts.

## Profiles

The sidebar's **Profiles** view holds kludge's profiles
([profiles.md](profiles.md)): the same `local` / `dev` / `qa` / `prod`
/ `sandbox` (and yours) the Settings tab edits. Each profile has an
`[http]` part (what `{{KEY}}` resolves, first) and an `[env]` part (the
environment of what this terminal spawns, and the `{{KEY}}` fallback).
Each terminal has its own active profile, shown in the tab bar
(`profile:dev`), marked `*` in the list and named in the Collections
view's footer (`profile: dev`).

```
┌ Collections | Profiles ──────────┐
│  local                     0h 0e │
│* dev                       2h 1e │
│  qa                        0h 0e │
│┌ profile: dev | active here ────┐│
││- [http]  2 vars                ││
││  HOST       dev.example        ││
││  API_TOKEN  ********        [s]││
││- [env]  1 var                  ││
││  RUST_LOG   debug              ││
│└────────────────────────────────┘│
└──────────────────────────────────┘
```

| Key | Action |
| --- | --- |
| `E` (any pane) | Focus the sidebar's Profiles view (on this terminal's profile) |
| `H` / `L` (sidebar) | Switch Collections / Profiles |
| `j` / `k`, `g` / `G` | (list) Move; refused while the grid has unsaved edits |
| `Enter` | (list) Use the profile in this terminal |
| `l` / `Right` | (list) Edit its vars in the grid below |
| `h` / `Left` / `Esc` | (grid) Back to the list |
| `n` | New profile (name form) |
| `w` / `r` | Save the grid's edits (history kept) / revert them |
| `R` | Raw `.env` text of both parts, over the request / response panes |
| `v` (any pane but the grid) | Create a new profile (prompt) and use it here |

The grid is the one the Settings tab uses - `a` add under the cursor's
section (a compact `key` / `value` form), `Enter` edit, `d` delete, `y`
/ `p`, `V` range, `S` secret, `v` reveal / hide, `I` / `E` `.env`
import / export, `zc` / `zo` fold, `C` / `D` clone / delete - see
[profiles.md](profiles.md#the-profile-grid). Secrets show as
`********`. While the sidebar shows Profiles, its keys win over the
HTTP tab's single-letter globals (`S` marks a secret there rather than
saving the request); `[` / `]` still cycle panes.

### Variables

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

…and switch entire deploys with `E`, `j`, `Enter`.

Within the active profile the `[http]` part wins over `[env]`; a
`{{name}}` the active profile doesn't have falls back to a profile
called `shared` (its `[http]`, then `[env]`), when there is one, then
to the collection's vars. A new terminal starts on `[profiles] active`
(`local`); switching is per terminal and not remembered across
sessions. Pre/post scripts run with the terminal's profile `[env]`
part in their environment.

## Curl import

Press `I` from any pane to import a `curl …` command from the system
clipboard. kludge tokenises with shell-words rules, then maps the
flags it recognises onto the request:

| Curl flag                           | Maps to                                  |
| ----------------------------------- | ---------------------------------------- |
| `-X <method>`                       | Method                                   |
| `-H "k: v"`                         | Header row                               |
| `-d` / `--data` / `--data-raw` /<br>`--data-binary` | Raw body                  |
| `--data-urlencode`                  | Form body row                            |
| `--json '{…}'`                      | JSON body + `Content-Type`               |
| `-u user:pass`                      | Basic auth                               |
| `-G`                                | Body becomes query params                |
| `-L` / `--location`                 | Settings → Follow redirects = true       |
| `--max-time <s>`                    | Settings → Timeout (s × 1000)            |
| `-A` / `--user-agent`               | `User-Agent` header                      |
| `-e` / `--referer`                  | `Referer` header                         |

Trailing `\` line continuations are stripped before tokenisation, so
multi-line copy-pastes work as-is.

## Request history

Every completed send appends an entry to the `http/history` LanceDB
table (method, url, status, elapsed, size, optional request + env
names). The table caps at 1024 entries; oldest are trimmed on
insert.

Press `'` from any pane to open the history overlay:

| Key            | Action                                              |
| -------------- | --------------------------------------------------- |
| `j` / `k`      | Cursor up / down                                    |
| `g` / `G`      | Top / bottom                                        |
| `Enter` / `l`  | Load the entry's method + URL into the URL bar     |
| `d`            | Delete the entry from the tree                      |
| `'` / `Esc` / `q` | Close the overlay                                |

Loading an entry only restores method + URL — headers, body, and auth
are not snapshotted (yet); use saved requests for that.

## Saving / persistence

| Key | Effect                                                      |
| --- | ----------------------------------------------------------- |
| `S` | Save the currently-loaded request (method, URL, headers, params, body, scripts, settings) to its collection |

LanceDB KV tables used:

| Table              | Holds                                              |
| ------------------ | -------------------------------------------------- |
| `http/collections` | Per collection: `{ name, vars, requests: [...] }`  |
| `http/history`     | Per send: `{ ts, method, url, status, elapsed_ms, size_bytes, … }` (cap 1024) |
| `env/profiles`     | The profiles (shared; see [profiles.md](profiles.md)) |

The pre-profile `http/envs` rows were merged into the profiles' `[http]`
part once, on the first start of the version that introduced them, and
are deleted on the next start since v3.11.

Old per-request entries from earlier kludge versions are migrated into a
synthetic `default` collection on first read.

## Yank chord

Anywhere in the HTTP tab (any focus):

| Key   | Yanks to clipboard                          |
| ----- | ------------------------------------------- |
| `Y`   | Full URL                                    |
| `yy`  | Same as `Y`                                 |
| `yh`  | Host (with port if present)                 |
| `yp`  | Path (with leading slash)                   |
| `yq`  | Query string (no leading `?`)               |

The status line confirms each yank (`yanked host · api.example.com…`)
and reports empty pieces (`yank query: nothing to copy (URL has no
query)`).

## Multi-slot (swap-on-switch)

The HTTP tab can hold multiple in-progress requests at once:

| Key | Action                                          |
| --- | ----------------------------------------------- |
| `}` | Cycle to the next slot                          |
| `{` | Cycle to the previous slot                      |
| `x` | Close the active slot (last one resets to default) |

When you switch slots, the current live state (URL, headers, body,
response, …) is snapshotted into a `RequestSlot` and the target
slot's snapshot is restored. Persistence is one source of truth —
no risk of two slots diverging on the same saved request.

## Help overlay

`?` from anywhere in the HTTP tab brings up a sectioned reference of
every HTTP-tab keybinding. Mode-aware: editing / prompt / KV-edit each
get their own subset.
