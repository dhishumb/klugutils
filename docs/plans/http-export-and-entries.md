# HTTP: export from the shell, entries on a collection (8.1.0)

Asked by Pluck (pluck-a2) for the owner, 2026-11-12. Pluck's side is
`clippro/pluck/docs/plans/pluck-flows-export-jira.md` ("Kludge 8.1.0").
This file is the contract Pluck builds against - change a name or a
shape only with a message to Pluck first.

The owner's words: "now that i have an import i need export :)" and "i
have a collection to run workflows. the endpoints are two
excuteFlow/{{flowid}} and previewFlowid{{flowid}}. i need a way to
persist something like name of flow/ flowid, requestbody and headers.
... selecting whatever would replace my FLOW_ID variable and requestbody
and append headers to token which comes from presets. uploading a curl
to this collection would just create entries for flowname and not add
anymore endpoints to collections." Export formats: Postman and curl.

Protocol 22 -> 23.

## A. `kludge http export`

`kludge http export <collection> [--format postman|curl|hurl] [--out <path> | -] [--force] [--profile <p>] [--json]`

- `--format` default `postman`. `--out` default `-` (stdout). `--json`
  needs a file (`--out <path>`): with stdout it is exit 2.
- An unknown collection: exit 1 with the names (`no collection `x`
  (there are: ...)`), the `http ls` wording.
- `--out <path>` that exists: exit 1, `kludge: http export: <path>
  exists (--force overwrites)`. Written to a temp file in the same
  directory, mode 0644, then renamed (`--force`) or hard-linked into
  place (no `--force`: never clobbers, even racing). Relative to the
  CLI's cwd.
- Stdout: the file; stderr: one line `exported <collection>: N requests,
  F folders, E entries -> <path>` (not printed for `-`).
- `--json`: `{collection, format, path, requests, folders, entries,
  vars: [names], secrets_omitted: [names]}` - `path` absolute, `vars`
  every variable name the file reads or defines (sorted, unique),
  `secrets_omitted` the names whose value was left out (sorted, unique).
- Reads the store directly (no server), writes nothing to it.

**No secret value ever leaves.** One rule for both formats
(`export::safe`): a value is secret when its key is `is_secret_key`, a
profile var is flagged secret, or a header is `is_secret_header`. Then:

| Thing | Written as |
| --- | --- |
| `{{KEY}}` in any text | kept (`${KEY}` in curl) |
| Auth by preset `P` (request's, or inherited) | Bearer `{{P_TOKEN}}`; `P_TOKEN` in `vars` and `secrets_omitted` |
| Literal Bearer / Basic password / API key value / Digest / NTLM password / SigV4 secret + session token | `{{KLUDGE_TOKEN}}`, `{{KLUDGE_PASSWORD}}`, `{{KLUDGE_API_KEY}}`, `{{KLUDGE_AWS_SECRET}}`, `{{KLUDGE_AWS_SESSION}}` (a value already `{{X}}` stays `{{X}}`); each in `secrets_omitted` |
| OAuth 2.0 auth | Bearer `{{KLUDGE_TOKEN}}` (client secret / password never written) |
| A literal secret header / query value | `{{<NAME>}}`, the name upper-snaked (`X-Api-Key` -> `X_API_KEY`); in `secrets_omitted` |
| A JSON body's secret fields | `mask_value`'s rule, the field's value replaced by `{{<FIELD>}}` upper-snaked; in `secrets_omitted` |
| Collection / folder vars, profile `[http]` vars | non-secret: name and value; secret: name, value `""`; in `secrets_omitted` |
| Scripts | kept (they are code, not values) |

The profile's vars (`--profile`, default `[profiles] active`) go out
only as names the file reads; a profile var the collection never uses
is not written.

**postman**: Postman Collection v2.1 through the existing writer
(`export/postman.rs`), run over the safe copy of the collection.
Folders are item groups, URL / headers / body as saved, collection
`variable`s as above. Each entry that applies to a request (section B)
is one `response` example on that request: `name` = the entry's name,
`originalRequest` = the request with the entry applied (its vars
substituted into URL / headers / body, its body, its headers), `code`
0, `body` "", plus `"_kludge": {"entry": "<name>", "vars": {...}}`. A
saved example (`SavedRequest::examples`) goes out as before. The tab's
`X` > Postman uses the same safe writer from 8.1.0 (it used to write
literal credentials); the Bruno / OpenAPI / hurl exports are unchanged.

**Import reads entries back**: `kludge http import <file>` (Postman) -
a `response` with `_kludge.entry` becomes an entry of the collection
(name, vars from `_kludge.vars`, body and headers from
`originalRequest` minus the request's own, the curl rule's drop list),
not an example. One entry per name; a later duplicate is skipped.

**curl**: a POSIX `sh` script.

```sh
#!/bin/sh
# kludge http export: <collection> (curl), <date UTC>
# Needs: BASE FLOW_ID JWT_TOKEN
# flow-id -> flow_id          (a name sh cannot hold, renamed)
set -eu

# flows/executeFlow
curl -sS -X POST "${BASE}/executeFlow/${FLOW_ID}" \
  -H 'Authorization: Bearer '"${JWT_TOKEN}" \
  -H 'Content-Type: application/json' \
  --data-raw '{"a": 1}'

# flows/executeFlow - entry nightly
curl -sS -X POST "${BASE}/executeFlow/1234" \
  ...
```

- Tree order; a `# <folder>/<name>` comment above each request, then one
  more block per entry that applies to it (its vars substituted
  literally, its body, its headers; secrets by the table above).
- `{{KEY}}` -> `${KEY}`; a name outside `[A-Za-z_][A-Za-z0-9_]*` gets
  every other character replaced by `_` (listed once in the header);
  `{{$uuid}}` / `$guid` / `$randomUUID` -> `$(uuidgen)`, `{{$timestamp}}`
  -> `$(date +%s)`, any other `{{$x}}` a `# unsupported: {{$x}}` comment.
- Values single-quoted (`'` as `'\''`), variables outside the quotes.
  Form bodies `--data-urlencode` per field, multipart `-F`, GraphQL as
  its JSON body.
- Digest / NTLM / SigV4: `--digest -u` / `--ntlm -u` / `--aws-sigv4`
  over the placeholder vars.
- `chmod`: 0644 like the Postman file (the user runs `sh file`).

**hurl** (added after the 8.1 contract; the flags, exits, stderr line and
`--json` shape are the other formats', `format: "hurl"`): a
[hurl](https://hurl.dev) file from the same safe copy, through
`export/hurl.rs`'s entry writer (`kl http hurl`'s) in a safe mode that
writes the copy's `{{NAME}}` credentials as they are - no
`{{kludge_token}}`-style variable.

```hurl
# kludge http export: flows (hurl), 2026-11-12 20:15 UTC
# Variables: hurl --variable BASE=https://h.test/api --variable FLOW_ID=1 --secret JWT_TOKEN=... file.hurl
#   --secret: a value the export left out; --variable: the rest (a known plain value shown)

# flows/executeFlow
POST {{BASE}}/executeFlow/{{FLOW_ID}}
Authorization: Bearer {{JWT_TOKEN}}
...

# flows/executeFlow - entry nightly
POST {{BASE}}/executeFlow/{{FLOW_ID_nightly}}
Authorization: Bearer {{JWT_TOKEN}}
X-Tenant: acme
[Options]
variable: FLOW_ID_nightly=1234
{"flow": "1234", "mode": "nightly"}
```

- The head names every variable the file reads from outside: `--secret`
  for a name in `secrets_omitted` (or `is_secret_key`), `--variable` for
  the rest, with the known non-secret value (collection, folder,
  profile) or `...`. What has no hurl form (a script, SigV4, Digest,
  NTLM, a name hurl refuses) is a `# warning:` line there and a `#`
  comment in its block.
- Tree order; after each request one block per entry that applies (the
  applies-to rule): its body and headers applied, its non-secret vars in
  that block's `[Options]` as `variable:` lines (hurl 4+). **Renamed**
  `<VAR>_<entry>`: hurl keeps a variable an `[Options]` line sets for
  every later request of the file (hurl 8.1, measured), so `variable:
  FLOW_ID=1234` would change `{{FLOW_ID}}` in every block after it. A
  secret entry var is never written; it stays a `--secret`. A request's
  own `vars:pre-request` are substituted in place (the same leak).
- Bodies as `kl http hurl` writes them: JSON as is, `[FormParams]`,
  `[MultipartFormData]` (`name: file,<path>;`), GraphQL a ```` ```graphql ````
  block with `variables`, `[BasicAuth]`, checks as `[Asserts]`,
  `vars:post-response` as `[Captures]`, `{{$uuid}}` as `{{newUuid}}`.

## B. Entries

An **entry** is a named set of values for one collection's requests:

```json
{"name": "nightly", "collection": "flows", "request": "flows/executeFlow" ,
 "vars": {"FLOW_ID": "1234"}, "body": "{...}" , "body_kind": "json",
 "headers": {"X-Tenant": "acme"}, "saved_at": 1762950000, "masked": false}
```

- `request`: the request path it was made from (curl / Postman import,
  the tab's save), or `null`. `body`: `null` = the request's own.
  `body_kind`: `send --edit`'s values (`none json text xml form
  multipart graphql`), `null` with no body. `saved_at`: Unix seconds.
- **Stored** in the encrypted store, KV table `http/entries`, key
  `<collection>\x1f<name>`, value the JSON above minus `masked`
  (`v: 1` added). Never written to a linked Bruno folder. A collection
  rename moves its entries; a collection delete deletes them.
- **Which requests an entry applies to:** a request of its collection
  whose URL (path or query) holds `{{K}}` for any key `K` of the entry's
  `vars`, or the entry's `request`. So `executeFlow/{{FLOW_ID}}` and
  `previewFlow{{FLOW_ID}}` list the same entries.
- **Names**: any text but empty, `\x1f` or a newline, 1-80 chars; unique
  per collection, any case.

**Applying one** (send, show, the tab): vars: the profile and collection
vars, then the entry's vars over them, then `--var`, then `--edit`;
body: the entry's body (and kind) replaces the saved one when it has
one; headers: each entry header replaces the request's header of that
name (any case) or is added; auth: the request's own (a preset stays).
An entry never holds `Authorization`, `Cookie`, `Host` or
`Content-Length` (refused on save).

### Verbs

- `kludge http entries <collection | path> [--json] [--reveal]` - a
  request path (resolved as `http show` resolves it, tried first): the
  entries that apply to it; a collection: all of them, by name. Rows
  `name  VAR=value ...  (N headers, body)`; `--json`: the array above.
  Secret values (vars by `is_secret_key`, headers by
  `is_secret_header`, the body's fields by `mask_value`) are `********`
  unless `--reveal`; `masked` says whether anything was. An unknown
  collection / path: exit 1. No entries: `[]` / nothing, exit 0.
- `kludge http entries delete <collection> <name> [--json]` - exit 1
  `kludge: http entries: no entry `x` in flows (there are: ...)`;
  `--json` `{collection, entry, deleted: true}`. Through the server when
  one runs.
- `kludge http send <path> --entry <name> [...]` and `show <path>
  --entry <name>`: applied as above, before `--var` and `--edit`. An
  entry that is not the collection's, or does not apply to the request:
  exit 1 (`... does not apply to flows/x (it sets FLOW_ID)`). With
  `--provider`: exit 2. `show --json` adds `"entry": "<name>"`. The
  history row is the request as sent (nothing new).
- `kludge http import --curl <cmd|-> --collection <c> [--entry <name>]
  [--replace] [--dry-run] [--json]` - **matched first** when the
  collection exists and has requests:
  1. Same method (any case).
  2. The request's URL resolved over the collection's and `--profile`'s
     vars; what is left as `{{VAR}}` captures.
  3. Path segments compared **from the right**: a literal segment equals
     (case-sensitive); a segment holding `{{VAR}}` with literal text
     around it (`previewFlow{{FLOW_ID}}`) matches by that text and
     captures the middle; a URL that starts with a `{{VAR}}` absorbs the
     curl's origin and any leading segments, uncaptured - since 8.5
     whether or not the profile resolves it (a curl from local and one
     from dev land on the same request); an origin typed out must equal
     the curl's (scheme, host, port; any case).
  4. Query: every request param whose value is `{{VAR}}` captures the
     curl's value of that name (missing: no match); a literal param must
     be equal.
  5. Several match: the one with the most literal segments, then (8.5)
     the one whose resolved origin is the curl's; still tied:
     exit 1, `kludge: http import: the curl matches flows/a and flows/b
     - pass --name to import it as a request` (no change).
  - **Match**: an entry - vars = the captures; body = the curl's body
    when it has one and differs from the request's saved body, else
    `null`; headers = the curl's minus `Authorization`, `Cookie`,
    `Host`, `Content-Length`, and minus any equal (name any case, value
    exact) to the request's own or its folders' / collection's; dropped
    names listed. Name = `--entry`, else the first captured value, else
    exit 2 `kludge: http import: the curl matches flows/x but captures
    nothing - name it with --entry`. A taken name: exit 1 `entry exists`
    (`kludge: http import: entry `x` exists in flows (--replace
    overwrites)`) unless `--replace`. No request is added.
  - **No match** (or no such collection, or `--name` given): a new
    request, exactly as today. `--entry` with no match: exit 1 `the curl
    matches no request of flows`.
  - `--dry-run`: the same decision, nothing saved, `created` / `updated`
    false, exit 0 for any match: `entry` = `--entry`, else the first
    captured value, else `null` (no exit 2 for a match that captures
    nothing), and a taken name is not checked (no `entry exists`). Pluck
    runs it first without `--entry`, asks for the name prefilled with
    `entry`, then runs it for real with `--entry`.
  - `--json`: `{"kind": "entry" | "request", collection, matched: <path> |
    null, entry: <name> | null, vars: {...}, headers: [names], dropped:
    [names], created: bool, updated: bool}` - for a request, the
    existing fields (`folder`, `name`, `path`, `created_collection`) too;
    `vars` values masked by `is_secret_key` (never `--reveal` here).
  - Stdout: `added entry nightly to flows (matches flows/executeFlow;
    FLOW_ID=1234; 1 header, body)` / `replaced entry ...`.
  - Stored through the server when one runs (the existing
    `ClientMsg::HttpCurlImport`, its reply grown - protocol 23).

### IPC (protocol 23)

- `ClientMsg::HttpCurlImport`'s `CurlImport` gains `entry: Option<String>`
  and the profile name; `CurlImported` gains the entry result (`kind`,
  `matched`, `entry`, `vars`, `headers`, `dropped`, `updated`).
- `ClientMsg::HttpEntryDelete { collection, name }` ->
  `ServerMsg::HttpEntryDeleted` / `Refused { reason }`.
- Hand-written `Debug`s name collection / entry / header names only,
  never a value (`a_curl_import_debug_never_shows_a_value` style test).
- Every session's HTTP tab reloads entries after either (the provider
  entries' path).

## C. The HTTP tab

- Under a request in the tree that has entries: nothing new in the tree
  (it stays requests only).
- In a request tab, a free lowercase key (the builder picks one not
  bound in that state; reported) opens the **entries picker** for that
  request: a top row `As saved`, then each entry `name  VAR=value ...`
  (secrets masked). `Enter` sends with it (one shot, nothing changed in
  the tab - the `w` picker's shape), `o` fills the tab with it (vars as
  request vars, body, headers; the tab marked modified, nothing saved),
  `d` deletes (`y` confirms), `/` filters, `Esc` closes.
- `s` in the picker saves the open tab as an entry: a name prompt, then
  the tab's request vars, its body when it differs from the saved
  request's, and its headers that differ from the saved request's.
  Authorization / Cookie / Host / Content-Length are left out and the
  status line names them.
- The Here table for the picker; the request pane's Here gains the key.
- No capital, Ctrl, Alt or bare-Space binding (the guards).

## Tests that must pass

- Export: a collection with a preset, a literal bearer, a secret
  header, a secret profile var, an entry, a folder - the Postman file
  and the curl script hold none of the secret values (search the text
  for each); `secrets_omitted` lists them; the Postman file imports
  back with its entries; the curl script passes `sh -n`; `--out` over an
  existing file exits 1 and leaves it; `--force` replaces; mode 0644.
  The hurl file holds none of them either, lists them in
  `secrets_omitted`, has no `kludge_*` variable, carries `[Options]
  variable:` in its entry blocks, and - with `hurl` on PATH - runs with
  its head's arguments (the entry block's value reaches only its block).
- Entries: apply order (entry over profile, `--var` over entry, `--edit`
  last); header replace by name any case; Authorization refused; the
  applies-to rule (two requests share a var; one does not).
- Curl match: the right-aligned segment rule with `{{BASE}}` resolved
  and unresolved; `previewFlow{{FLOW_ID}}`; a query capture; method
  mismatch -> request; tie -> exit 1; `--entry` with no match -> exit 1;
  no captures and no `--entry` -> exit 2; `--replace`; `--dry-run` saves
  nothing; dropped header names.
- CLI: every verb's exit codes (0 / 1 / 2), the JSON shapes above, the
  usage lines in `VERBS`, completions (`--entry` offers the names,
  `--format` the three).
- IPC: protocol 23, the Debug tests, round trips of the new messages.
- Tab: the picker's keys (`Enter` sends once, `o` fills and marks
  modified, `d` + `y`), the glyph guard, the key guards.

## Docs

`crates/kludge-tab-http/CLAUDE.md`, the root `CLAUDE.md` rows (`kludge
http export`, `entries`, `--entry`, curl import), `docs/security.md`
(the export file: a file outside `~/.kludge`, no secret value),
`CHANGELOG.md` 8.1.0 with the protocol and the tab's Postman export
change, the help reference regenerated.
