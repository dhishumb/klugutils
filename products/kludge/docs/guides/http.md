# HTTP tab

A Bruno-style HTTP client. Collections, requests and pre/post scripts
persist in the store, `~/.kludge/kludge.db` (KV tables
`http/collections`, `http/history`). `{{KEY}}` comes from kludge's
shared **profiles** (`env/profiles`, edited in the sidebar's Profiles
view and in the Settings tab) — see [profiles.md](profiles.md).

## Layout

```
┌ Collections | Profiles ─┬────────────────────────────────┐
│              │ GET v  https://api.example.com/users   ⏎ │
│              ├───────────────────────────────────────────┤
│ ▾ users      │ [Params] [Headers] [Body] [Auth]          │
│   ● list     │         [Settings] [Scripts]              │
│   ▸ create   │                                           │
│ ▸ orders     │   on  key                  value          │
│              │  [x]  limit                50             │
│              ├───────────────────────────────────────────┤
│              │ 200 OK · 142ms · 4.1 KB                   │
│              │ [Body] [Headers] [Cookies] [Logs]         │
│              │ {                                         │
│ http: dev    │   "users": [...]                          │
└──────────────┴───────────────────────────────────────────┘
   sidebar (25%)        request + response (Fill)
```

The sidebar has three views across its top, **Collections | Profiles |
Cookies**: `H` / `L` in the sidebar walk them (previous / next,
wrapping), `E` from any pane jumps to Profiles (see
[Profiles](#profiles) below) and `C` in the Collections tree to the
cookie jar ([Cookies](#cookies)).

Three areas: the **sidebar**, the **request** (the URL bar on top of
the request pane) and the **response**. The focused pane gets a magenta
border. Method/URL fields highlight inverse when focused. Above the URL
bar, the **request tabs** strip (see [Request tabs](#request-tabs)).

## Navigation

`]` / `[` are the **only** keys that move between the three areas.
Arrows and `h` / `j` / `k` / `l` move *inside* the area that has focus
and never take you out of it.

| Key                    | Action                                                 |
| ---------------------- | ------------------------------------------------------ |
| `]` / `[`              | Next / previous area: sidebar -> request -> response, wrapping |
| `k` / `Up` at the top of the request pane | Up to the URL bar (the top row of the request area) |
| `j` / `Down` in the URL bar | Back down to the request pane                     |
| `Tab` / `S-Tab`        | Next / previous sub-tab of the request or response pane |

Inside each area:

| Where | `h` / `Left` | `l` / `Right` | `j` `k` / `Down` `Up` |
| ----- | ------------ | ------------- | --------------------- |
| Collections tree | fold the open collection / folder, else go to the row's parent | fold / open the row; a request opens in its tab | rows |
| Collection vars grid | back to the tree | the grid's own | the grid's rows |
| Profiles list | nothing | the grid below | profiles |
| Profiles grid | back to the list | the grid's own | the grid's rows |
| URL bar | the method | the URL field | `j`: the request pane |
| Request pane | previous sub-tab | next sub-tab | rows |
| Key / value tables (Params, Headers, a Form body) | `Left`: the key column, then the previous sub-tab; `h`: previous sub-tab | `Right`: the value column, then the next sub-tab; `l`: next sub-tab | rows |
| Response body | scroll left | scroll right | lines |

A field being edited keeps every key: in the one-line editors
(URL, key / value cells, auth fields, the compact forms) the arrows
move the cursor, and the vim buffer (body, scripts) is vim. `Tab` in
the sidebar and URL bar still cycles kludge's tabs (`Alt+Tab` works
everywhere). `g` is a prefix now: `gt` / `gT` switch request tabs and
`gg` does what `g` did (top of the list).

## Cursor editing in text fields

Every one-line text field (URL, Content-Type, auth, KV cells, settings)
supports cursor-based editing (the body and scripts open in the vim
buffer instead, see [The body editor](#the-body-editor)):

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

The Collections view is a tree: collections, their folders (nested as
deep as you like) and requests. The currently-loaded request is marked
`*`; `[+]` means unsaved edits; a collection linked to a Bruno folder
says `[linked]`.

The tree starts **collapsed** - every collection and folder closed -
so a long list of collections fits. `zR` opens everything, `zM` closes
everything, `za` folds the row under the cursor (vim's fold keys).
`[http] tree_start` in the config picks the start: `"collapsed"` (the
default), `"open"`, or `"remember"` (each collection as you left it,
kept in the `http/ui` table).

```
┌ Collections | Profiles ────┐
│- users-api  (3)  [linked]  │
│  - users/  (2)             │
│    > GET    list users     │
│    * POST   create user    │
│  - admin/  (1)             │
│    > GET    stats          │
│┌ collection: users-api ───┐│
││- [vars]  1 var           ││
││  region  eu              ││
│└──────────────────────────┘│
│http: dev  E:profiles       │
└────────────────────────────┘
```

| Key             | Action                                       |
| --------------- | -------------------------------------------- |
| `j` / `k`, `g` / `G` | Move over the tree                      |
| `Enter`         | Collection / folder: **run** its requests (after `y/n`, [Runner](#runner)) · Request: open it in its request tab (focuses it if already open) |
| `l` / `Right` / `o` | Collection / folder: fold · Request: open it (like `Enter`) |
| `h` / `Left`    | Fold the open collection / folder, else go to the row's parent |
| `e`             | Collection / folder: edit what its requests inherit - auth, headers, vars ([Inheritance](#inheritance)) |
| `a`             | Save the working request as a new one in the cursor's folder |
| `n` / `N`       | New (blank) request / new folder in the cursor's folder |
| `c`             | Clone the request (suggests `<name> copy`)    |
| `r`             | Rename the collection, folder or request      |
| `m`             | Move the request to another folder or collection (a picker) |
| `d`             | Delete the collection, folder (with its requests) or request, after `y/n` |
| `J` / `K`       | Move the request (or folder) down / up among its siblings |
| `y` / `p`       | Yank the request / paste it at the cursor - into any collection (an in-tab slot, not the clipboard) |
| `I`             | Import: a picker of `1 curl from the clipboard` (a flow when it matches a saved request - [Curl import](#curl-import)) and `2 file or folder` (a collection, [below](#import)) |
| `X`             | Export the collection: a picker of Bruno folder / Postman v2.1 / OpenAPI 3, then the path ([Export](#export)) |
| `C`             | The HTTP profile's cookie jar ([Cookies](#cookies)) |
| `H` / `L`       | Previous / next sidebar view: Collections, Profiles, Cookies |
| `R`             | Re-read a linked collection's folder          |
| `v`             | Edit the collection's vars (the grid under the tree) |
| `A` (any pane)  | New collection                               |
| `S` (any pane)  | Save the currently-loaded request - every window has it then ([Saving](#saving-and-other-windows)) |

Names are asked for in a small form (`Enter` confirms, `Esc` cancels);
a name already used in that folder is refused and the form stays open.
In the Collections view `y`, `I` and `v` are the tree's (elsewhere they
are the URL yank chord, the curl import form and new profile; the tree's
`I` offers the clipboard's curl too); `Y` still copies the URL, and `E`
still jumps to Profiles, which is why export is `X`.

### Collection vars

On a collection row the lower part of the sidebar shows the
collection's vars (`[vars]`, the lowest layer of `{{name}}`). `v` from
any row of the collection focuses the grid: `a` add, `Enter` edit, `d`
delete, `y` / `p`, `V` range, `S` secret, `v` reveal, `w` save, `r`
revert, `h` / `Esc` back to the tree. (The request pane no longer has
a Vars sub-tab.)

### Providers

A checkbox row at the top of the Collections view lists the
*providers* - APIs run through one `runprovider` endpoint as
`{"input": {...}, "providername": "<name>"}` - read from Valkey.
`Enter` on one puts its body into **your one runprovider request**, in
place: nothing is created, nothing is saved. Configure it in
`[http.providers]` ([config.md](config.md#httpproviders)): `valkey` (a
connection) and `prefix`. Until both are set the row reads `[ ]
providers (set [http.providers] valkey, prefix)`, naming the missing
ones; a build without the Cloud addon reads `(needs the Cloud addon)`.

**The runprovider request.** Make it once, an ordinary request in any
collection: `POST {{BASE}}/runprovider`, the profile picking the
environment through `{{BASE}}`. A provider's body goes into the first
of:

1. the request tab in front, when its URL's last path segment is
   `runprovider` (any case; a trailing `/`, the query and the fragment
   ignored);
2. another open request tab with such a URL, in tab order (it comes to
   the front);
3. the first such request in the collection named `[http.providers]
   collection` (default `providers`), when there is one;
4. the first such request in any collection, collections in list order.

(3) and (4) open it in a tab. Only a tab showing a saved request counts
(the shared header goes on its collection). With none, nothing is read
and the status says `provider <name>: no runprovider request open or in
a collection - make one first (POST {{BASE}}/runprovider)`.

`Enter` sets the body (JSON) and nothing else: the URL, method, auth,
notes and name stay. The tab is marked modified (`+`), as a hand edit
of the body is; `S` saves the request if you want that body kept on it.

| Key | Does |
| --- | --- |
| `k` on the tree's first row | Up into the providers rows (`j` past the last goes back) |
| `m` / `Enter` on `[ ] providers` | On: list `<prefix>*` on the connection, one row per provider; off: collapse |
| `Enter` / `l` / `o` on a provider | Put its body into the runprovider request: its saved entry when it has one (`[x]`, no Valkey read), else a sample from its schema |
| `s` on a provider | Save the runprovider request's current body as this provider's entry (`[x]`); also its own `security_context` header when it sets one |
| `d` on a provider | Delete its entry: `y` deletes, any other key keeps it |
| `/` | Filter the provider rows (any case, a substring); `Enter` keeps the filter, `Esc` clears it (also `Esc` on the rows while one is kept) |
| `r` | List again (and read the entries again); the filter stays |

A provider's name is the key's text after the prefix up to the next
`:` or `/` (`adaptv2:dev:RepAvailability`,
`adaptv2:dev:RepAvailability:schema` and `adaptv2:dev:RepAvailability/x`
are all `RepAvailability`). While filtered the checkbox row reads `[x]
providers  2 of 40  /rep`, and `j` / `k` move over the shown rows only.

**Entries.** An entry is a body you filled out once and reuse: `Enter`
on a provider, fill the blanks in the body editor, `s` on the provider.
It is kept in the `http/providers` table (one row per provider name:
`{"v": 1, "name", "body", "header", "saved_at"}`), not in a collection,
so the runprovider request stays one request. From then on `Enter` on
that provider puts the entry's body back (status `provider <name>: body
from the saved entry`) and its header: the entry's own
`security_context` value is set on the request, or, when the entry has
none, a request-level `security_context` header is removed so the
collection's applies. `d` then `y` deletes the entry; the row goes back
to `[ ]`.

From the shell (8.4; Pluck's Ctrl+s saves through it), `kl http providers
save <name> -` saves the body on stdin as the provider's entry - the same
row `s` writes, `{{KEY}}` placeholders stored as typed, the entry's
`security_context` header kept when it had one (a new entry has none):

```
printf %s '{"input": {"symbols": "AAPL"}}' | kl http providers save getMarketMovers -
provider getMarketMovers: entry saved (30 bytes)
```

`entry replaced` when there was one; `--json` prints `{"name", "saved":
true, "replaced", "bytes"}`, never the body. The name must be one `kl
http providers` lists or one with an entry already (`kludge: http
providers save: provider x: not a provider`, exit 1); an empty body or a
terminal stdin is exit 2; one trailing newline is dropped. With a server
running the save goes through it, so an open HTTP tab shows the `[x]` on
its next frame, no `r`.

**The sample from the schema.** For a provider without an entry the tab
asks `TYPE <prefix><name>`: a hash is read with `HGET <prefix><name>
schema`, anything else with `GET <prefix><name>:schema` (then
`/schema`; `[http.providers] schema_field` names the field). The value
is a **JSON Schema** (an object with `$schema`, `type`, `properties`,
`items`, `$ref`, `oneOf` / `anyOf` / `allOf`, `$defs` or `definitions`)
and the body is a sample generated from it:

- a `default`, else `examples[0]`, else `example`, else `const`, else
  `enum[0]` is used as it is;
- `$ref` resolves local references (`#/definitions/X`, `#/$defs/X`,
  `#/components/schemas/X`, any JSON pointer); a remote or missing one
  is `null`;
- `allOf` merges its members (objects key by key, a later key wins),
  `oneOf` / `anyOf` take their first;
- `type` may be a list (`["string", "null"]` is a string); no `type`
  with `properties` is an object, with `items` an array;
- an object gets **every** property, in the schema's order (not only
  `required`); an array one element; a string `""`, a number or integer
  `0`, a boolean `false`;
- a reference cycle stops at depth 12.

A value that is JSON but not a schema is taken as a sample body, with
every string blanked to `""` (numbers, bools, nulls, arrays and objects
keep its shape and order). Either way, when the result has an `input`
key (the schema described the whole body) its `input` is the input. The
body is `{"input": <the sample>, "providername": "<name>"}`, and the
status says `provider <name>: body from the schema (N fields; s saves it
as the entry)`. No schema gives an empty `input` (`provider <name>: no
schema under <prefix><name> - empty input`); a value that is not JSON is
put in as text.

**The shared `security_context` header.** The runprovider request's
collection gets the collection-level header `security_context:
{{security_context}}` (unless it has one of that name) and the
collection variable `security_context`, copied from `[http.providers]
security_context` on the first `Enter` and refreshed whenever the
checkbox turns on and whenever the config changes (the config is the
source; the copy lets `kludge http run <collection>` resolve it too, and
the headless runner reads the config when the copy is empty).
security_context comes from [http.providers] security_context; to
override for one request, set the header on the request: a
`security_context` header on the request (a literal JSON, or another
`{{var}}`) wins over the collection's (inheritance), and `s` keeps it
in the entry. The value is never drawn whole: not on a status line, the
tree, the `{{var}}` hint (cut at 80 characters) or the chat context
(header values cut at 512); a request-history entry keeps the headers
as sent, like any request.

**When the list fails.** Errors are one line on the status row. `valkey
= "profile"` means the profile's own `VALKEY_URL` / `VALKEY_HOST`, not
the Cloud tab's current connection; a profile that sets neither says
`valkey profile: the profile sets no VALKEY_URL / VALKEY_HOST; its [aws]
caches are: orders, carts - name one of those in [http.providers]
valkey`. An unknown name lists the connections there are (the stored
`[manual]` aliases, then the `[aws]` cache names).

### Import

`I` in the Collections view, then `2` (file or folder), or `kludge http
import <path> [--link]` from a shell, imports a collection; the format
is detected:

| Source | Detected by | Becomes |
| --- | --- | --- |
| Bruno collection folder | a directory with `bruno.json` | folders, `.bru` requests (query and path params, headers, JSON / text / XML / form / multipart / GraphQL bodies, bearer / basic / API-key / `inherit` auth, pre / post scripts, `tests`, `assert`, `vars:pre-request` / `vars:post-response`, `docs`), `collection.bru`'s and each `folder.bru`'s auth, headers, vars, pre / post scripts and tests (what the requests inherit); `environments/<name>.bru` into profile `<name>`'s `[http]` part; a template `environments/<name>.example.bru` (or `-example` / `_example`) fills profile `<name>` instead (see below) |
| A curl command | a file whose text starts with `curl` | in the tab: the [curl import form](#curl-import) (a flow of the request it matches, or a new request); `kludge http import <path>`: one request in the `curl` collection (made when missing), named `METHOD /path` (made unique), and a line saying how to save it as a flow instead (`kludge http import --curl - --collection <name> < <path>`) |
| Postman v2.1 export | a `.json` with `info.schema` | folders, requests (query in params, disabled rows kept), raw / urlencoded / formdata / GraphQL bodies, bearer / basic / API-key auth (inherited from a folder), pre-request / test scripts, the collection's `variable` list |
| OpenAPI 3 (YAML or JSON) | `openapi:` | one request per operation, the first tag as folder, `{{baseUrl}}` (the first server, a collection var) + the path with `{id}` as `{{id}}`, query / header parameters with their example, the JSON example as body, bearer / basic / API-key security as `{{token}}` / `{{username}}` / `{{apiKey}}` |
| Insomnia v4 export | a `.json` with `"_type": "export"` and `resources` | the workspace as the collection, request groups as folders (nested), requests with params (disabled kept), headers, JSON / text / form / multipart (file parts) / GraphQL bodies, bearer / basic / API key / Digest / NTLM / AWS IAM (as SigV4) / OAuth 2.0 auth, the description as docs, `preRequestScript` / `afterResponseScript`; the base environment as the collection's vars, each sub-environment into the same-named profile's `[http]` part. `{{ _.name }}` becomes `{{name}}`; a template tag (`{% ... %}`) is kept as written and noted |
| HAR 1.2 | a `.har` / `.json` with `log.entries` | one request per entry, named `METHOD /path` (made unique): the query as params, the headers without HTTP/2 pseudo headers / `Host` / `Content-Length` / `Connection` / `Accept-Encoding`, JSON / text / form / multipart bodies, and the recorded response as the request's example (`recorded 200`; base64 bodies left out). The collection takes the first page's title, else the file name |

The collection gets the source's name (`name (2)` if taken). An
environment's keys that the profile already has are **kept** (the
import says how many, and how many had a different value); new keys
are added, secret ones (`vars:secret`) empty. A **template
environment** - `sandbox.example`, `sandbox-example`, `sandbox_example`
- is not a profile of its own: it fills profile `sandbox`'s `[http]`
part with the keys it lacks (empty values too, so they show up to be
filled in), never overwriting one, after the real `sandbox`
environment if the folder has both: `profile sandbox [http]: +2 from
sandbox.example (template)`. A `sandbox.example` profile made by an
earlier import is left alone - delete it in the Settings tab if you
don't want it. A Bruno block lands where it belongs: `tests` in the
Scripts sub-tab's tests block, `assert` in the [Assert](#assert)
sub-tab (Bruno's `res.status: eq 200` lines, a disabled `~` row as a
`# ~...` comment), `vars:pre-request` / `vars:post-response` in the
[Vars](#vars) sub-tab, `params:path` as `:id` rows in Params, `docs` in
the [Docs](#docs) sub-tab. Only what kludge does not have (other auth
modes such as `oauth2` / `awsv4`, unknown blocks) is kept in the
request's notes, marked `[bru <block>] not imported`. Bruno scripts run
as they do in Bruno, through kludge's `bru` / `req` / `res` / `test` /
`expect` shim ([Scripts](#scripts)).

`kludge http import --curl '<command>'` (or `--curl -` to read it from
stdin) adds the one request the command makes:

```
kludge http import --curl <cmd|-> [--collection <name>] [--folder <a/b>]
    [--name <request name>] [--replace] [--dry-run] [--json]
```

| Flag | Does |
| --- | --- |
| `--collection <name>` | The collection (default `curl`); an existing one is matched exactly, then in any case; made when missing. No `/` in it |
| `--folder <a/b>` | The folder, nested by `/`; each level matched in any case, made when missing. Default: the collection's root |
| `--name <request name>` | The request's name. Default `METHOD /path` (`POST /v1/items`), made unique (`GET /x (2)`) when taken. A `--name` already used in that folder (any case) is refused: exit 1, one stderr line - ``http import: request `list` already exists in api/users (--replace overwrites it)`` - and nothing is written |
| `--replace` | Overwrite the request of that name in that folder, where it stands |
| `--dry-run` | Parse only: nothing is written and no server is needed. Prints the request with secret values masked (below) |
| `--json` | Print JSON on stdout (below) |

**Credentials are never imported** (8.3.1): your token presets and
profiles supply them, so a copied one would be stale or someone else's
(Bruno puts the request's `Authorization` into the curl it copies). An
`Authorization` or `Proxy-Authorization` header (any case), `-u` /
`--user`, `--oauth2-bearer`, `-U` / `--proxy-user` and a URL's
`user:pass@` are left out of the request and of an entry, in a dry run
too, and named once each in the JSON's `dropped` (`["Authorization"]`)
and on stderr: `http import: left out Authorization (your presets and
profiles supply credentials)`. A curl file imported with `kludge http
import <file>` or `I` follows the same rule.

**A curl that is one of your requests becomes an entry** of it (8.1)
when `--collection` holds requests: the same method, path segments
compared from the right, `{{VAR}}` segments and query params captured as
the entry's vars. A saved URL starting with `{{VAR}}` (`{{CFAAS_HOST}}/api/v1/executeFlow/{{FLOW_ID}}`)
takes the curl's host whatever the profile sets it to (8.5), so a curl
copied from `localhost:8002` and one from the dev host both land on that
request; a URL with its host typed out must have the curl's. When two
requests match equally, the one whose host under `--profile` is the
curl's wins. When nothing matches but one request nearly does, stderr
says why and `--json` carries it as `near` (`null` otherwise):

```
http import: not an entry - nearest flows/runFlow: segment 3: runFlwo is not runFlow
"near": {"path": "flows/runFlow", "why": "segment 3: runFlwo is not runFlow"}
```

Other reasons read `host dev.test is not localhost:8002` (a host typed
out), `4 segments, the curl has 6` and `query mode: the curl's value
differs` - the saved request's side first, never a value.

The command is read the way curl, Bruno, Postman and Insomnia write it:
`--url <URL>` / `--url=<URL>` as well as a bare URL, `--name=value` for
any long flag, combined short flags (`-sSL`), an attached value
(`-XPOST`), `--url-query`, `-b` / `--cookie` (a `Cookie` header),
`-I` / `--head`, CRLF line ends, and the flags that take no value
(`--globoff`, `--http1.1`, `--compressed`, ...) are passed over.

The command never goes into a file: with a server running it travels
over the socket (`ClientMsg::HttpCurlImport`) and the server saves it
**before** it replies, so when `import` exits 0 a separate `kludge http
ls` already lists it, and every terminal's HTTP tab re-reads its
collections. Without a server it is written to the store directly.
`kludge http import --help` prints the usage. A usage error (an unknown
flag, a `--collection` with `/`, an empty `--folder` level, a command
that does not start with `curl`) is exit 2 before anything is read;
a failure (a taken name, a command without a URL) exit 1.

Without `--json` a real import prints the request's path on stdout and
``http import: added `<name>` in <collection>/<folder>`` on stderr. With
`--json`:

```json
{"collection": "shop", "folder": "orders/new", "name": "POST /v1/items",
 "path": "shop/orders/new/POST /v1/items", "created_collection": true,
 "dropped": ["Authorization"]}
```

`folder` is `null` at the collection's root; `path` is exactly the path
`kludge http ls` prints; `created_collection` says the collection was
made by this import.

`--dry-run --json` prints what would be imported:

```json
{"method": "POST", "url": "https://api.test/v1/login", "name": "POST /v1/login",
 "headers": [{"key": "Content-Type", "value": "application/json", "masked": false}],
 "query": [{"key": "api_key", "value": "********", "masked": true}],
 "body": {"kind": "json", "preview": "{\"password\":\"********\",\"user\":\"me\"}"},
 "auth": null, "dropped": ["Authorization"]}
```

Values are masked by the rule `kludge db get` and the DB view use: a
secret-looking key (`token`, `password`, `api_key`, `secret`, ...), the
credential headers (`Authorization`, `Proxy-Authorization`, `Cookie`),
a secret-looking JSON field of the body, a password in the URL. `url`
is without the query (that is `query`). `body.kind` is `json` / `form`
/ `text` / `none` and `preview` at most 200 characters. `auth` names
the auth of what is kept, so it is `null` since 8.3.1 (every credential
is in `dropped`). Without `--json`, the
same as a few lines of text.

**`kludge http ls --json`** rows carry `collection`, `folder` (`null` at
the root) and `name` beside `method`, `path` and `url`. A request name
may hold a `/` (the default `POST /v1/items` does), so a script reads
those three and never splits `path`.

### Linked folders

With `link: y` (or `--link`) a Bruno folder stays linked: the collection
remembers the folder and each request its file and content hash. `R`
re-reads it - a changed file updates its request (its timeout /
redirect settings and OAuth tokens stay), a new file adds one, a removed
file removes it, requests you made in kludge stay - and the status line
says `refreshed <name>: +added ~updated -removed`. Your request history
is untouched. kludge never writes into a linked folder; `X` exports to
a new, empty one (the round trip import -> export -> import gives the
same collection). With

```toml
[http]
watch_linked = true
```

the HTTP tab watches its linked folders and re-reads one shortly after
its files change, without a key (while the tab is open). A refresh takes
the collection's and folders' inherited auth and headers from the
folder's `collection.bru` / `folder.bru` (the files are the source);
the collection's vars stay kludge's.

### Export

`X` on a collection (any row of it) asks for the format, then the path
(relative to the session's directory; never over an existing file or a
non-empty folder):

| Format | Writes |
| --- | --- |
| Bruno folder | a new directory: `bruno.json`, `collection.bru` / `folder.bru` (auth, headers, vars, scripts, tests), a `.bru` per request ([Linked folders](#linked-folders)) |
| Postman v2.1 | one `.json` (`<name>.postman_collection.json`): folders as nested items; each request's method, URL (raw, host / path, query, path variables), headers, body (raw with its language, urlencoded, formdata with file parts, GraphQL), auth (bearer, basic, API key, Digest, NTLM, AWS SigV4, an OAuth token; `Inherit` writes none, so Postman inherits), the pre-request script and the post script + tests as `test`, the docs, the examples as saved responses; the collection's / folders' auth and scripts and its vars. `I` reads it back |
| OpenAPI 3 | one `.json` (`<name>.openapi.json`, 3.0.3): the base most requests share as the server (`{{baseUrl}}` -> `{baseUrl}` with the collection var as its default; another base stays on its path item), a path item per URL path (`:id` / `{{id}}` -> `{id}`, declared as path parameters), an operation per request (summary = name, a unique operationId, the top folder as tag, the docs as description, query / header params with their value as example, the body as the request body example, the examples as responses, else `200 OK`), security schemes for bearer / basic / digest / API key / OAuth 2.0 (NTLM and SigV4 as an `x-kludge-auth` note). WebSocket requests are left out |

The picker takes `j` / `k` and `Enter`, or `1`..`3`; `Esc` cancels.

### Inheritance

A collection and each folder carry **auth, headers and vars** that the
requests inside inherit. `e` on a collection or folder row opens them in
the vim buffer as `.bru` text - the blocks of Bruno's `collection.bru` /
`folder.bru`, which the import reads and the export writes:

```
auth {
  mode: bearer
}

auth:bearer {
  token: {{token}}
}

headers {
  X-Team: core
}

vars:pre-request {
  baseUrl: https://api.example.com
}
```

`auth mode` is `none`, `bearer`, `basic` or `apikey` (with its
`auth:<mode>` block); a `~` in front of a header or var disables it.
A [token preset](#token-presets) for every request inheriting the auth
is a `kludge:oauth_preset: <PREFIX>` line in the `auth` block (Bruno
reads only `mode`):

```
auth {
  mode: none
  kludge:oauth_preset: JWT
}
```
`:w` saves (a block it doesn't know is refused and nothing is saved),
`:wq` saves and closes, `:q!` discards. A collection's `vars` are the
same vars as its grid (`v`).

How a send resolves them, outermost first (later wins):

| What | Order |
| --- | --- |
| `{{KEY}}` | collection vars < folder vars (outer to inner) < `shared` profile < the active profile (`[http]` over `[env]` within each) |
| Headers | collection < folder (outer to inner) < the request, by name (any case); only enabled rows; an enabled request header of the same name replaces the inherited one |
| Auth | the request's own, unless it is **Inherit**: then the innermost folder that sets one, else the collection's, else none. A token preset counts as an auth and comes with it; the request's own preset wins |

The request pane shows what is inherited, dimmed: under the request's
own rows on the Headers sub-tab (`X-Team  core  (from api)`), and on
the Auth sub-tab when the kind is `Inherit` (`Bearer (from users)` with
its fields; secrets as `********`; an inherited preset reads `inherits
token preset JWT from folder users`). Renaming or deleting a folder
carries or drops its settings.

## URL bar

| Key             | Action                                                 |
| --------------- | ------------------------------------------------------ |
| `h` / `←`       | Focus method                                           |
| `l` / `→`       | Focus URL field                                        |
| `m` / `Enter` (method) | Cycle method forward                            |
| `M`             | Cycle method back                                      |
| `e` / `Enter`   | Edit URL (`Esc` or `Enter` to stop)                    |
| `s` (any pane)  | Send the request                                       |

Methods: GET, POST, PUT, PATCH, DELETE, HEAD, OPTIONS.

## Request pane

The request body has nine sub-tabs: **Params · Headers · Body · Auth ·
Settings · Scripts · Assert · Vars · Docs**.

| Key              | Action                          |
| ---------------- | ------------------------------- |
| `S-Tab` / `H` / `h` / `Left` | Previous sub-tab        |
| `Tab` / `L` / `l` / `Right`  | Next sub-tab            |

Only `]` / `[` leave the request pane ([Navigation](#navigation)).

### Params, Headers (KV tables)

Each row is `[on] key value`, where `[on]` is the enabled toggle.
Disabled rows are skipped on send.

| Key          | Action                                                  |
| ------------ | ------------------------------------------------------- |
| `j` / `k`    | Move cursor between rows                                |
| `g` / `G`    | Top / bottom                                            |
| `m`          | Toggle the cursor row's enabled flag                    |
| `a`          | Add a new row (drops you into editing the key)          |
| `dd`         | Delete the cursor row                                   |
| `Left` / `Right` | The key / value column (underlined); past either one, the previous / next sub-tab |
| `e` / `Enter` | Edit the cell under the column cursor                 |
| `Tab`        | (while editing) swap key ↔ value                        |
| `Esc` / `Enter` | (while editing) commit and stop                      |

Headers / Params persist only when you press `S` to save the request.

**Path params.** A Params row whose key starts with `:` is a path
param: `:id` = `42` fills the `/:id` segment of the URL
(`{{base}}/users/:id` -> `/users/42`) and is not sent in the query. Only
whole `/:name` segments are filled, so a port (`{{host}}:8080`) is left
alone; a disabled row leaves its segment as typed. Bruno's
`params:path` imports as these rows and exports back.

Collection vars are edited in the sidebar (see [Collection
vars](#collection-vars)); they are the base at send time and the HTTP
profile's vars override them.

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

### Dynamic variables

`{{$name}}` makes a fresh value on every send (each occurrence its own),
after the pre-request scripts and over the profile values too (a profile
var may hold `{{$uuid}}`). The request keeps the `{{$...}}` text.

| Var | Value |
| --- | --- |
| `{{$timestamp}}` | Unix seconds |
| `{{$isoTimestamp}}` | `2026-10-05T12:34:56.789Z` (UTC) |
| `{{$uuid}}` / `{{$guid}}` / `{{$randomUUID}}` | a v4 UUID (`$randomUUID` is Postman's name) |
| `{{$randomInt}}` / `{{$randomInt(1,6)}}` | 0..1000 / 1..6, both ends included |
| `{{$randomString(12)}}` | 12 letters and digits (10 without a count) |
| `{{$randomEmail}}` | `ada1234@example.com` |
| `{{$randomName}}` | `Grace Hopper` |

An unknown `{{$name}}` is sent as typed.

### Body

The Body sub-tab carries a **kind selector** at the top — `t` cycles
forward (`T` cycles back) through:

| Kind   | What it does                                                                           |
| ------ | -------------------------------------------------------------------------------------- |
| None   | No body is sent. No `Content-Type` is auto-added.                                     |
| Raw    | Free-form text body. Press `c` to edit the `Content-Type`; `e`/`Enter` edits the body. |
| JSON   | The same editor, with JSON checks; `Content-Type: application/json` is auto-set.      |
| Form   | KV table (same UX as Headers / Params). Sent as `application/x-www-form-urlencoded`.  |
| Multipart | Multi-part form-data. Each part is text or a file path. Boundary auto-set by reqwest.  |
| GraphQL | Split-pane query + variables JSON. Send auto-forces POST + `application/json` and wraps as `{"query":..., "variables":...}`. |

| Key (Body sub-tab)       | Action                                          |
| ------------------------ | ----------------------------------------------- |
| `t` / `T`                | Cycle kind forward / back                       |
| (Raw) `c`                | Edit Content-Type                               |
| (Raw / JSON / GraphQL) `e` / `Enter` | Open the body in the editor (below) |
| (Form) `a` / `dd` / `m` / `e` / `Enter` / `j` / `k` | Same KV editor as Headers/Params |
| (Multipart) `a` / `dd` / `m` / `e` / `Enter` / `j` / `k` | Add / delete / toggle / edit a part |
| (Multipart) `f` | Toggle the cursor row between text and file part |
| (Multipart) `c` | Edit the cursor row's `Content-Type` (file parts) |
| (Multipart-edit) `Tab` | Cycle Name → Value → Content-Type within the row |
| (GraphQL) `q` / `Enter` | Edit the query                                 |
| (GraphQL) `v`            | Edit the variables JSON                         |

#### The body editor

The body, the GraphQL query and variables and both scripts open in
kludge's vim buffer (the one the Editor tab and Notes use), drawn the
size of the request pane with a hint row on top. The grammar follows the
content: JSON, GraphQL, JavaScript / Python for scripts, and for a Raw
body its `Content-Type` (`json`, `xml`, `html`, `javascript`, `yaml`,
else plain text).

| Key          | Action                                                     |
| ------------ | ---------------------------------------------------------- |
| vim keys     | Edit (`i`, `o`, `dd`, `p`, `u`, ...); a paste lands as pasted |
| `=`          | (normal mode) Re-indent JSON at 2 spaces, key order kept    |
| `:w`         | Apply the text to the request (its tab turns dirty: `+`)    |
| `:wq` / `:x` | Apply and close                                             |
| `q` / `Esc` / `:q` | Close when nothing is unapplied                       |
| `:q!`        | Close, dropping the unapplied text                          |

A JSON body (or GraphQL variables) that doesn't parse is still applied
- `{"id": {{ID}}}` is legitimate - and the status line says where the
first error is: `body saved, but it is not valid JSON: line 2 col 9:
expected value`. `=` on invalid JSON refuses with the same position.
`S` still saves the request to its collection. (`=` replaces the text
in one step; `u` does not undo it.)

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
| Inherit  | The folder's auth, else the collection's ([Inheritance](#inheritance)); shown dimmed with where it comes from. A preset there comes too (`f` gets its token, `o` clears). |
| Bearer   | Adds `Authorization: Bearer <token>`.                                              |
| Basic    | Adds `Authorization: Basic <base64(user:pass)>`.                                   |
| API key  | Adds `<name>: <value>` either as a header or query param (toggle in-place).        |
| OAuth 2.0 | Fetches an `access_token` via Client Credentials / Password / Authorization Code / Refresh token, then attaches `Authorization: Bearer <token>`; refreshes it on send when it is about to expire. |
| Digest   | Username / password. The request goes out without credentials; a `401` with `WWW-Authenticate: Digest` (RFC 7616: `MD5`, `MD5-sess`, `SHA-256`, `SHA-256-sess`; `qop=auth`, or none) is answered once with `Authorization: Digest username, realm, nonce, uri, algorithm, response, qop, nc, cnonce, opaque` and sent again. A server offering both algorithms gets SHA-256. |
| NTLM     | Username / password / domain (or `DOMAIN\user` in the username). The request goes out with `Authorization: NTLM <type 1>`; the server's `401` with `WWW-Authenticate: NTLM <type 2>` is answered with the type 3 (NTLMv2) and the request sent again on the same connection. |
| AWS SigV4 | Access key, secret key, session token (optional), region, service. The request is signed after its headers and body are set: `x-amz-date`, `x-amz-security-token` (with a session token), `x-amz-content-sha256` (service `s3`) and `Authorization: AWS4-HMAC-SHA256 Credential=<key>/<date>/<region>/<service>/aws4_request, SignedHeaders=..., Signature=...`. A multipart body is signed as `UNSIGNED-PAYLOAD`. A missing field fails the send naming it. |

Every value runs through env-var substitution — `{{api_token}}` works
in the bearer field just like it does in the URL.

| Key (Auth sub-tab)       | Action                                              |
| ------------------------ | --------------------------------------------------- |
| `t` / `T`                | Cycle kind forward / back                           |
| `j` / `k`                | Move between fields                                 |
| `e` / `Enter`            | Edit the focused field                              |
| `Esc` / `Enter` (in edit) | Stop editing                                       |
| (API key) `Enter`        | Toggle Header ↔ Query for the API key placement     |

The selector line shows as many kinds as fit, starting late enough that
the active one shows (`< ` says some are hidden). `yc` copies Digest /
NTLM / SigV4 as curl's `--digest` / `--ntlm` / `--aws-sigv4`; Bruno's
`auth:digest` / `auth:ntlm` / `auth:awsv4` blocks import and export.

User-set `Authorization` headers under the Headers sub-tab override
auth-generated ones (auth runs first, then user headers, last-wins).

#### OAuth 2.0

Four grants are supported. Set the **Grant** field with `Enter`, then
fill in the per-grant fields and press `f` to fetch tokens. After a
successful fetch the `access_token` (and `refresh_token` when the
server returns one) appears under the read-only fields and is
attached to outgoing requests as `Authorization: Bearer <token>`.

| Grant               | Required fields                                                  |
| ------------------- | ---------------------------------------------------------------- |
| Client credentials  | Token URL, Client ID, Client secret, Scope                       |
| Password            | Token URL, Client ID, Client secret, Username, Password, Scope   |
| Authorization code  | Auth URL, Token URL, Client ID, Client secret, Redirect URI, Scope, PKCE, Auth code |
| Refresh token       | Token URL, Client ID, Client secret, Scope, Refresh token (`e` on it: paste one you have) |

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
| `Enter` (on Grant)     | Cycle Client credentials / Password / Authorization code / Refresh token |
| `Enter` / `e` / `Right` (on Preset token) | Next [token preset](#token-presets) (off first, wrapping); `Left` the previous |
| `Enter` (on PKCE)      | Toggle PKCE on / off                                    |
| `e` / `Enter`          | Edit the cursor field                                   |
| `f`                    | Fetch token (any grant). With a preset: its cached token while it is good, else a new one (`o` then `f` forces a new one) |
| `g`                    | Generate auth URL → clipboard (Authorization code)     |
| `o`                    | Clear stored access / refresh tokens and their cache rows (the preset's too) |

Stored tokens are saved with the request (the `http/collections`
table) and apply on subsequent kludge runs. Press `o` to clear them when
you want a fresh fetch.

**Refresh on send.** When a send finds the token missing or within 30 s
of `expires_at`, it gets a new one on the send worker before the request
goes out: with a refresh token, the `refresh_token` grant (if that
fails, a client-credentials / password config runs its own grant);
without one, client credentials and password re-run their grant, an
authorization-code config still needs `g` then `f` (the request goes
with the old token and the status says why). One refresh is in flight
per auth config: two sends at once (two tabs, a runner) share it. The
new tokens land on the auth they came from - the request's, or the
folder's / collection's it inherits (saved) - and the status line adds
`| token refreshed`. Vars substitution applies
to every OAuth field, so `client_id = {{prod_client_id}}` and similar
work as expected.

The token fetch uses HTTP Basic auth for `client_id`/`client_secret`
when both are set (RFC 6749 §2.3.1) in addition to including them in
the form body — most OAuth servers accept either.

A manual config's refreshed tokens also go into the shared token cache
(`http/oauth_tokens`, keyed by a hash of the resolved config), so a
second request tab or another terminal with the same config takes the
token instead of fetching its own. `o` clears that row too.

#### Token presets

A **token preset** is an OAuth token endpoint whose settings come from
the HTTP profile instead of the Auth form, so one set of keys serves
every request that names it. There is no preset table in the code: **a
preset is a key prefix in the profile.** Every `<PREFIX>` (uppercase
letters, digits and `_`) that has a non-empty `<PREFIX>_OAUTH_CLIENT_ID`,
`<PREFIX>_OAUTH_URL`, `<PREFIX>_OAUTH_HOST` or `<PREFIX>_OAUTH_EXTENDS`
is offered; the request stores the prefix.

Keys (for prefix `JWT`; an empty value counts as unset):

| Key | Required | Default |
| --- | --- | --- |
| `JWT_OAUTH_CLIENT_ID` | always | |
| `JWT_OAUTH_URL` | this or `_HOST` | the full token URL; wins over host + path |
| `JWT_OAUTH_HOST` | this or `_URL` | a bare host gets `https://`; one with a scheme is used as is |
| `JWT_OAUTH_TOKEN_PATH` | no | `/oauth2/token` |
| `JWT_OAUTH_GRANT` | no | `password` when `_USERNAME` and `_PASSWORD` are both set, else `client_credentials` (the only two values) |
| `JWT_OAUTH_CLIENT_SECRET` | client credentials | optional for password |
| `JWT_OAUTH_USERNAME`, `JWT_OAUTH_PASSWORD` | password | |
| `JWT_OAUTH_SCOPE` | no | none |
| `JWT_OAUTH_AUDIENCE` | no | none; sent as `audience` |
| `JWT_OAUTH_PAYLOAD` | no | `form` (`application/x-www-form-urlencoded`); `json` sends a JSON object |
| `JWT_OAUTH_EXTRA` | no | none. More body fields: `k=v,k2=v2`; `\,` is a comma inside a value, `{{KEY}}` is another profile key |
| `JWT_OAUTH_TTL_SECS` | no | `3600`: the token's life when the answer has no `expires_in` |
| `JWT_OAUTH_NAME` | no | the prefix title-cased (`AZURE` -> `Azure`; a word with a digit or of up to 3 letters stays: `B2B`, `JWT`) |
| `JWT_OAUTH_ORDER` | no | an integer; ordered presets come first, then the rest by name |
| `JWT_OAUTH_EXTENDS` | no | another preset's prefix: every key `JWT` leaves unset (all but `NAME` / `ORDER`) comes from it - see [service accounts](#service-accounts-one-endpoint-several-users) |

The body is `grant_type`, `username` / `password` (password grant),
`client_id`, `client_secret` (when set), `scope`, `audience`, then the
`EXTRA` fields. Values come from the session's HTTP profile with
`shared` underneath (the `{{KEY}}` order: `http` over `env`, the active
profile over `shared`) - never from the process environment.

**Setting presets up: paste a `.env` block into the `shared` profile.**
Copy the block, then Settings (or the HTTP tab's Profiles view) ->
`shared` -> on the profile grid `p` pastes the clipboard's `KEY=value`
lines as new pairs into the cursor's part - put it in `[http]` (a terminal paste does the
same; or `R` for the raw `.env` editor, then `:w`), and `w` saves -
or from a file, `kludge profile import shared presets.env --http`. A
block for seven presets, with neutral hosts:

```
# Client credentials, defaults for everything else.
JWT_OAUTH_HOST=auth.example.com
JWT_OAUTH_CLIENT_ID=jwt-client
JWT_OAUTH_CLIENT_SECRET=...
JWT_OAUTH_ORDER=7

# Password grant (implied by USERNAME + PASSWORD), a scope.
AZURE_OAUTH_URL=https://login.example.com/tenant-id/oauth2/v2.0/token
AZURE_OAUTH_CLIENT_ID=azure-client
AZURE_OAUTH_USERNAME=me@example.com
AZURE_OAUTH_PASSWORD=...
AZURE_OAUTH_SCOPE=api://example/.default
AZURE_OAUTH_ORDER=1

# A host that already has a scheme, its own token path, a JSON body.
B2B_OAUTH_HOST=https://api-dev.example.com
B2B_OAUTH_TOKEN_PATH=/b2b/oauth/token
B2B_OAUTH_PAYLOAD=json
B2B_OAUTH_CLIENT_ID=b2b-client
B2B_OAUTH_CLIENT_SECRET=...
B2B_OAUTH_ORDER=2

DX_OAUTH_HOST=dx.example.com
DX_OAUTH_CLIENT_ID=dx-client
DX_OAUTH_CLIENT_SECRET=...
DX_OAUTH_SCOPE=dx.read dx.write
DX_OAUTH_ORDER=3

# An audience and a shorter fallback TTL.
ESG_OAUTH_HOST=esg.example.com
ESG_OAUTH_CLIENT_ID=esg-client
ESG_OAUTH_CLIENT_SECRET=...
ESG_OAUTH_AUDIENCE=https://esg.example.com/api
ESG_OAUTH_TTL_SECS=900
ESG_OAUTH_ORDER=4

SAIFR_OAUTH_HOST=auth.example.com
SAIFR_OAUTH_CLIENT_ID=saifr-client
SAIFR_OAUTH_CLIENT_SECRET=...
SAIFR_OAUTH_SCOPE=saifr.api
SAIFR_OAUTH_ORDER=5

# Extra body fields; one value comes from another key.
XTRAC_OAUTH_URL=https://xtrac.example.com/auth/token
XTRAC_OAUTH_GRANT=client_credentials
XTRAC_OAUTH_CLIENT_ID=xtrac-client
XTRAC_OAUTH_CLIENT_SECRET=...
XTRAC_OAUTH_EXTRA=username={{XTRAC_USER}},roles=read\,write
XTRAC_USER=svc-xtrac
XTRAC_OAUTH_ORDER=6
```

That gives the Auth row `off Azure B2B DX ESG Saifr Xtrac JWT`. A key
in the active profile overrides `shared` (a `qa` profile with only
`DX_OAUTH_HOST=dx-qa.example.com` points DX at QA). Keys whose name
says secret / password / token (`..._CLIENT_SECRET`, `..._PASSWORD`,
`..._TOKEN_PATH`) are marked secret as they land, so the grid masks
them.

##### Service accounts: one endpoint, several users

One token endpoint and client, three service accounts that differ only
in the username and password: put the shared keys on one prefix and give
each account a small preset that **extends** it.

```
B2B_OAUTH_URL=https://login.example.com/oauth2/token
B2B_OAUTH_CLIENT_ID=app
B2B_OAUTH_SCOPE=api
B2B_ADMIN_OAUTH_EXTENDS=B2B
B2B_ADMIN_OAUTH_USERNAME=svc-admin
B2B_ADMIN_OAUTH_PASSWORD=...
B2B_READER_OAUTH_EXTENDS=B2B
B2B_READER_OAUTH_USERNAME=svc-reader
B2B_READER_OAUTH_PASSWORD=...
```

The picker offers `B2B Admin` and `B2B Reader`; picking the account is
picking the preset, and each gets its own cached token. A preset takes
every key it leaves unset from its base (and the base's base, up to 8
deep), except `NAME` and `ORDER`; its own value wins, and a blank one
falls through. `B2B` itself is left out of the picker while it has no
credentials of its own (add a `B2B_OAUTH_USERNAME` / `_PASSWORD` and it
is an account too). In an inherited `EXTRA`, `{{B2B_OAUTH_USERNAME}}`
means the picked account's username. An error names the account's key
(`preset B2B Admin: set B2B_ADMIN_OAUTH_PASSWORD in the HTTP profile`);
a loop (`A` extends `B` extends `A`) is refused.

Two places pick the preset for a request (they set the same thing):

- **Auth -> OAuth 2.0 -> Preset token** (the row under Grant), one
  line: `Preset token  off [Azure] B2B DX ESG Saifr Xtrac JWT` - the
  choice in brackets. `Enter` / `e` / `Right` move to the next (wrapping
  back to `off`), `Left` to the previous. A preset that is missing a key
  can be chosen (drawn red); the status line says what to set (`preset
  Azure: set AZURE_OAUTH_CLIENT_ID in the HTTP profile`). With more
  presets than fit, the row scrolls (`<` / `>`) to keep the choice in
  view. With none, it reads `none - add <PREFIX>_OAUTH_CLIENT_ID to the
  HTTP profile`.
- **Headers -> the virtual `Authorization` row** at the top, shown when
  the profile defines a preset (or one is set). `k` at the first header (or
  on an empty table) moves onto it, `j` back to the headers, `k` again
  to the URL bar. `t` (or `Enter`) enables / cycles / disables the preset; it
  reads `[x] Authorization  Bearer ********  (JWT preset)` - the token is
  never drawn - with `token exp in 54m` (or `token expired`) whenever
  the shared cache holds one, also right after a server restart or in
  another session. Off, it lists the presets: `(token preset off -
  Enter: Azure / B2B / ...)`. `f` gets the token, `o` clears.

**A folder or the collection can carry the preset** for every request
under it whose auth is **Inherit**: a `kludge:oauth_preset: JWT` line in
the `auth` block of the tree's `e` text (see
[Inheritance](#inheritance)), or of `folder.bru` / `collection.bru`. The
innermost folder that sets an auth wins, else the collection; a
request's own preset (picked as above) wins over both, and a request
whose auth is `None` (or any kind but `Inherit`) gets no inherited
preset. The send, the runner and `kludge http run` all use it. On such
a request the Auth sub-tab reads `inherits token preset JWT from folder
users` (with `token exp in 52m` once there is one), the Headers row
`(JWT preset from folder users)`; `f` there gets that preset's token
(`preset JWT from folder users: token fetched (exp in 59m)`) and `o`
clears it.

With a preset set, the request's own auth is replaced: a send fetches
the preset's token on the worker when there is none or it is within 30 s
of expiring (with a cached refresh token the `refresh_token` grant is
tried first), one fetch in flight per configuration, and sends
`Authorization: Bearer <token>`. If the token can't be had, the send
fails before the request goes out with the reason
(`preset JWT: set JWT_OAUTH_CLIENT_ID in the HTTP profile`,
`preset JWT: set JWT_OAUTH_GRANT to client_credentials or password in
the HTTP profile`, `preset JWT: token endpoint answered 401 (token
endpoint: invalid_client: ...)` with any secret the server echoed
masked). The status line adds `| JWT preset token` (cached) or `| JWT
preset token fetched`. **A token is reused until it expires** - by every
send, the runner's steps, `kludge http run`, other sessions and the next
server start (the cache is in the store). `f` (Auth tab or the virtual
row) gets the token the same way a send would: the cached one while it
is good (`preset JWT: token cached (exp in 52m)`), else a new one
(`preset JWT: token fetched (exp in 59m)`). To force a new token, `o`
(clears the request's tokens and the cache entry) then `f`.

The token is kept only in the shared cache table `http/oauth_tokens`
(key: the prefix plus a SHA-256 of every resolved input - secrets and
`EXTRA` included - so two configurations never share a token and
identical ones do); the request stores just the prefix. The DB browser
shows that table's values as `********`. The status, history, the
rendered screen and errors never contain it, and `yc` (copy as curl)
leaves the preset's header out. A `.bru` export writes the prefix as a
`kludge:oauth_preset: JWT` line in `meta` (Bruno ignores it) and an
import reads it back.

**Expired tokens do not stay in the store.** A cached token (a preset's
or a manual config's) that has expired - or is within the 30 s refresh
margin, or has no expiry and is over a minute old - is removed: at
server start (the log says `oauth tokens: N expired removed, M kept for
their refresh token`), at most every five minutes while a session has
the HTTP tab in front, and the moment a send finds it, before fetching
a new one, so a failed fetch leaves nothing expired behind. A token
that came with a refresh token keeps only the refresh token (the access
token is cleared): the next send uses it for the `refresh_token` grant,
which is how an authorization-code config gets a new token without
authorizing again.
`o` still clears the whole row.

### Scripts

Three stacked blocks: **pre-request**, **post-response** and **tests**.
Each script block has a language tag (`[js]` / `[python]`); tests run in
the post script's language.

| Key            | Action                                              |
| -------------- | --------------------------------------------------- |
| `j` / `k`      | Move between pre, post and tests                    |
| `e` / `Enter`  | Edit the focused block in the vim buffer (js / py grammar) |
| `t`            | Toggle the language (js/python; on tests, the post script's) |

When you press `s` (send), the worker runs, in Bruno's order:

1. the collection's pre-request script, each folder's (outer to inner),
   the request's - with the request's `vars:pre-request` set first;
2. dynamic vars, the OAuth token check, `{{name}}` substitution;
3. the request;
4. `vars:post-response`, then the request's post-response script, each
   folder's (inner to outer), the collection's;
5. the tests blocks in the same order (request, folders, collection);
6. the [Assert](#assert) checks.

Folder and collection scripts are JavaScript (Bruno's `script:*` and
`tests` blocks in `collection.bru` / `folder.bru`; `e` on the collection
or folder row in the tree edits them with the rest of its settings).
Contiguous scripts of one language run in **one** process, so step 1 is
usually a single `node`: a var the collection's script sets is there for
the request's.

To run a script kludge needs the matching binary on `$PATH`:
- JS: `node`
- Python: `python3`

**The Bruno shim.** Scripts stay external - there is no embedded
JavaScript engine: each process is `node -e` / `python3 -c` with a
small prelude in front of your code (kludge's `assets/bru.js` /
`bru.py`) that defines Bruno's API over the [mutation
contract](#script-mutation-contract). The terminal's profile `[env]`
part is in its environment. What it covers:

| Object | Calls |
| --- | --- |
| `bru` | `setVar` `getVar` `hasVar` `setEnvVar` `getEnvVar` `hasEnvVar` `getCollectionVar` `getFolderVar` `getRequestVar` `getEnvName` `getProcessEnv` `interpolate` `setNextRequest` `sleep` `cwd`, `bru.runner.setNextRequest` / `stopExecution` / `skipRequest` |
| `req` | `getUrl` `setUrl` `getMethod` `setMethod` `getHeader` `getHeaders` `setHeader` `setHeaders` `deleteHeader` `getBody` `setBody` `getName` `getTimeout` `setTimeout`; `req.url` `req.method` `req.headers` `req.body` |
| `res` (post / tests) | `getStatus` `getStatusText` `getHeader` `getHeaders` `getBody` `getResponseTime`; `res.status` `res.statusText` `res.headers` `res.body` `res.responseTime` (a JSON body is parsed) |
| `test(name, fn)` | records a pass, or a failure with the error's message; `fn` may be `async` |
| `expect(v)` | chai's chains: `to be been is that which and has have with at of does`, `not`, `deep`; `equal` / `eq` / `equals`, `eql`, `a` / `an(type)`, `property(name[, value])` (moves to the value), `include` / `contain`, `match`, `oneOf`, `above` / `gt`, `below` / `lt`, `least` / `gte`, `most` / `lte`, `within`, `lengthOf`; `.true` `.false` `.null` `.undefined` `.ok` `.exist` `.empty` |

The Python prelude has the same names, camelCase and snake_case
(`bru.setVar` and `bru.set_var`), `not_` for `not`, and `test` works as
a decorator (`@test("name")`). Anything else of Bruno's API raises,
naming the call: `bru.runRequest is not supported by kludge's Bruno
shim`; `res` in a pre-request script says there is no response yet.

`bru.setVar` and `bru.setEnvVar` both write the HTTP profile (kludge has
no separate runtime-var layer) and reach the rest of this send at once.
Test results show in the [Assert](#assert) sub-tab under the checks
(`script tests`), count in the status line's `checks n/m`, and fail a
runner step. A script that throws stops the scripts after it in that
process (its stderr, with the script's label, is in the Logs sub-tab);
the send goes on. `bru.runner.skipRequest()` in a pre-request script
skips the send. The shim adds about 1 ms (node) to 2 ms (python3) to a
script run (`probe_shim_overhead`; the process start itself is ~30 ms for
node, ~15 ms for python3). The python shim is written once to
`$TMPDIR/kludge-shim/kludge_bru_<hash>.py` and imported, so python keeps
its bytecode.

For what doesn't need a script, the [Assert sub-tab](#assert) checks a
response, the [Vars](#vars) sub-tab copies a response value into a
profile var, and `x` in the response view ([Response
tools](#response-tools)) does it by hand.

### Assert

One check per line; `#` lines and blank lines are skipped. `e` / `Enter`
edits them in the vim buffer (`:wq` applies). They run on the send
worker with every response (after the post scripts and tests) and in
the [runner](#runner); each line then shows `ok` or `FAIL` (with what
it got), and the status line says `checks 3/4`. The scripts' `test(...)`
results follow under `script tests`.

```
check    = subject op [value]
subject  = status | time | size | body | body<path> | headers.<name> | header.<name>
path     = ( .key | [N] | ["key with spaces"] )*      e.g. body.data.items[0]["first name"]
op       = == | != | < | <= | > | >= | contains | !contains | matches | !matches | exists | !exists
value    = a JSON literal (200, "text", true, null) or bare text to the end of the line;
           a number may end in ms or s (time < 2s)
```

| Subject | Is |
| --- | --- |
| `status` | the status code (a number) |
| `time` | ms from the request going out to the last byte |
| `size` | body bytes |
| `body` | the body text |
| `body.a[0].b` | the JSON value at that path (missing = the check fails, `!exists` passes) |
| `headers.<name>` | the first header of that name, any case |

`==` / `!=` compare JSON values (a string also equals the bare text, so
`headers.x-count == 5` works); `<` `<=` `>` `>=` compare numbers (a
string that is a number counts); `contains` is a substring of text, a
member of an array or a key of an object; `matches` is a regex over the
text form (compiled once per run). Examples:

```
status == 200
time < 500ms
headers.content-type contains json
headers.x-request-id matches ^\d+$
body.items[0].id exists
body.data.name == "Ada"
body.errors !exists
```

**Bruno's form** works too, line by line, mixed with kludge's: `subject:
op [value]` with Bruno's subjects - `res.status`, `res.responseTime`,
`res.body`, `res.body.a[0]`, `res.headers.x-id` /
`res.headers["x-id"]` - and every operator Bruno has: `eq neq gt gte lt
lte in notIn contains notContains length matches notMatches startsWith
endsWith between isEmpty isNull isUndefined isDefined isTruthy isFalsy
isJson isNumber isString isBoolean isArray` (the value-less ones take
none; `in` / `notIn` take `a, b, c` or a JSON array, `between` two
numbers, inclusive). Those words work on kludge lines as well
(`body.name startsWith Ada`). Bruno's `assert` block imports as these
lines and a `.bru` export writes every check in Bruno's form (`size`,
which Bruno has no word for, is left out).

```
res.status: eq 200
res.body.items: length 3
res.body.user.email: isString
res.headers.content-type: contains json
res.status: in 200, 201
res.responseTime: lt 500
```

The body is never parsed whole for this: a path is found by scanning
each container on it once and only the value there is parsed - 20
checks on a 100 KB body take about 0.5 ms (release; a
`serde_json::Value` of that body alone is 0.75 ms).

### Vars

The request's own vars, as Bruno's two blocks (`e` / `Enter` edits them
as `.bru` text in the vim buffer; `:w` refuses any other block):

```
vars:pre-request {
  greeting: hi
}

vars:post-response {
  token: res.body.token
  userId: res.body.user.id
}
```

`vars:pre-request` is set before the scripts, over every other `{{var}}`
(collection, folders, profiles), for this request only. A
`vars:post-response` value is a `res.` path - `res.body.<path>`,
`res.headers.<name>`, `res.status`, `res.responseTime` - evaluated
against the response (a string as is, anything else as JSON, nothing
found = empty) and written into the HTTP profile before the post
scripts run; any other value is set as written. `~name: value` is a
disabled row.

### Docs

The request's notes as text - Bruno's `docs` block, imported and
exported - `e` / `Enter` edits them in the vim buffer (markdown).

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
| `t` / `Enter` (row 1) | Toggle "Follow redirects" on / off        |
| `e` / `Enter`   | Edit the cursor row's number (digits / `Esc`)   |

These persist with `S` along with the rest of the request.

**Per-profile connection settings.** Reserved keys in a profile's
`[http]` part (the active profile's, else `shared`'s) override these
for every request sent with it:

| Key | Value | Does |
| --- | --- | --- |
| `_timeout_ms` | ms (`0` = none) | the timeout (headers and body; an SSE body has none) |
| `_redirects` | `true` / `false` / N | follow redirects (up to N) or not |
| `_proxy` | a URL, `http://proxy:3128` | send through that proxy |
| `_tls_verify` | `false` / `no` / `off` / `0` | accept any certificate |
| `_client_cert` | a PEM file: the certificate (chain) and, unless `_client_key`, its key | the client certificate (mutual TLS) |
| `_client_key` | a PEM file (PKCS#8 / RSA / EC key) | the client certificate's key, when it is a file of its own |
| `_ca_cert` | a PEM file of one or more certificates | trusted on top of the built-in roots (a private CA) |
| `_client_cert_password` | a PKCS#12 password | refused: a `.p12` / `.pfx` needs a native TLS stack kludge doesn't ship; the error says how to convert it (`openssl pkcs12 -in cert.p12 -nodes -out client.pem`) |

Certificate paths are relative to the session's directory (`~/` is the
home); a replaced file is read again on the next send. The Settings
sub-tab says what the profile sets (`profile dev sets: timeout 5000 ms,
proxy http://proxy:3128, client cert /home/me/certs/client.pem, CA
/home/me/certs/ca.pem`); a value that doesn't parse is ignored and named
there. They are ordinary vars otherwise. `yc` copies them as
`--max-time`, `-x`, `-k`, `--cert`, `--key` and `--cacert`.

### Script mutation contract

The shim reports what the scripts changed as one stdout line,
`__KLUDGE_SHIM__ {json}` (hidden from the Logs). A script that prints
the JSON itself still works: anything on stdout that parses as JSON
(the whole stdout, or the last non-empty line) is a mutation too, the
shim's line merged over it.

```json
{
  "set_vars":    { "k": "v" },
  "set_headers": { "Authorization": "Bearer ..." },
  "remove_headers": ["X-Debug"],
  "set_url":     "https://...",
  "set_method":  "POST",
  "set_body":    "...",
  "set_timeout_ms": 5000,
  "tests":       [{ "name": "ok", "pass": true, "message": "" }],
  "next_request": "login",
  "stop_run":    false,
  "skip_request": false
}
```

| Mutation       | When it applies   | Effect                                            |
| -------------- | ----------------- | ------------------------------------------------- |
| `set_vars`     | pre or post       | into this send's vars at once, and the HTTP profile (persisted) |
| `set_headers` / `remove_headers` | pre | the in-flight request's headers (by name, any case) |
| `set_url`      | pre               | replaces the URL                                  |
| `set_method`   | pre               | replaces the method                               |
| `set_body`     | pre               | replaces the body                                 |
| `set_timeout_ms` | pre             | this send's timeout                               |
| `tests`        | post / tests      | results beside the checks                         |
| `next_request` / `stop_run` | any  | the runner's next step / the end of the run       |
| `skip_request` | pre               | the request is not sent                           |

Stdout / stderr appear under the response **Logs** sub-tab so you can
debug. The context is on the shim's stdin, and in `KLUDGE_CTX` while it
is under 120 KB: `{ phase, cwd, request: { name, method, url, headers,
params, body, timeout_ms }, env: { name, vars }, response?: { status,
status_text, headers, body, json, time_ms } }`.

Example post-script (Python) that captures an auth token from a login
response and stashes it in the active profile - with the shim:

```python
bru.set_var("token", res.get_body()["access_token"])
```

or by hand, as before the shim:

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
elapsed ms, size and, when the request has checks, `checks n/m`.

### One-shot edits from the shell (`kl http send --edit -`)

`kl http send <path> --edit -` sends a saved request changed for this
one send, saving nothing. The edit is one JSON object on stdin (never
in argv: a value can be a secret; a terminal stdin is refused):

```sh
printf %s '{"method":"POST","headers":{"X-Trace":"t-1","Accept":null},"body":"{\"id\":{{USER_ID}}}","body_kind":"json"}' \
  | kl http send api/users/create --edit -
```

| Field | Takes | Does |
| ----- | ----- | ---- |
| `method` | `GET` `POST` `PUT` `PATCH` `DELETE` `HEAD` `OPTIONS`, any case | replaces the method |
| `url` | a string, not empty | replaces the URL (the Params rows are still added) |
| `headers` | `{"Name": "value" \| null}` | a name the request has (any case) gets the value in place, enabled; `null` removes it; a new name is added, in the order given. An inherited (folder / collection) header is overridden by naming it |
| `body` | a string, or `null` | the text body (raw / json / graphql's query); `null` sends no body. Form and multipart bodies are rows: not editable here |
| `body_kind` | `none` `raw` `json` `form` `multipart` `graph_q_l` | the body kind (the names a saved request stores) |

An omitted field keeps the saved value; `{}` sends the request as saved.
`{{KEY}}` in an edited value resolves as usual. With `--provider` the
provider fills the body first and the edit applies on top. The history
row records what was sent, masked as always; stderr names the fields
changed (`http send: edited for this send, not saved: method, headers
X-Trace, Accept, body, body_kind`).

**Editing from `kl http show --json`.** Its object keeps the wire form
(`method`, `url`, `headers`, `body` resolved) and adds `edit`: the same
request unresolved (`{{KEY}}` kept) and masked - `{"method", "url",
"headers": [{"name", "value", "enabled"}], "body", "body_kind"}` (`body`
`null` for no body, left out for form / multipart). Send a field back
unchanged and the saved value is used: a header value equal to
`********`, or a header / the URL / the body equal to its masked form in
`edit` (`Bearer ********`, `?token=********`, a JSON body with
`"password": "********"`), keeps the value it stands for. A value that
still holds `********` otherwise (a masked JSON body with one field
changed) is refused: send the real value (`show --json --reveal`) or
the masked one untouched.

A bad edit is exit 2, one stderr line, and nothing is sent:

```text
kludge: http send --edit: not JSON (EOF while parsing a value at line 1 column 8)
kludge: http send --edit: not a JSON object (got an array)
kludge: http send --edit: unknown field `verb` (the fields are method, url, headers, body, body_kind)
kludge: http send --edit: url: a string (got a number)
kludge: http send --edit: method `YANK`: one of GET, POST, PUT, PATCH, DELETE, HEAD, OPTIONS
kludge: http send --edit: url: empty
kludge: http send --edit: body_kind `xml`: one of none, raw, json, form, multipart, graph_q_l
kludge: http send --edit: headers `A`: a string or null (got an array)
kludge: http send --edit: body: holds ******** but is not the masked saved value - send the real value (show --reveal) or the masked one unchanged
kludge: http send --edit: takes only - (one JSON object on stdin; never the edit in argv)
```

A path that names no request is still exit 1 (`http send: no request ...`).

### Streaming

A `text/event-stream` (SSE) body, or a chunked body with no length that
is still arriving 300 ms after its headers, renders as it arrives: the
status line shows ` streaming 200 OK | 3.2 s | 14 KB | 12 event(s)  Esc
stops`, and the cursor follows the tail while it is on the last line
(move it up to read; `G` follows again). `Esc` from any pane stops the
read; what arrived stays as the response (`| stopped`; no post script or
checks for it). A body that ends by itself is laid out again - a
chunked JSON body comes back pretty and foldable. An event stream has
no body deadline; the timeout still bounds its headers. Closing the
request tab stops it too. Each chunk is appended in place (no re-layout)
and a frame draws only the rows on screen: about 0.4 ms per chunk and
frame in release, however long the stream has run.

### Runner

`Enter` on a collection or folder in the tree asks `run N request(s) in
api/users in order (sends them all)? y run  o options  n cancel`; `y`
runs them once, in tree order
(each folder's subfolders, then its requests) on one worker. Each step
is a full send - inheritance, the pre / post scripts and tests, the
checks - and a script's `set_vars` reach the steps after it (and the
profile). `bru.setNextRequest("name")` jumps to that request (by name,
the first in the run; its row shows the latest result) and
`bru.setNextRequest(null)` / `bru.runner.stopExecution()` ends the run;
a run stops after ten steps per request, so a loop ends. WebSocket
requests are skipped. The table takes the request and
response panes:

```
+- run api/users | 3 request(s) | 2 passed 1 failed | total 412 ms | run 2/2 -+
| #   result  method  request                  status  time      checks      |
| 1   PASS    GET     list users               200     120 ms    2/2         |
| 2   FAIL    POST    create user              500     80 ms     0/1         |
|       x status == 201  got 500                                             |
| 3   ...     GET     get user                 -       -         -           |
| j/k row  Enter open  H/L run  Esc cancel  gr reopens                       |
```

A step passes when it got a response and every check passed; with no
checks, when its status is below 400. `ERR` is a request that failed
(its error under it). Steps don't stream (an event-stream step ends at
its timeout, as an error) and aren't added to the request history;
their `Set-Cookie`s reach the jar.

| Key (run view) | Action |
| --- | --- |
| `j` / `k`, `g` / `G` | Move between the steps |
| `Enter` | Open the step's request in its tab |
| `H` / `L` | Older / newer run (the last 20 are kept, per session) |
| `s` | Save the report: JUnit XML (`.xml`, the default `run-<collection>-<folder>.xml`) or JSON (`.json`), in the session's directory, never over a file |
| `Esc` | Cancel the run while it goes (the rest are skipped); else close |
| `q` | Close (a run keeps going) |
| `gr` (anywhere) | Reopen the latest run |

**Options** (`o` on the run question): a form with

| Field | Does |
| --- | --- |
| iterations | run the whole list N times (1..10000) |
| data file | a CSV with a header row (`"` quoting) or a JSON array of objects, relative to the session's directory: each row's columns become `{{column}}` vars (over the profile's) for one iteration - so a data file sets the count |
| delay (ms) | wait this long between two requests |
| bail (y/n) | stop at the first failing step; the rest are `skip` (`bail: the run stopped at a failure`) and the title says `bailed` |

With iterations the table gets an `iter` column and the title says `2
request(s) x 3 iterations`.

**The report.** JUnit XML: one `<testsuite>` (the run: `tests`,
`failures`, `errors`, `skipped`, `time`), a `<testcase classname="api/users"
name="[iteration 2] list users" time="0.120">` per step, with a
`<failure message="status == 200 (got 500)">` listing the failed checks,
`<error>` for a send that failed, `<skipped>` for a step not run. JSON:
`{title, iterations, passed, failed, total_ms, cancelled, bailed, steps:
[{iteration, collection, folder, name, method, result, status, ms, error,
checks: [{check, pass, detail}]}]}`.

**Headless:** `kludge http run <collection[/folder]> [--data rows.csv]
[--env <profile>] [--report out.xml] [--iterations n] [--delay ms]
[--bail]` runs the same thing from a shell (CI): a line per step,
`run api/users: 3 passed, 1 failed | 412 ms`, the report written when
asked, exit code 0 when every step passed, 1 otherwise (and for a bad
target / profile / data file). It reads the store directly and writes
nothing back (no cookie, profile, token or history update), so it works
with or without a server.

## WebSocket

Pick **`WS`** from the method picker (cycle past the standard
verbs with `m` / `Enter`). On `s`, kludge upgrades to a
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
| `Tab` / `S-Tab`, `L` / `H` | Cycle sub-tab forward/back |
| `h` / `l`, `Left` / `Right` | (Body) Scroll sideways (like `zh` / `zl`) |
| `f`                  | Full size: the response takes the whole tab (`f` / `q` / `Esc` back) |

- **Body** — a scrollable view. JSON (by `Content-Type`, or a body that
  starts with `{` / `[` and parses) is pretty-printed at 2 spaces with
  its key order kept, coloured, and foldable; anything else is shown as
  it came. Bodies up to 16 MB are kept (a bigger one is cut, with a
  note). The view is windowed: each frame lays out only the rows on
  screen, so a 2 MB body scrolls as fast as a small one.
- **Headers** — flat `name: value` list.
- **Cookies** — the active env's cookie jar grouped by domain. Each
  entry shows `name = value`, expiry-relative-to-now (`exp in 2h` /
  `(session)` / `(expired)`), and `secure` / `httponly` flags.
  Already-expired cookies render crossed-out so you can see them
  before the next send drops them.
- **Logs** — pre/post script stdout & stderr with exit codes.

### The body view

| Key                        | Action                                      |
| -------------------------- | ------------------------------------------- |
| `j` / `k`, `PgDn` / `PgUp` | Move the cursor line                        |
| `gg` / `G`                 | Top / bottom                                |
| `za` / `zo` / `zc`         | Toggle / open / close the JSON block here   |
| `zM` / `zR`                | Close / open every block                    |
| `zh` / `zl`                | Scroll left / right (long lines are cut, not wrapped) |
| `/`                        | Search the whole body (a query with a capital is exact, else any case); `Enter` runs it |
| `n` / `N`                  | Next / previous match; the title says `/query 3/17` |
| `V`                        | Start / stop a line selection               |
| `y`                        | Copy the selection, else the line (a closed block: all of it) |
| `yh`                       | Copy the response headers                   |
| `Y`                        | Copy the whole body (as shown)              |
| `o`                        | Open the body in the Editor tab as a scratch buffer (`:w <path>` there saves it) |
| `s`                        | Save the body to a file: a path form (relative to where the session started); never overwrites |
| `Esc`                      | Clear the selection, then the search        |

In the response pane `y`, `Y` and `s` are the view's (the URL yank chord
and send are theirs everywhere else); `s` sends as before until there
is a response to save. Each request tab keeps its own view: cursor,
folds, search and full size.

### Response tools

| Key | Action |
| --- | --- |
| `.` | A JSON path filter line (`.data.items[0]`, `.items[3]["a b"]`): `Enter` narrows the view to that value, laid out like a response (source key order kept; found on a worker without parsing the body into a tree); `.` alone or `Esc` goes back to the whole body; the title says `filter .data.items[0]` |
| `x` | Extract the JSON value on the cursor line into a profile var: a form with the key (the line's own), the value (a string unquoted, an object / array compact) and the part (`http` / `env`); `Enter` saves it to the HTTP profile - a secret-looking key is kept secret |
| `+` | Save the response as a named example on its (saved) request - status, headers, body, up to 2 MB; a name already used is replaced |
| `D` | Diff the response against another: a picker of this request's last 20 responses in the [history](#request-history) (the one shown left out) and its saved examples, newest first (`j` / `k` `Enter`, or `1`..`9`). The unified diff (3 lines of context, `@@` hunks) replaces the body, computed on a worker: `n` / `N` next / previous hunk, `D` swaps the sides (`current vs history ...`), `<` / `>` the previous / next source of the picker's list, `j` / `k` / `PgDn` / `gg` / `G`, `q` / `Esc` back |
| `yc` | Copy the request as a curl command ([cURL](#curl-import)) |
| `yC` | Copy the request as code ([Copy as code](#copy-as-code)) |

`x` and `.` are the view's only on a JSON body (elsewhere `x` closes the
request tab). The diff is kludge's own (the Git review view's renderer
belongs to the Git tab, which a tab can't reach); like the body it draws
only the rows on screen.

### Cookie jar

`Set-Cookie` response headers are parsed and stashed on the active
profile. On every send, kludge picks the matching cookies (exact-or-suffix
domain match, expiry-aware) and injects them as a single `Cookie:`
header — unless you set one explicitly under Headers, in which case
yours wins. The jar lives in the profile's row alongside its vars, so
it survives restarts. The sidebar's [Cookies](#cookies) view edits it.

### Cookies

`C` in the Collections tree (or `H` / `L` onto it) shows the HTTP
profile's jar in the sidebar: a row per cookie (domain, name; sorted by
domain, path and name; `(expired)` dimmed), the cookie under the cursor
below it - domain, path, value (masked as `********` until `v`),
expiry (UTC, or `session`), flags (`secure`, `httponly`) - and `jar of
http:<profile>  N cookie(s)` at the bottom.

| Key | Action |
| --- | --- |
| `j` / `k`, `g` / `G` | Move between the cookies |
| `v` | Show / mask the values (masked again when you leave the view) |
| `e` / `Enter` | Edit the cookie in a form: name, value (masked), domain, path, expires (`YYYY-MM-DD [HH:MM]` UTC, Unix seconds, or empty for a session cookie), secure (y/n), http only (y/n) |
| `n` | Add a cookie (same form; path `/`) |
| `d` | Delete the cookie |
| `D` | Delete every cookie of its domain |
| `X` | Clear the whole jar (`y` confirms) |
| `H` / `L` | Previous / next sidebar view |
| `Esc` | Back to the Collections view |

An edit is stored like a `Set-Cookie` (the profile row, no history
entry), so the next send uses the jar as edited; a bad value (a name
with `=` or `;`, no domain, an expiry that doesn't parse) keeps the form
open with the reason.

## Profiles

The sidebar's **Profiles** view holds kludge's profiles
([profiles.md](profiles.md)): the same `local` / `dev` / `qa` / `prod`
/ `sandbox` (and yours) the Settings tab edits. Each profile has an
`[http]` part (what `{{KEY}}` resolves, first) and an `[env]` part (the
environment of what this terminal spawns, and the `{{KEY}}` fallback).
Each terminal has two selections. The **app profile** is the tab bar's
`profile:dev` (its `[env]` part is what this terminal spawns; Settings
`s` sets it too), marked `@` in the list. The **HTTP profile** is what
`{{KEY}}` and the cookie jar use; by default it **follows the app
profile**.

**To change the app profile, put the cursor on it and press `Enter`.**
`s` instead pins a profile for the HTTP tab only (marked `*`) - the tab
bar then reads `profile:dev http:qa` and the sidebar title `Profiles
(http: qa)` - and `=` makes it follow the app profile again (`Profiles
(http: follows app)`). The pin lasts while the session does; it is not
saved across restarts. The view's last line always lists these keys.
From anywhere else, `<leader> p` (the profile picker) sets the app
profile, and the palette's "Set HTTP profile..." pins one for this tab.
Profile names are lowercase: a Bruno environment called `QA` merges
into `qa` on import.

```
┌ Profiles (http: follows app) ────┐
│   local                    0h 0e │
│ @ dev                      2h 1e │
│   qa                       0h 0e │
│┌ profile: dev | active here ────┐│
││- [http]  2 vars                ││
││  HOST       dev.example        ││
││  API_TOKEN  ********        [s]││
││- [env]  1 var                  ││
││  RUST_LOG   debug              ││
│└────────────────────────────────┘│
│Enter app profile  s http only  = │
│follow app  n new  l edit  [ ]    │
│leave                             │
└──────────────────────────────────┘
```

| Key | Action |
| --- | --- |
| `E` (any pane) | Focus the sidebar's Profiles view (on this terminal's profile) |
| `H` / `L` (sidebar) | Switch Collections / Profiles |
| `j` / `k`, `g` / `G` | (list) Move; refused while the grid has unsaved edits |
| `Enter` | (list) Make it this terminal's app profile (`@`, the tab bar's); HTTP follows unless pinned |
| `s` | (list) Pin it as the HTTP profile only (`*`) |
| `=` | (list) The HTTP profile follows the app profile again |
| `Esc` | (list) Back to the Collections view |
| `]` / `[` | Leave the sidebar, like from any area |
| `l` / `Right` | (list) Edit its vars in the grid below |
| `h` / `Left` / `Esc` | (grid) Back to the list |
| `n` | New profile (name form) |
| `w` / `r` | Save the grid's edits (history kept) / revert them |
| `R` | Raw `.env` text of both parts, over the request / response panes |
| `v` (any pane but the grid and the Collections sidebar) | Create a new profile (prompt) and make it this terminal's app profile |

The grid is the one the Settings tab uses - `a` add under the cursor's
section (a compact `key` / `value` form), `Enter` edit, `d` delete, `y`
/ `p`, `V` range, `S` secret, `v` reveal / hide, `I` / `E` `.env`
import / export, `zc` / `zo` fold, `C` / `D` clone / delete - see
[profiles.md](profiles.md#the-profile-grid). Secrets show as
`********`. While the sidebar shows Profiles, its keys win over the
HTTP tab's single-letter globals (`S` marks a secret there rather than
saving the request, and `s` in the list pins rather than sends); `[` /
`]` still move between the areas.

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

…and switch entire deploys with `E`, `j`, `p` (or pin just the HTTP
side with `Enter`).

Within the active profile the `[http]` part wins over `[env]`; a
`{{name}}` the active profile doesn't have falls back to a profile
called `shared` (its `[http]`, then `[env]`), when there is one, then
to the collection's vars. A new terminal starts on `[profiles] active`
(`local`); switching is per terminal and not remembered across
sessions. Pre/post scripts run with the terminal's profile `[env]`
part in their environment.

## Curl import

cURL works both ways:

- **`yc`** copies the request as a `curl` command - exactly what a send
  would put on the wire: `{{KEY}}` resolved (secrets included - it is a
  command to run), the inherited headers and auth, the jar's cookies
  for the URL, and the profile's connection keys (`--max-time`, `-L` /
  `--max-redirs`, `-k`, `-x`). Multi-line with `\` continuations. From
  any pane but the Collections tree (where `y` yanks the request).
- **Paste** a `curl ...` command into the URL field (`e` on the URL,
  then your terminal's paste) and it fills the whole request instead of
  landing in the URL. Any other paste into a single-line field (the URL,
  a header or param cell, an auth field, a name prompt) takes its first
  line; the body and script editors take it whole. The Profiles view's
  grid takes `KEY=value` lines like `p` (see
  [profiles.md](profiles.md#pasting-from-the-terminal)).
- **`I`** imports the curl on the system clipboard through the curl
  import form (below): in the URL bar, the request pane or the response
  pane at once; in the Collections sidebar as row 1 of its picker. A curl
  that matches a saved request becomes a **flow** of it.
- **`kludge http import --curl '<command>'`** adds it to the `curl`
  collection, or to `--collection` / `--folder` as `--name`
  ([Import](#import)); `--dry-run` shows what it would add.

### Importing a curl as a flow

A **flow** is an entry of a saved request (8.1): a named set of the vars,
body and headers one run of a saved request needs. Say collection
`cfaas` holds `executeflow` with the URL
`{{CFAAS_HOST}}/api/v1/executeFlow/{{FLOWID}}`, and you copied a curl of
one run from your browser or Bruno:

1. Copy the curl, then press `I` in the URL bar or the request pane
   (in the Collections sidebar: `I`, then Enter on `curl from the
   clipboard`). A curl in a file: in the sidebar `I`, `2`, type the
   file's path, Enter.
2. The form opens, titled with the curl's short form (`import curl:
   POST localhost:8002/api/v1/executeFlow/...`). The collection starts
   on the first one the curl is a flow of; the box under the form says
   what it is:
   - `flow of cfaas/executeflow - FLOWID=aaaa...; body` - the curl
     matches that request (the host is whatever your profile's
     `CFAAS_HOST` is; the curl's own host does not matter);
   - `new request in cfaas` - it matches nothing there;
   - `new request in cfaas - nearest cfaas/executeflow: segment 3:
     executeFlow is not executeFlo` - it nearly matches one.
   With the cursor on the collection row, `t` (or Left / Right) picks
   another collection and the box follows.
3. The name is filled in: the first captured value (the FLOWID) for a
   flow, `METHOD /path` for a new request. Type another if you like;
   once typed it stays when the collection changes.
4. Enter saves. The status line says `flow <name> saved to
   cfaas/executeflow - n on the request runs it (body; left out
   Authorization: the request's auth sends the token)`. The curl's
   `Authorization` is never saved (the request's own auth sends the
   token), nor a header the request sends already. A new request
   is added and opened in its tab instead. A name that is taken keeps
   the form open and says so under the box; Tab to `replace`, `y`, Enter
   overwrites. Esc closes the form with nothing saved.

**Running a flow.** Open the request and press `n` in the URL bar or the
request pane: the picker lists `As saved` and every flow that applies
(one whose vars the URL uses - so a FLOWID flow lists under every
request with `{{FLOWID}}` in its URL). Enter sends once with the flow:
`{{FLOWID}}` replaced, its headers and body applied, the token from the
request's (or its folder's, or collection's) auth - a flow never holds
one. Nothing in the tab changes. `o` instead fills the tab with the flow
(its vars, body and headers), so you can edit a header or the body
before `s` sends it; `S` would save those edits into the request.
From a shell: `kl http send cfaas/executeflow --entry <name>`, and
`kludge http entries cfaas` lists them.

Pasting a curl into the URL field is different: it fills the open
request (method, URL, headers, body) and saves nothing.

kludge tokenises with shell-words rules, then maps the flags it
recognises onto the request:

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
| `-F name=value` / `-F name=@path`   | Multipart part (text / file)             |
| `-A` / `--user-agent`               | `User-Agent` header                      |
| `-e` / `--referer`                  | `Referer` header                         |

Trailing `\` line continuations are stripped before tokenisation, so
multi-line copy-pastes work as-is.

## Request history

Every completed send appends an entry to the `http/history`
table: method, URL, status, elapsed, size, the request and profile
names, the collection, **the request as sent from the tab** (headers,
params, body, auth, scripts...) and the response's status line and
headers; the response body goes to `http/history_body` under the same
key, cut at `[http] history_body_kb` (256 KB; 0 keeps none). The table
caps at 1024 entries; the oldest (and their bodies) are trimmed on
insert.

The entry's URL is the one that went on the wire: `{{KEY}}` resolved
and the Params rows (and an API key sent in the query) in its query -
`/login?api_key=...&page=2`, not the request's `/login` - whether the
send came from the tab or `kl http send`. Entries written before 6.12.1
keep the URL they had (without the query: the Params rows were not in
it). Wherever the history shows that URL - the overlay's list and its
`loaded ...` line, `kl http history`, `kl http history show` - a secret
query value is masked (`?api_key=********&page=2`), and the full-text
index keeps the masked URL only, so a search finds the row by its URL
but never by the secret. `--reveal` on the CLI shows the URL as stored.

Press `'` from any pane to open the history overlay:

| Key            | Action                                              |
| -------------- | --------------------------------------------------- |
| `j` / `k`      | Cursor up / down                                    |
| `g` / `G`      | Top / bottom                                        |
| `/`            | Search: every word must appear in the method, URL, status, date (`2026-10-09 14:30`), request name or collection, any case - or, through the store's full-text index, in the method, URL, status or the kept **response body** (each word also as a prefix; a body match shows ` ~ <snippet>`); it filters as you type, `Enter` keeps it, `Esc` drops what was typed |
| `f`            | Show one collection's sends; again for the next collection, then all |
| `Enter` / `l`  | Load the entry: its request into the request tab (marked `+`) and its response into the response pane (`D` then diffs against the history) |
| `d`            | Delete the entry                                    |
| `X`            | Clear the history (`y` confirms)                    |
| `Esc`          | Clear the search and the collection filter, then close |
| `'` / `q`      | Close the overlay                                   |

The title counts what shows (`(3 of 120)`). An entry from before this
version has only its method and URL, which is what `Enter` loads; a
body cut at the cap says so in the status line. The search runs over
the URL as the list shows it (secret query values masked).

From the shell, `kl http history [-n 20] [query]` lists the sends and
`kl http history show <id>` prints one (request headers and body, the
status, response headers and body). Both mask secrets the way `kl http
show` does: the credential headers (`Authorization: Bearer ********`
keeps its scheme, `Cookie`, `Set-Cookie`) and any header named like a
secret, a secret query value (`?api_key=********`), and in a JSON body
every field named like a secret (`"session_token": "********"`, in
place - the body keeps its layout and key order); another body (a form)
and a search match's snippet get the free-text rule (`password=********`).
`--reveal` shows everything. `--json` adds `"masked": true` when
something was hidden, and a stderr line says so.

`kl http show <path>` (the request as a send would put it on the wire)
masks the same way: the values of secret profile / collection vars
wherever they appear, the credential and secret-named headers, secret
query values, and the body by `history show`'s rule - a JSON body's
secret-named fields in place (`"password": "********"`, layout kept), a
form or other text body by the free-text rule (`client_secret=********`).
`--reveal` shows it all; the `--json` object carries `"masked"`, and
`edit` - the request unresolved and masked, the form `send --edit -`
reads back (see One-shot edits from the shell, above). `kl
http curl` and `kl http code` are not masked: like `yc` / `yC` they
print a command that sends the request, secrets included.

## Saving / persistence

| Key | Effect                                                      |
| --- | ----------------------------------------------------------- |
| `S` | Save the currently-loaded request (method, URL, headers, params, body, scripts, settings) to its collection |

KV tables used (in `~/.kludge/kludge.db`):

| Table              | Holds                                              |
| ------------------ | -------------------------------------------------- |
| `http/collections` | Per collection: `{ name, vars, auth, headers, folder_settings: { <folder>: { auth, headers, vars } }, folders, linked_path, requests: [{ folder, source_path, source_hash, asserts, examples, ... }] }` |
| `http/providers` | Per provider (key = its name): `{ v: 1, name, body, header (the request's own security_context, or null), saved_at (unix s) }` - the providers checkbox's entries |
| `http/history`     | Per send: `{ ts, method, url, status, elapsed_ms, size_bytes, request_name, collection, request, response: { status_text, headers, body_cut } }` (cap 1024) |
| `http/history_body` | Per send (same key): the response body, cut at `[http] history_body_kb` |
| `env/profiles`     | The profiles (shared; see [profiles.md](profiles.md)) |

The pre-profile `http/envs` rows were merged into the profiles' `[http]`
part once, on the first start of the version that introduced them, and
are deleted on the next start since v3.11.

Old per-request entries from earlier kludge versions are migrated into a
synthetic `default` collection on first read.

## Yank chord

Anywhere in the HTTP tab except the response pane (where `y` / `Y` /
`yh` copy the response, see [The body view](#the-body-view)):

| Key   | Yanks to clipboard                          |
| ----- | ------------------------------------------- |
| `Y`   | Full URL                                    |
| `yy`  | Same as `Y`                                 |
| `yh`  | Host (with port if present)                 |
| `yp`  | Path (with leading slash)                   |
| `yq`  | Query string (no leading `?`)               |
| `yc`  | The request as a `curl` command ([Curl import](#curl-import)) |
| `yC`  | The request as code: a picker ([Copy as code](#copy-as-code)) |

The status line confirms each yank (`yanked host · api.example.com…`)
and reports empty pieces (`yank query: nothing to copy (URL has no
query)`).

## Copy as code

`yC` (anywhere but the Collections tree, the response pane's `y` chord
too) opens a picker - `fetch (JavaScript)`, `Python requests`,
`HTTPie`, `Go net/http`, `Rust reqwest (blocking)` (`j` / `k` `Enter`,
or `1`..`5`) - and copies the request as that code, rendered from what a
send would put on the wire: `{{KEY}}` resolved (secrets included - it is
code to run), path params filled, the inherited headers, the auth as
headers (Bearer, Basic, API key, an OAuth token; AWS SigV4 signed at the
copy, so its `x-amz-date` is now), the jar's cookies, the body by kind
(text, form pairs, multipart parts with files by path). Digest and NTLM
need a round trip: Python gets `HTTPDigestAuth` / `HttpNtlmAuth`
(requests-ntlm), HTTPie `--auth-type=digest` / `ntlm`, the others a
comment.

## Request tabs

Several requests can be open at once, in the strip above the URL bar:

```
 1 GET list users   2 POST create user+   3 GET /health   gt/gT tabs | x close
```

| Key                 | Action                                           |
| ------------------- | ------------------------------------------------ |
| `Enter` / `o` / `l` (sidebar) | Open the request in a tab: the one it is already in, the active tab if it is blank, else a new one (at most 12) |
| `gt` / `gT`, `}` / `{` | Next / previous tab (wrapping)                 |
| `x`                 | Close the tab; with unsaved edits it asks first (`y/n`). The last one resets to blank |

`+` marks a tab with unsaved edits (`S` saves) and `+!` one whose
request another window saved since your edit (see [Saving and other
windows](#saving-and-other-windows)). The response, its view,
the sub-tabs and the cursors belong to the tab, and a send that finishes
in a tab you have left is merged in the background. A chip shows the
request's name, or the URL's path for an unsaved request. When the
strip is wider than the pane it scrolls to keep the active tab in view
(`<` / `>` say there are more).

The strip is per session and is saved for the directory the session
started in (`http/tabs`, like the Editor's auto-workspace): the
requests, their order, the active one, and each dirty tab's unsaved
working copy. It is written when the strip changes, two seconds after
you stop typing, and when the session ends; a new session started in
the same directory opens with it. A request deleted in the meantime is
dropped (its unsaved copy, if any, stays as an unsaved tab).

### Saving and other windows

Every window (every attached `kludge`) shares the collections, but a
request tab's edits are that window's alone until `S` saves them. So:

- **An unsaved edit stays in this window.** While the tab in front has
  one, the request pane's border says ` unsaved - S saves ` (yellow), the
  chip ends in `+`, and a send says `sent unsaved edits - S saves them
  for every window` - the request went out with your edits, but no other
  window has them.
- **A save reaches every window.** `S` says `saved - every window has
  it now`. Another window with that request open and no unsaved edits of
  its own takes the saved request at once (status `<collection>/<name>
  reloaded: saved in another window`), in the tab in front and in the
  tabs behind it; its response, sub-tab and cursors stay. Its next send
  uses what you saved. An import that replaces a request is a save like
  any other.
- **Your unsaved edit is never overwritten.** If the other window saved
  the request while this one has unsaved edits (or a body editor open),
  the tab keeps your copy, its chip says `+!` and the border says
  ` saved in another window since your edit - S overwrites it `. `S`
  then saves your copy over theirs (and their window, clean, follows
  yours); closing the tab (`x`, `y`) drops your copy.
- **A request deleted or renamed in another window** leaves your tab as
  an unsaved draft: the fields stay, the chip shows the URL's path with
  `+`, and `a` in the sidebar saves it as a new request.

### Opening a request from the shell

```sh
kludge --tab http --request api/users/list            # or -t h
kl http open "api/users/POST /v1/items" --profile qa  # the same
```

Both start a new session (attaching to the server, starting it if
needed) with the HTTP tab in front and the saved request open in its
request tab - the state `Enter` on it in the sidebar gives, the tree
unfolded to it. The path is `collection/folder/name`, resolved as `kl
http show` resolves it (exact, then any case; a request's name may hold
a `/`). `--profile` pins the tab's HTTP profile for that session, as
the palette's "Set HTTP profile..." does (the status row shows
`profile:<app> http:qa`). Nothing is sent or saved.

The tab opens even when something is not found, and its status line
says what: ``open: no request `nope` in api (there are: users/list,
...)`` (the same candidates `kl http show` prints), or ``open: no
profile `qa2` (there are: local, dev, qa, ...) - nothing pinned``; both
together are joined with ` | `. A found request reads `opened api/users/list`.

`--request` and `--profile` only go with the HTTP tab: `kludge --tab
git --request x` prints one `kludge: --request needs the http tab ...`
line and exits 2, as does any other `--tab` usage error. `kl http open`
with no path prints `http open: missing an argument` and its usage, exit
2. The shell completions offer the request paths after `--request` and
`kl http open`, and the profiles after `--profile`.

## Help overlay

`?` from anywhere in the HTTP tab brings up a sectioned reference of
every HTTP-tab keybinding, opened on **Here: <area>**: the keys
of where you are - the Collections tree, the Profiles list (`Enter app
s http-only = follow n new l edit`) or grid, the URL bar, the request
pane (by sub-tab and body kind, then the keys every area answers), the
response, the body editor, a prompt, a field being edited, the runner
results. While a field types, `?` is text: use `F1` or `<leader> ?`.
