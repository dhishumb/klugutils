# HTTP tab

A Bruno-style HTTP client: collections of saved requests, scripts and
checks, a runner, a searchable history, WebSocket, and `{{KEY}}`
variables that come from kludge's profiles ([profiles.md](profiles.md)).
Everything is kept in the embedded store. Bring it forward with
`<leader> <leader> h`. Every key is in [keys.md](keys.md#http); `?` in
the tab opens on the keys of the pane you are in (`F1` or `<leader> ?`
when a field is typing). To find a key by what it does, run `kludge
keys <words>`.

## The screen

Three areas: the **sidebar** (Collections, Profiles and Cookies views),
the **request** (a strip of request tabs, the URL bar, and the request
pane with nine sub-tabs: Params, Headers, Body, Auth, Settings,
Scripts, Assert, Vars, Docs) and the **response** (Body, Headers,
Cookies, Logs). `]` and `[` are the only keys that move between the
areas; arrows and `h` `j` `k` `l` move inside the one that has focus.
`k` at the top of the request pane goes up to the URL bar and `j` comes
back. `Tab` and `S-Tab` switch the sub-tabs of the request or response
pane; to switch kludge's own tabs use `<leader> N`.

## First run: a collection and a first request

You want a request you can send and keep.

1. Press `A` and type a collection name, then `Enter`.
2. With the cursor on the collection, press `n`, type a request name and
   press `Enter`. It opens in its own request tab as a GET.
3. Press `]` to move to the request area (`k` at the top of the pane
   goes up to the URL bar), then `e` and type the URL. `Esc` stops
   editing.
4. Press `s` to send. The response appears below.
5. Press `S` to save the request into the collection.

## Send a request and read the response

Press `s` from any pane. While it is in flight the response shows a
`... sending` chip; then a badge shows the status code, the time, the size
and, when the request has checks, `checks 3/4`. `Tab` and `S-Tab` walk
the response's Body, Headers, Cookies and Logs (script output and
errors). `f` gives the response the whole tab; `f`, `q` or `Esc` brings
it back. A JSON body is pretty-printed and foldable; any other body
shows as it came. Bodies up to 16 MB are kept.

## Edit the URL and the method

Focus the URL bar. `m` cycles the method forward and `M` back through
GET, POST, PUT, PATCH, DELETE, HEAD, OPTIONS and WS (a WebSocket, see
[WebSocket](#websocket)). `e` or `Enter` on the URL edits it; `Esc` or
`Enter` stops. `h` and `l` move between the method and the URL.
Pasting a `curl ...` command into the URL field fills the whole request
instead (nothing is saved; `I` is the way to keep it, see
[Import a curl as a flow](#import-a-curl-as-a-flow)).

## Params and headers

Each row is `[x] key value`; a disabled row is not sent.

1. Open the Params or Headers sub-tab.
2. `a` adds a row and starts editing its key; `Tab` swaps to the value;
   `Enter` or `Esc` stops.
3. `m` turns the row on or off, `dd` deletes it, `e` edits the cell
   under the column cursor (`Left` / `Right` pick the column).
4. `S` saves.

A Params row whose key starts with `:` fills a path segment: `:id` =
`42` turns `/users/:id` into `/users/42` and is not sent in the query.
Headers set by the folder or collection show dimmed under yours (`from
<folder>`); a header of the same name on the request wins.

## Send a body

On the Body sub-tab `t` cycles the kind forward and `T` back: None,
Raw, JSON, Form, Multipart, GraphQL. For Raw or JSON press `e` to edit
the body in the editor below; JSON sets `Content-Type:
application/json`. Raw's `c` edits its Content-Type. Form takes rows
like Headers and sends `application/x-www-form-urlencoded`. A header you
set yourself always beats the kind's default.

### Multipart

Rows work as in Headers (`a`, `m`, `dd`, `e`). `f` flips a row between
a text part and a file part, whose value is a path read at send time
(a missing file fails the send with the reason). `c` edits the part's
Content-Type, guessed from the extension when blank.

### The body editor

The body, a GraphQL query and variables, and scripts open in a vim
buffer sized to the request pane, highlighted for what it holds. `:w`
applies the text to the request (its tab turns `+`), `:wq` applies and
closes, `q` or `Esc` closes when clean and `:q!` drops the edits. In
normal mode `=` re-indents JSON at two spaces with key order kept. A
JSON body that does not parse is still applied: `{"id": {{ID}}}` is
legitimate, and the status line says where the first error is.

### GraphQL

Pick GraphQL for a split pane: the query on top, variables (JSON) below.
`q` or `e` edits the query, `v` the variables. A send is always a POST
with `Content-Type: application/json` and the body `{"query": ...,
"variables": ...}`; blank variables send `{}`, and variables that are
not JSON fail the send before it goes out. `{{KEY}}` works in both.
Switching the kind back keeps your method. There is no introspection,
persisted queries or subscriptions.

## Organise requests in the tree

In the Collections tree, on a request, folder or collection row:

- `n` a new blank request, `N` a new folder, in the cursor's folder;
- `a` saves the working request (the tab in front) as a new one there;
- `c` clones, `r` renames, `m` moves (a picker), `J` / `K` reorder;
- `d` deletes after `y` or `n`;
- `y` yanks a request and `p` pastes it, into any collection.

A name already used in that folder is refused. `Enter` or `l` on a
request opens it; `h` folds or goes to the parent; `zR` / `zM` open /
close everything and `za` folds one row. `[http] tree_start` picks how
the tree starts: `"collapsed"` (default), `"open"` or `"remember"`.

## Request tabs

Several requests can be open at once in the strip above the URL bar, at
most 12. `Enter`, `o` or `l` on a request opens it in a tab (the one it
is already in, the active tab when blank, else a new one). `gt` / `gT`
or `}` / `{` switch tabs; `x` closes one, asking first when it has
unsaved edits. `+` marks a tab with unsaved edits. Each tab keeps its
own response, view and cursors. The strip is saved for the directory
the session started in and comes back with the next session there.

## Saving and other windows

Every attached terminal shares the collections, but a tab's edits stay
in that window until `S`. `S` says `saved - every window has it now`,
and other windows with that request open and clean take the saved copy.
If another window saved while you have unsaved edits, your copy is kept
and the tab shows `+!`; `S` then overwrites theirs. A request deleted
or renamed elsewhere leaves your tab as an unsaved draft, which `a` in
the tree saves as a new request.

## Variables

`{{name}}` is replaced at send time in the URL, params, headers, body
(Raw, JSON, Form) and every auth field. Values come from, later
winning:

| Layer | Source |
| --- | --- |
| Collection vars | the collection's own, then each folder's (outer to inner) |
| `shared` profile | its `[http]` part, then `[env]` |
| Active profile | its `[http]` part over its `[env]` part |
| Request vars | the request's Vars sub-tab (for that request only) |

A `{{name}}` nothing defines is sent as typed. References nest:
`{{url}}` may hold `https://{{host}}/v1`; kludge re-substitutes up to
8 passes and stops on a cycle.

### Dynamic variables

`{{$name}}` makes a fresh value for every occurrence on every send,
after the pre-request scripts; the request keeps the text.

| Variable | Value |
| --- | --- |
| `{{$timestamp}}` | Unix seconds |
| `{{$isoTimestamp}}` | `2026-10-05T12:34:56.789Z` (UTC) |
| `{{$uuid}}`, `{{$guid}}`, `{{$randomUUID}}` | a v4 UUID |
| `{{$randomInt}}`, `{{$randomInt(1,6)}}` | 0..1000, or 1..6 inclusive |
| `{{$randomString(12)}}` | 12 letters and digits (10 without a count) |
| `{{$randomEmail}}`, `{{$randomName}}` | `ada1234@example.com`, `Grace Hopper` |

An unknown `{{$name}}` is sent as typed.

## Switch profiles

You want the same requests against dev, then qa.

1. Press `E` from any pane to open the sidebar's Profiles view.
2. Move to the profile and press `Enter`: it becomes this terminal's
   **app profile** (`@`; the status row reads `profile:dev`), and the
   HTTP tab follows it.
3. To change only what the HTTP tab uses, press `s` instead: the
   profile is pinned (`*`) and the row reads `profile:dev http:qa`.
   `=` un-pins.
4. `Esc` returns to the Collections view.

From anywhere else `<leader> p` sets the app profile, and the palette's
"Set HTTP profile..." pins one. A pin lasts as long as the session.
Profile names are lowercase.

### What a profile holds

Each profile has an `[http]` part (what `{{KEY}}` resolves, first) and
an `[env]` part (the environment of what this terminal spawns, and the
`{{KEY}}` fallback). `l` opens the profile's vars in the grid below:
`a` adds, `Enter` edits, `d` deletes, `S` marks secret, `v` reveals,
`I` / `E` import and export `.env`, `w` saves, `r` drops the edits;
secrets show as `********`. `n` makes a profile, `C` clones, `D`
deletes, `R` edits it as `.env` text. The grid is the Settings tab's;
see [profiles.md](profiles.md).

### Collection vars

On a collection row the lower sidebar shows its vars, the lowest layer
of `{{name}}`. `v` focuses that grid (`a`, `Enter`, `d`, `S`, `w`, `r`
as in the profile grid; `h` or `Esc` back to the tree).

## Inherit auth, headers and vars

A collection and each folder carry auth, headers and vars their
requests inherit.

1. On the collection or folder row press `e`.
2. Edit the `.bru` text: `auth { mode: bearer }` with an `auth:bearer`
   block, a `headers` block, `vars:pre-request`. A `~` disables a line.
3. `:w` saves (an unknown block is refused), `:wq` saves and closes,
   `:q!` discards.

`auth mode` is `none`, `bearer`, `basic` or `apikey`; a `kludge:oauth_preset:
JWT` line in the `auth` block gives every inheriting request that
[token preset](#token-presets). Headers merge collection, then folders
outer to inner, then the request, by name (any case). Auth is the
request's own unless it is **Inherit**: then the innermost folder that
sets one, else the collection's. The request pane shows what it
inherits, dimmed.

## Authentication

On the Auth sub-tab `t` cycles the kind and `T` goes back; `j` / `k`
move between fields, `e` or `Enter` edits one. Every value runs through
`{{KEY}}` substitution, so `{{api_token}}` works in a bearer field.

| Kind | Sends |
| --- | --- |
| None | nothing |
| Inherit | the folder's or collection's auth, shown dimmed |
| Bearer | `Authorization: Bearer <token>` |
| Basic | `Authorization: Basic <base64 user:pass>` |
| API key | `<name>: <value>` as a header or a query param (`Enter` toggles) |
| OAuth 2.0 | a fetched `access_token` as Bearer, refreshed on send |
| Digest | answers a `401` `WWW-Authenticate: Digest` once (MD5, SHA-256, `qop=auth`) |
| NTLM | the NTLM handshake (NTLMv2) on one connection |
| AWS SigV4 | access key, secret, optional session token, region, service; signed after headers and body are set |

An `Authorization` header you add under Headers overrides the
auth-generated one.

### Get an OAuth 2.0 token

1. Auth sub-tab, `t` to OAuth 2.0.
2. On the Grant row press `Enter` to cycle Client credentials,
   Password, Authorization code, Refresh token.
3. Fill the fields with `e` (Token URL, Client ID, secret, Scope ...).
4. Press `f`. The `access_token` appears under the fields and is sent as
   Bearer.

`o` clears the stored tokens (then `f` forces a new one). A send whose
token is missing or within 30 s of expiry refreshes it first, and the
status adds `| token refreshed`. Authorization code is paste-back:
`gg` on a field row (not the Grant row) builds the auth URL and copies
it; log in in a browser; paste the code or the whole redirect URL into
the Auth code field; press `f`. PKCE sends the `code_verifier`.

### Token presets

A token preset is an OAuth endpoint described in the HTTP profile, so
one set of keys serves every request that names it. A preset is a key
prefix: every `<PREFIX>` with a non-empty `<PREFIX>_OAUTH_CLIENT_ID`,
`<PREFIX>_OAUTH_URL`, `<PREFIX>_OAUTH_HOST` or `<PREFIX>_OAUTH_EXTENDS`
is offered.

| Setting | Meaning |
| --- | --- |
| `<P>_OAUTH_CLIENT_ID` | required |
| `<P>_OAUTH_URL` or `<P>_OAUTH_HOST` | the full token URL, or a host (`https://` added; path from `_TOKEN_PATH`, default `/oauth2/token`) |
| `<P>_OAUTH_GRANT` | `client_credentials` or `password`; `password` when `_USERNAME` and `_PASSWORD` are both set |
| `<P>_OAUTH_CLIENT_SECRET`, `_USERNAME`, `_PASSWORD` | credentials for the grant |
| `<P>_OAUTH_SCOPE`, `_AUDIENCE` | optional; `_AUDIENCE` is sent as `audience` |
| `<P>_OAUTH_PAYLOAD` | `form` (default) or `json` |
| `<P>_OAUTH_EXTRA` | more body fields, `k=v,k2=v2` (`\,` is a comma; `{{KEY}}` allowed) |
| `<P>_OAUTH_TTL_SECS` | the token's life when the answer has no `expires_in` (3600) |
| `<P>_OAUTH_NAME`, `_ORDER` | the picker's label, and an integer sort order |
| `<P>_OAUTH_EXTENDS` | another preset's prefix to take every unset key from |

Values come from the HTTP profile with `shared` underneath, never the
process environment. Keys named secret / password / token are marked
secret as they land.

To set presets up, copy a `.env` block of these keys, open the `shared`
profile in the Profiles view, move to the `[http]` section of the grid
and press `p` (a terminal paste does the same), then `w`; or
`kludge profile import shared presets.env --http`. A request picks a
preset in two places: the Auth sub-tab's **Preset token** row (`Enter`
or `Right` next, `Left` previous, off first), or the Headers sub-tab's
virtual `Authorization` row at the top (`k` from the first header, `t`
or `Enter` to cycle). On either, `f` gets the token (the cached one
while good, else a new one) and `o` clears it. The token is cached and
reused until it expires by every send, the runner, `kludge http run`,
other sessions and server restarts; it is never drawn, logged or put in
a copied curl.

### Share one token endpoint between accounts

Put the shared keys on one prefix and give each account a small preset
that extends it:

```
B2B_OAUTH_URL=https://login.example.com/oauth2/token
B2B_OAUTH_CLIENT_ID=app
B2B_ADMIN_OAUTH_EXTENDS=B2B
B2B_ADMIN_OAUTH_USERNAME=svc-admin
B2B_ADMIN_OAUTH_PASSWORD=...
```

The picker then offers `B2B Admin`, each with its own cached token. A
preset takes every key it leaves unset from its base (up to 8 deep)
except `NAME` and `ORDER`; a loop is refused. A folder or collection can
carry a preset for requests whose auth is Inherit, through the
`kludge:oauth_preset:` line above; the innermost wins and a request's own
preset beats both.

### Send once with another auth

Press `w` (URL bar or request pane) for a picker: row 1 the request's
own auth, then each token preset, and last a pasted token. `Enter` or a
digit sends once with it; the pasted token form takes the bearer value
(masked) and `Enter` sends. Nothing is saved.

## Scripts

The Scripts sub-tab has three blocks: pre-request, post-response and
tests. `j` / `k` move between them, `e` edits the block in the vim
buffer and `t` flips JavaScript and Python (tests use the post script's
language). kludge runs them with `node` or `python3` from `$PATH`;
there is no embedded engine. The profile's `[env]` part is in their
environment. Their output and errors go to the response's Logs.

A send runs, in order: the collection's, each folder's, then the
request's pre-request scripts (the request's `vars:pre-request` first);
dynamic vars, the OAuth check, `{{name}}` substitution; the request;
`vars:post-response`, then the request's, folders' (inner to outer) and
collection's post scripts; the tests; the Assert checks. Folder and
collection scripts are JavaScript, edited with `e` on their tree row.
A script that throws stops the scripts after it, and the send goes on.

### The script API

Scripts get Bruno's API through a small shim:

| Object | Calls |
| --- | --- |
| `bru` | `setVar` `getVar` `hasVar` `setEnvVar` `getEnvVar` `getCollectionVar` `getFolderVar` `getRequestVar` `getEnvName` `getProcessEnv` `interpolate` `setNextRequest` `sleep` `cwd`; `bru.runner.setNextRequest` / `stopExecution` / `skipRequest` |
| `req` | `getUrl` `setUrl` `getMethod` `setMethod` `getHeader` `getHeaders` `setHeader` `setHeaders` `deleteHeader` `getBody` `setBody` `getName` `getTimeout` `setTimeout`; `req.url` `req.method` `req.headers` `req.body` |
| `res` (post, tests) | `getStatus` `getStatusText` `getHeader` `getHeaders` `getBody` `getResponseTime`; `res.status` `res.headers` `res.body` `res.responseTime` (a JSON body is parsed) |
| `test(name, fn)` | records a pass or a failure; `fn` may be async |
| `expect(v)` | chai's chains: `equal`, `eql`, `a` / `an`, `property`, `include`, `match`, `oneOf`, `above`, `below`, `within`, `lengthOf`, `.true` `.false` `.null` `.exist` `.empty`, `not`, `deep` |

Python has the same names in camelCase and snake_case, `not_` for `not`,
and `@test("name")`. Anything else of Bruno's API raises, naming the
call. `bru.setVar` and `bru.setEnvVar` both write the HTTP profile and
are visible to the rest of the send at once. Test results count in
`checks n/m` and fail a runner step.

Capture a login token in a post-response script:

```python
bru.set_var("token", res.get_body()["access_token"])
```

### Script mutation contract

Without the shim a script can print one JSON object on stdout (the
whole stdout or its last line); it is merged with the shim's own report:

```json
{"set_vars": {"k": "v"}, "set_headers": {"X": "y"}, "remove_headers": ["X-Debug"],
 "set_url": "https://...", "set_method": "POST", "set_body": "...",
 "set_timeout_ms": 5000, "tests": [{"name": "ok", "pass": true}],
 "next_request": "login", "stop_run": false, "skip_request": false}
```

`set_headers`, `remove_headers`, `set_url`, `set_method`, `set_body`,
`set_timeout_ms` and `skip_request` apply to a pre-request script only;
`set_vars` to pre or post; `tests` to post and tests. The context is on
stdin and, under 120 KB, in `KLUDGE_CTX`: `{phase, cwd, request:
{name, method, url, headers, params, body, timeout_ms}, env, response?:
{status, headers, body, json, time_ms}}`.

## Check a response automatically

You want a send to fail when the response is wrong.

1. Open the Assert sub-tab and press `e`.
2. Write one check per line, for example `status == 200`.
3. `:wq` applies them.
4. Send. Each check shows `ok` or `FAIL` with what it got, and the
   status line says `checks 3/4`. The runner and `kludge http run`
   run them too.

A check is `subject op [value]`.

| Subject | Is |
| --- | --- |
| `status` | the status code |
| `time` | ms to the last byte; a value may end in `ms` or `s` |
| `size` | body bytes |
| `body` | the body text |
| `body.a[0]["k k"]` | the JSON value at that path (missing fails; `!exists` passes) |
| `headers.<name>` | the first header of that name, any case |

Operators: `==` `!=` `<` `<=` `>` `>=` `contains` `!contains` `matches`
`!matches` `exists` `!exists`. The value is a JSON literal or bare text
to the end of the line.

```
status == 200
time < 500ms
headers.content-type contains json
body.items[0].id exists
body.errors !exists
```

Bruno's form works too, mixed in: `res.status: eq 200`,
`res.body.items: length 3`, `res.status: in 200, 201`, with Bruno's
operators (`eq neq gt gte lt lte in notIn contains notContains length
matches notMatches startsWith endsWith between isEmpty isNull isDefined
isTruthy isFalsy isJson isNumber isString isBoolean isArray`).

## Capture a value from a response

You want a token from one response in the next request.

1. Open the Vars sub-tab and press `e`.
2. Under `vars:post-response` write `token: res.body.token`.
3. `:wq`, then send. The value is written into the HTTP profile before
   the post scripts run; use it as `{{token}}`.

A value is a `res.` path: `res.body.<path>`, `res.headers.<name>`,
`res.status`, `res.responseTime`; anything else is set as written.
`vars:pre-request` sets a var for this request only, over every other
layer. `~name: value` is a disabled row. To pick a value by hand, see
[Extract a value](#extract-a-value-into-a-profile-var).

## Request settings and notes

The Settings sub-tab holds per-request knobs; `j` / `k` move, `e` edits
a number, `t` or `Enter` toggles Follow redirects.

| Setting | Default | Notes |
| --- | --- | --- |
| Timeout (ms) | 30000 | `0` disables it |
| Follow redirects | true | when off, a `3xx` is shown as it is |
| Max redirects | 10 | used only while following |

The Docs sub-tab holds the request's notes as markdown (`e` edits).

### Connection settings in a profile

Reserved keys in a profile's `[http]` part (the active profile's, else
`shared`'s) override these for every request sent with it. The Settings
sub-tab says what is in force.

| Setting | Value | Does |
| --- | --- | --- |
| `_timeout_ms` | ms, `0` = none | the timeout |
| `_redirects` | `true`, `false` or N | follow redirects, up to N |
| `_proxy` | `http://proxy:3128` | send through that proxy |
| `_tls_verify` | `false` / `no` / `off` / `0` | accept any certificate |
| `_client_cert` | a PEM file | the client certificate (mutual TLS), with its key unless `_client_key` |
| `_client_key` | a PEM file | the key, when separate |
| `_ca_cert` | a PEM file | trusted on top of the built-in roots |

Paths are relative to the session's directory (`~/` is home) and are
read again on each send. A `.p12` / `.pfx` is refused; convert it with
`openssl pkcs12 -in cert.p12 -nodes -out client.pem`.

## Debug a response

You sent a request and the answer is wrong or huge. Focus the response
with `]`.

1. `/` and a query, `Enter`, searches the whole body (a capital makes it
   exact); `n` / `N` step through matches, the title says `3/17`.
2. `.` and a path such as `.data.items[0]`, `Enter`, narrows the view to
   that value; `.` alone or `Esc` goes back.
3. `x` on a line saves its value as a profile var.
4. `D` diffs against an earlier response.

`za` / `zo` / `zc` fold JSON blocks and `zM` / `zR` close / open all.
`h` `j` `k` `l`, `w` `b`, `gg` `G`, `{` `}` and counts move the cursor
as in vim; `zh` / `zl` scroll long lines sideways.

### Search and copy in the body

The body is a read-only vim viewer. `/` searches forward and `?`
backward. `v` or `V` select, `y` copies the selection, `yy` the line (a
closed fold: the block), `Y` the whole body, `yh` the response headers.
`o` opens the body in the Editor tab as a scratch buffer. `s` writes it
to a new file (a path form; it never overwrites). `Esc` clears the
selection, then the search, then the filter.

### Filter a JSON response

`.` opens a path line: `.data.items[0]`, `.items[3]["a b"]`. `Enter`
shows only that value, laid out like a response with key order kept. The
title says `filter .data.items[0]`. It works on a JSON body only.

### Extract a value into a profile var

On a JSON body, move to a line and press `x`. A form shows the key (the
line's own), the value (a string unquoted, an object compact) and the
part (`http` or `env`); `Tab` moves between fields, `Enter` saves it to
the HTTP profile. A secret-looking key is kept secret.

### Compare two responses

`D` opens a picker of this request's last 20 responses from the history
and its saved examples, newest first. `Enter` or a digit takes one. A
unified diff replaces the body: `n` / `N` next / previous hunk, `D`
swaps the sides, `<` / `>` the previous / next source of the list, `f`
fills the tab, `q` or `Esc` goes back.

### Save a response as an example

`+` saves the response (status, headers, body, up to 2 MB) as a named
example on its saved request; a name already used is replaced. Examples
appear in the diff picker (`D`).

### Streaming

A `text/event-stream` body, or a chunked body still arriving 300 ms
after its headers, renders as it arrives; the status line shows
`streaming 200 OK | 3.2 s | 14 KB | 12 event(s)  Esc stops`. The cursor
follows the tail while on the last line; `G` follows again. `Esc` from
any pane stops the read and what arrived stays as the response (`|
stopped`). A body that ends by itself is laid out again. An event stream
has no body deadline; closing the tab stops it.

## Cookies

`Set-Cookie` headers are stored in the HTTP profile's jar. Each send
injects the matching cookies (domain and expiry aware) as one `Cookie:`
header, unless you set a `Cookie` header yourself, which wins. The jar
survives restarts. The response's Cookies sub-tab shows the jar by
domain.

To edit it, press `C` in the Collections tree (or `H` / `L` to the
Cookies view). `j` / `k` move, `v` shows the values (masked as
`********`), `e` edits (name, value, domain, path, expiry as `YYYY-MM-DD
[HH:MM]` UTC, Unix seconds or empty for a session cookie, secure, http
only), `n` adds, `d` deletes one, `D` every cookie of its domain, `X`
clears the jar after `y`. `Esc` returns to Collections. A bad value
keeps the form open with the reason.

## Import

`I` in the Collections tree opens a picker: `1` the clipboard's curl,
`2` a file or folder. The format is detected. From a shell:
`kludge http import <path> [--link]`.

| Source | Detected by | Becomes |
| --- | --- | --- |
| Bruno folder | a directory with `bruno.json` | folders and `.bru` requests (params, headers, bodies, auth, scripts, tests, assert, request vars, docs), the collection's and folders' inherited settings, `environments/<name>.bru` into profile `<name>`'s `[http]` part |
| Postman v2.1 | a `.json` with `info.schema` | folders, requests, bodies, auth, scripts, the collection's variables; a kludge export's examples come back as flows |
| OpenAPI 3 | `openapi:` (YAML or JSON) | a request per operation, the first tag as folder, `{{baseUrl}}` from the first server, path params as `{{id}}`, example bodies |
| Insomnia v4 | `"_type": "export"` | the workspace as the collection, groups as folders, requests with auth and scripts, environments into profiles |
| HAR 1.2 | `log.entries` | a request per entry (named `METHOD /path`) with the recorded response as its example |
| curl | a file starting with `curl` | one request in the `curl` collection (see below) |

The collection takes the source's name (`name (2)` if taken). Imported
environment keys the profile already has are kept; new ones are added
and secret ones left empty. A template environment (`sandbox.example`,
`-example`, `_example`) fills `sandbox` with the keys it lacks, empty,
never overwriting. A Bruno block lands where it belongs (tests in
Scripts, assert in Assert, vars in Vars, params:path as `:id` rows,
docs in Docs); what kludge has no place for is kept in the request's
notes as `[bru <block>] not imported`.

### Import from a URL

`kludge http import <url>` fetches an OpenAPI 3 definition: the link
itself, the address its Swagger UI or ReDoc page names, or the origin's
`/openapi.json`, `/v3/api-docs`, `/swagger.json`. Swagger 2.0 is
refused. A 401 or 403 exits 3; retry with `--preset <PREFIX>` or
`--token -` (one stdin line), sent only to that origin. The title
becomes the collection, `BASE` its server. Importing the same URL again
updates the collection: changed operations are updated, new ones added,
removed ones dropped, requests you made and your edits kept.

### Keep a Bruno folder linked

With `link: y` (or `--link`) a Bruno folder stays linked. `R` on the
collection re-reads it (`refreshed <name>: +added ~updated -removed`);
requests you made in kludge stay and your history is untouched. kludge
never writes into a linked folder. `[http] watch_linked = true` re-reads
a linked folder shortly after its files change.

## Import a curl as a flow

You copied a curl of one run from a browser or Bruno and want it as a
flow of a saved request, not a new one. A **flow** (an entry) is a named
set of vars, body and headers for one run of a request.

Since 8.9 a curl of a flow endpoint - a URL ending `executeFlow/<id>` or
`previewWorkflow/<id>` - is always a flow, never a request, whichever
way it comes in (the form, `kludge http import --curl`, or a file
through `kludge http import <file>`). It goes to the collection that has
the `executeFlow/{{FLOWID}}` (or `previewWorkflow/...`) request: the one
you picked when it has one, else the only one that does. When several
do and you picked none of them, nothing is saved and the message names
them.

1. Copy the curl, then press `I` in the URL bar or the request pane (in
   the tree: `I`, then `1`). A curl in a file: in the tree `I`, `2`, the
   path.
2. The form's box says what it is: `flow of cfaas/executeflow -
   FLOWID=aaaa...; body`, `new request in cfaas`, or the nearest request
   and why it does not match. On the collection row `t` or `Left` /
   `Right` pick another collection.
3. The name starts as the first captured value (or `METHOD /path`);
   type another to keep it.
4. `Enter` saves. `Esc` saves nothing. The new flow is selected in the
   Flows block of the sidebar.

The curl's `Authorization` is never saved; the request's own auth sends
the token. A taken name keeps the form open: `Tab` to `replace`, `y`,
`Enter`. A new request opens in its tab instead.

### The Flows block

Flows have their own block in the Collections view, between the
providers and the tree: `- flows  (3)`, then one row per flow of every
collection (`name  collection`). `k` on the tree's first row goes up into
it. On a flow, `Enter` opens the request it fills with the flow applied
(FLOWID as a request var, its body, its headers); the tab is marked
modified and nothing is saved. A flow that fills both executeflow and
previewWorkflow asks which first. `d` deletes a flow after `y`.

`/` narrows the rows as you type, by name, collection or flow id (never
by a secret value); the head reads `- flows  (2 of 5)  /night`. `Enter`
keeps the filter, `Esc` clears it (a second `Esc` leaves the block as
before). The filter stays through `r` and through changes from another
client or `kl`.

### Run a flow

Open executeflow or previewWorkflow from the tree: when the request has
flows, a picker asks which one at once - `As saved`, then each flow.
`Enter` puts the flow into the tab, `Esc` keeps the request as saved;
send it as usual.

On a request already open, press `n` in the URL bar or request pane:
the picker lists `As saved` and every flow that applies. `Enter` sends
once with it (its vars, body and headers; the tab is unchanged). `o`
fills the tab with the flow so you can edit before `s`. `s` saves the
open tab as a flow, `d` deletes one after `y`, `/` filters.

### Move flows saved as requests into Flows

Before 8.9 a curl of a run could end up as a request with its id typed
into the URL (`executeFlow/abc123`). When the collection also has the
`executeFlow/{{FLOWID}}` request, the Flows block says `3 flows saved as
requests:` / `a moves them into Flows`. `a`, then `y`, first backs the
store up (`kludge.db.pre-flows-<time>` beside it), then saves each as a
flow named after its id (FLOWID = the id, its body, its headers), reads
it back, and only then deletes the request. A request whose id is
already a flow with another body is left alone and named on the status
line. From the shell:

```
kludge http flows adopt --dry-run   # what would move; changes nothing
kludge http flows adopt             # the backup, then the moves
```

### How a curl matches a request

Same method, path segments compared from the right, `{{VAR}}` segments
and query params captured as the flow's vars. A saved URL starting with
`{{VAR}}` takes the curl's host whatever the profile sets it to; a URL
with its host typed out must have the curl's. When two requests match
equally the one whose resolved host is the curl's wins. A near miss is
named: `near: {path, why}` in `--json` and a stderr line.

### Import a curl from the shell

```
kludge http import --curl <cmd|-> [--collection <name>] [--folder <a/b>]
    [--name <n> | --entry <name>] [--profile <p>] [--replace] [--dry-run] [--json]
```

| Setting | Does |
| --- | --- |
| `--collection` | the collection (default `curl`), made when missing |
| `--folder` | the folder, nested by `/`, made when missing |
| `--name` | the request's name (default `METHOD /path`); a taken one is exit 1 unless `--replace` |
| `--entry` | name the flow when the curl matches a request |
| `--profile` | the profile whose vars resolve the match |
| `--dry-run` | parse only; secrets masked |
| `--json` | `{kind, collection, matched, entry, vars, headers, dropped, created, updated}` |

Credentials are never imported: an `Authorization` or
`Proxy-Authorization` header, `-u`, `--oauth2-bearer`, `-U` and a URL's
`user:pass@` are left out and named in `dropped`. kludge reads `--url`,
`--flag=value`, combined short flags (`-sSL`), `-XPOST`, `-b`, `-I`
and ignores no-value flags such as `--compressed`. With `-` the command
comes from stdin. Usage errors exit 2, failures exit 1.

Flags the form and the shell import understand:

| Curl flag | Maps to |
| --- | --- |
| `-X <method>` | the method |
| `-H "k: v"` | a header row |
| `-d`, `--data`, `--data-raw`, `--data-binary` | a raw body |
| `--data-urlencode` | a form row |
| `--json '{...}'` | a JSON body and `Content-Type` |
| `-u user:pass` | Basic auth (left out, see above) |
| `-G` | the body becomes query params |
| `-L` | follow redirects |
| `--max-time <s>` | the timeout |
| `-F name=value`, `-F name=@path` | a multipart text or file part |
| `-A`, `-e` | `User-Agent`, `Referer` headers |

## Export

Press `X` on a collection and pick a format with `j` / `k` and `Enter`
or `1`..`4`, then type the path (relative to the session's directory;
never over an existing file or non-empty folder). `Esc` cancels.

| Format | Writes |
| --- | --- |
| Bruno folder | a new directory of `.bru` files; importing it back gives the same collection |
| Postman v2.1 | one `.postman_collection.json` with folders, bodies, auth, scripts, docs, examples as saved responses |
| OpenAPI 3 | one `.openapi.json` (3.0.3), an operation per request; WebSocket requests left out |
| hurl | a `.hurl` file of the requests |

### Export with no secrets

`kludge http export <collection> [--format postman|curl|hurl] [--out
<path>|-] [--force] [--profile p] [--json]` writes a copy to share with
no secret value: `{{KEY}}` kept, a token preset as Bearer
`{{PREFIX_TOKEN}}`, a literal Bearer / Basic / API key / Digest / NTLM /
SigV4 credential as `{{KLUDGE_TOKEN}}` / `{{KLUDGE_PASSWORD}}` and so
on, a literal secret header, query value or JSON field as an
upper-snaked `{{NAME}}`, secret vars emptied. `postman` (default)
writes each applicable flow as an example that `kludge http import`
reads back as a flow. `curl` writes a POSIX `sh` script with `# Needs:`
and `set -eu`, defaults for known plain values, and a block per request
and flow. `hurl` writes a hurl file with `# Variables:` / `--secret`
hints and a flow as its own block. `--out` defaults to `-` (stdout); an
existing file is exit 1 unless `--force`; `--json` needs `--out`.

## Run a collection

You want every request in a folder run in order.

1. In the tree, put the cursor on the collection or folder and press
   `Enter`.
2. The question reads `run N request(s) in api/users in order (sends
   them all)? y run  o options  n cancel`. Press `y`.
3. The results table takes the request and response panes: one row per
   step with PASS, FAIL or ERR, method, status, time and checks, failed
   checks listed under their step.
4. `j` / `k` move, `Enter` opens a step's request in its tab, `Esc`
   cancels a run in progress.

From a shell, `kludge http run <collection[/folder]>` runs the same
thing headless (see [Run from a shell](#run-from-a-shell)).

Each step is a full send: inheritance, scripts, tests and checks; a
script's `set_vars` reach the steps after it. A step passes when it got
a response and every check passed (no checks: status below 400).
`bru.setNextRequest("name")` jumps to a request and `null` or
`bru.runner.stopExecution()` ends the run. WebSocket requests are
skipped, and steps are not added to the history. `q` closes the view
(the run keeps going) and `gr` from anywhere reopens the latest run;
`H` / `L` go to an older / newer run (the last 20 are kept).

### Run with a data file

At the run question press `o` for the options form.

| Setting | Does |
| --- | --- |
| iterations | run the whole list N times (1..10000) |
| data file | a CSV with a header row or a JSON array of objects: each row's columns become `{{column}}` vars for one iteration, and the file sets the count |
| delay (ms) | wait between two requests |
| bail (y/n) | stop at the first failing step; the rest are `skip` |

`Enter` runs it. With iterations the table gets an `iter` column.

### Save a run report

In the results view press `s` and type a path ending `.xml` (JUnit) or
`.json`; the default is `run-<collection>-<folder>.xml`. JUnit has one
`<testsuite>` and a `<testcase>` per step with `<failure>` for failed
checks, `<error>` for a failed send and `<skipped>`. JSON is `{title,
iterations, passed, failed, total_ms, cancelled, bailed, steps: [...]}`.

### Run from a shell

`kludge http run <collection[/folder]> [--data rows.csv] [--env
<profile>] [--report out.xml] [--iterations n] [--delay ms] [--bail]`
runs the same thing headless for CI: a line per step, `run api/users: 3
passed, 1 failed | 412 ms`, exit 0 when every step passed, else 1. It
writes nothing back (no cookie, profile, token or history).

## Search the history

Every completed send is kept: method, URL as sent (`{{KEY}}` resolved,
the Params in the query), status, time, size, the request as sent, the
response's headers and its body (cut at `[http] history_body_kb`, 256 KB;
`0` keeps none). The last 1024 are kept.

1. Press `'` from any pane.
2. Press `/` and type words; every word must match the method, URL,
   status, date (`2026-10-09 14:30`), request name, collection or the
   kept response body (a body hit shows ` ~ <snippet>`). It filters as
   you type; `Enter` keeps it and `Esc` drops it.
3. `f` shows one collection's sends, again the next, then all.
4. `Enter` loads the entry: its request into the tab (marked `+`) and
   its response into the response pane.
5. `'` or `q` closes; `d` deletes an entry; `X` clears all after `y`.

A secret query value shows masked (`?api_key=********`) and the search
finds a row by its URL but never by the secret.

### History from a shell

`kl http history [-n 20] [query|-]` lists sends and `kl http history
show <id>` prints one. Both mask secrets as `kl http show` does
(credential and secret-named headers, secret query values, secret JSON
fields in place, other text by the free-text rule) unless `--reveal`;
`--json` adds `"masked": true` when something was hidden.

## WebSocket

You want to talk to a socket.

1. In the URL bar press `m` until the method reads `WS`, and type the
   `ws://` or `wss://` URL.
2. Press `s`. The response pane becomes a transcript: `> sent`, `<
   received` (binary frames as `<binary N bytes>`) and `- system` for
   connect, close and errors.
3. Focus the response (`]`), press `i` and type a message. `Enter`
   sends it as a Text frame; `Esc` stops typing and the socket stays
   open.
4. Press `Esc` again to close the socket and the WebSocket view.

While you type, the tab's own letters (`s S x y Y v A E I ' ] [ } {`)
act instead of being typed, so a message holding them is better pasted.
`x` closes the request tab, not the socket. Pressing `s` again with
`WS` selected closes the connection and opens a new one. There is one
session per tab, no binary-frame composition, ping / pong UI or
auto-reconnect.

## Copy a request as curl or code

From any pane but the Collections tree, and from the response:

- `yc` copies a curl command: exactly what a send would put on the wire
  (`{{KEY}}` resolved, secrets included, inherited headers and auth, the
  jar's cookies, the profile's connection keys as `--max-time`, `-L`,
  `-k`, `-x`, `--cert`, `--key`, `--cacert`; Digest / NTLM / SigV4 as
  `--digest` / `--ntlm` / `--aws-sigv4`). The preset's token header is
  left out.
- `yC` opens a picker: `1` fetch (JavaScript), `2` Python requests, `3`
  HTTPie, `4` Go net/http, `5` Rust reqwest, `6` hurl. `Enter` or a
  digit copies it with `{{KEY}}` resolved as a send would (hurl keeps
  `{{KEY}}`). Digest and NTLM become `HTTPDigestAuth` / `HttpNtlmAuth`
  in Python and `--auth-type` in HTTPie; the others get a comment.

In the response pane `yC` and `yc` are the same chords. A SigV4 request
is signed at the copy, so its `x-amz-date` is now.

### Copy a piece of the URL

`Y` or `yy` copies the full URL, `yh` the host (with port), `yp` the
path, `yq` the query string. In the response pane `yy` copies a line and
`yh` the response headers instead. The status line confirms each copy.

## Providers

A block at the top of the Collections tree, drawn like the Flows block
(`+ providers` closed, `- providers  (3)` listed, one `name` row per
provider, `saved` beside one with an entry), lists *providers*:
APIs run through one `runprovider` endpoint as `{"input": {...},
"providername": "<name>"}`, read from Valkey. They need the Cloud
addon and these settings in `[http.providers]`
([config.md](config.md#httpproviders)):

| Setting | Does |
| --- | --- |
| `valkey` | a stored connection name, `aws:<cache>`, `profile` or a URL |
| `prefix` | the key prefix to list |
| `collection` | where the runprovider request is looked for first (default `providers`) |
| `schema_field` | the hash field holding a provider's JSON Schema |
| `security_context` | the value of the shared `security_context` header |

### Fill the runprovider request from a provider

Make the runprovider request once: an ordinary request, `POST
{{BASE}}/runprovider`.

1. In the tree press `k` from the first row to reach the providers rows,
   then `m` or `Enter` on `+ providers` to list them (`m` again hides
   them).
2. `/` narrows the list (the head reads `- providers  (2 of 3)  /add`);
   `Enter` keeps the filter, `Esc` clears it.
3. `Enter` on a provider puts its body into the runprovider request: the
   tab in front if its URL ends in `runprovider`, else another open one,
   else the first in the `providers` collection, else the first
   anywhere. Nothing is created and nothing saved; the tab is marked `+`.
4. Fill the blanks in the body editor, `s` to send, and `S` if you want
   the body kept on the request.

The body is the provider's saved entry when it has one, else a sample
generated from its JSON Schema (defaults, examples, enums, `$ref`s,
`allOf` merged, every property of an object, strings `""`, numbers `0`).
With neither you get an empty `input`.

### Save a provider's entry

With the body filled out, press `s` on the provider row. The row shows
`saved` beside the name; from then on `Enter` puts that body back, together with its own
`security_context` header if the entry had one. `d` then `y` deletes the
entry; `r` lists again.

From a shell, `kl http providers save <name> -` saves the body on stdin
as the same entry (`{{KEY}}` kept as typed); the name must be a listed
provider or one with an entry (else exit 1); an empty body or a
terminal stdin is exit 2; an open tab shows `saved` on its next frame.
`kl http providers [filter]` lists, `providers show <name>` prints the
body the tab would fill.

The runprovider request's collection gets the header `security_context:
{{security_context}}` and a collection var of that name, copied from the
config. A `security_context` header on the request wins. The value is
never shown whole on a status line, in the tree or in the chat context.

When the list fails the status row says why: `valkey = "profile"` needs
the profile's `VALKEY_URL` or `VALKEY_HOST`; an unknown name lists the
connections there are.

## Open a request from the shell

```sh
kludge --tab http --request api/users/list            # or -t h
kl http open "api/users/POST /v1/items" --profile qa  # the same
```

Both start a new session on the HTTP tab with the saved request open
(the tree unfolded to it) and, with `--profile`, the HTTP profile pinned.
Nothing is sent or saved. The path is `collection/folder/name` as `kl
http show` resolves it. A missing request or profile is the tab's status
line (``open: no request `x` in api (there are: ...)``) and the tab opens
anyway. `--request` / `--profile` with another tab, or `kl http open`
with no path, exit 2.

## Quick access from the shell

`kl http` alone is the tab; these verbs read the store directly and need
no server. Every verb takes `--profile` / `--env` (default `[profiles]
active`), `--var K=V` (in memory) and `--json`, and exits 0, 1 or 2.

| Command | Does |
| --- | --- |
| `kl http ls [collection[/folder]]` | the tree as `METHOD  path  url`; `--json` adds `collection`, `folder`, `name` (a name may hold `/`: never split `path`) |
| `kl http show <path> [--entry n] [--reveal]` | the request as a send puts it on the wire, secrets masked unless `--reveal`; `--json` adds `edit` |
| `kl http send <path> [-i] [--fail] [--provider p \| --entry n] [--edit -]` | send through the tab's pipeline: status to stderr, body to stdout; exit 1 on a failed check or, with `--fail`, a non-2xx; recorded in the history |
| `kl http token <path>` / `token --preset <P>` | the bearer token a request's auth or a preset gives (same cache as a send) |
| `kl http presets` | the profile's presets (`PREFIX  grant  host  expiry`); never fetches |
| `kl http curl <path>` / `code <path> --lang py\|js\|go\|rust\|httpie` | the same as `yc` / `yC`; not masked |
| `kl http hurl <path\|collection> [-o f] [--run]` | a hurl file; `--run` runs `hurl --test` with the profile's values in a 0600 variables file |
| `kl http history ...`, `providers ...` | see above |
| `kludge http flows [filter]` | every collection's flows: `name  collection  FLOWID  targets`; `--json` `[{name, collection, flowid, targets, saved_at}]` |
| `kludge http flows show <collection> <name> [--reveal]` | one flow whole (secrets masked unless `--reveal`), with its `flowid` and `targets` |
| `kludge http flows targets <collection> <name>` | the requests it fills; `--json` `[{path, name, method, url}]` |
| `kludge http flows delete <collection> <name>` | removes one; `--json` `{collection, flow, deleted}` |
| `kludge http flows adopt [--dry-run]` | moves the flows saved as requests into Flows (a store backup first); `--json` `{dry_run, backup, moved, skipped}` |
| `kludge http entries <collection\|path> [--reveal]` | the flows, as before 8.9 (kept for older callers); `entries delete <collection> <name>` removes one |

### Send with a one-shot edit

`kl http send <path> --edit -` changes a saved request for one send,
saving nothing. The edit is one JSON object on **stdin** (never argv; a
terminal stdin is refused):

```sh
printf %s '{"method":"POST","headers":{"X-Trace":"t-1","Accept":null},"body":"{\"id\":1}","body_kind":"json"}' \
  | kl http send api/users/create --edit -
```

| Setting | Takes |
| --- | --- |
| `method` | `GET` `POST` `PUT` `PATCH` `DELETE` `HEAD` `OPTIONS`, any case |
| `url` | a non-empty string (the Params rows are still added) |
| `headers` | `{"Name": "value" \| null}`: a name the request has gets the value, `null` removes it, a new name is added |
| `body` | a string, or `null` for no body (form / multipart are rows: not editable) |
| `body_kind` | `none` `raw` `json` `form` `multipart` `graph_q_l` |
| `auth` | `{"preset": "<PREFIX>"}` or `{"bearer": "<token>"}`: replaces the auth and every `Authorization` header for that send |

An omitted field keeps the saved value and `{}` sends it as saved.
`kl http show --json` gives an `edit` object (unresolved, masked) to
start from: a value equal to its masked form (`********`) keeps the
saved one, and a stray `********` is refused. A bad edit is exit 2 with
one line `kludge: http send --edit: <problem>` and nothing sent.

## Configure the tab

| Setting | Default | Does |
| --- | --- | --- |
| `[http] tree_start` | `"collapsed"` | `"collapsed"`, `"open"` or `"remember"` |
| `[http] watch_linked` | `false` | re-read linked Bruno folders when their files change |
| `[http] history_body_kb` | `256` | response bytes kept per history entry; `0` keeps none |
| `[http.providers]` | | see [Providers](#providers) |

Per-profile connection keys are under [Connection settings in a
profile](#connection-settings-in-a-profile).
