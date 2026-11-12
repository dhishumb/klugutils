# HTTP: import from a link, auth in `send --edit` (7.7.0)

Asked by Pluck (pluck-a2) for the owner; the contract below was sent to
Pluck 2026-11-11 and is what Pluck builds against - change a name only
with a message to Pluck first.

## A. `kludge http import <url>`

`kludge http import <url> [--preset <PREFIX> | --token -] [--profile <p>] [--json]`.
An argument starting `http://` / `https://` is a URL; anything else is
the existing path import (unchanged).

**Fetch and discover** (in the CLI process; reqwest, the crate's
existing client stack, `[http]` connection settings of `--profile`
(`Conn::resolve`), default `[profiles] active`):

1. GET the URL. A body that parses (JSON, else YAML) with a top-level
   `openapi` starting `3.` is the definition.
2. A top-level `swagger` (2.x): exit 1, `kludge: http import: <url> is
   Swagger 2.0 (only OpenAPI 3 is imported)`.
3. HTML: the definition's address from the page - Swagger UI
   (`url: "..."` / `url: '...'` in the inline `SwaggerUIBundle({...})`
   config, `urls: [{url: ...}]` first entry; FastAPI writes
   `url: '/openapi.json'`), ReDoc (`<redoc spec-url="...">`,
   `Redoc.init("...")`), resolved against the page URL. Fetch it and go to 1.
4. Else the same origin's `/openapi.json`, `/v3/api-docs`,
   `/swagger.json`, in order, first that is OpenAPI 3 wins.
5. Nothing: exit 1 naming what was tried.

A 401 / 403 at any step: exit **3** (new, documented in `cli_out`'s
contract as "needs auth"), one stderr line `kludge: http import:
<that url> answered 401 - retry with --preset <PREFIX> or --token -`.
`--preset`: the preset's token through `token_preset_headless`'s path
(cache, else fetched; never printed). `--token -`: one line of stdin
(trimmed; a terminal stdin refused, exit 2, the `stdin_query` wording
pattern). Sent as `Authorization: Bearer` on every fetch of this
import, same origin only. Never saved, never logged, never in a
`Debug`.

**Collection**: the existing `import/openapi.rs` parser (extend, don't
fork). Name `info.title`. Collection var `BASE` = `servers[0].url`
resolved against the definition URL (relative -> absolute; none -> the
definition's origin); request URLs `{{BASE}}<path>` (a profile `BASE`
still wins - the vars order). Folders from each operation's first tag.

**Re-import updates**: the collection records its source - a new
`Collection::source_url` (serde default, skipped when empty) = the
definition URL fetched. An import whose definition URL equals an
existing collection's `source_url` merges into it like `merge_linked`:
an operation keyed by (method, path template) updated / added /
removed; requests not from the spec (no op key) kept; collection vars
(BASE refreshed only if it still equals the old server value), auth,
headers, folder settings kept. First import: name made unique (`
(2)`). Goes through the server when one runs (a new `ClientMsg`
variant or the existing import message carrying the fetched text +
source; protocol bump) - the fetch itself stays in the CLI.

**`--json`**: `{collection, source, definition, created, requests,
added, updated, removed, kept, paths}`; `paths` = every request's
`path` exactly as `kl http ls --json` prints it. Text mode: `imported
<collection> from <definition>: N requests (+a ~u -r, k kept)`.

## B. `send --edit -` gains `auth`

`{"auth": {"preset": "<PREFIX>"}}` or `{"auth": {"bearer": "<token>"}}`;
omitted or `null` = as saved. Refused (exit 2, `request_edit::problem`
wording, nothing sent): another key, both keys, an empty value, a
bearer containing `MASK`, a non-object. An unknown preset: exit 2
naming the presets. Applied in `apply_edit`: the effective auth
(inherited included) is replaced for this send by a preset auth / a
Bearer auth; an `Authorization` header from the saved request or the
edit is overridden. Nothing saved; history records what was sent
(masked as always). `RequestEdit`'s hand-written `Debug` never shows
the token.

## C. `show --json`'s `edit.auth`

`{"type", "preset", "from", "token"}`: `type` one of `none bearer basic
api_key oauth2 digest ntlm awsv4` (Inherit resolved, explicit names -
not AuthKind's serde names); `preset` the effective preset prefix or
null; `from` `request` / `folder <path>` / `collection <name>`
(`inherit::auth_origin`); `token` `"********"` when a literal bearer /
OAuth access token is stored, else null - never the value, `--reveal`
or not. `edit.auth` is output only: echoing it back in `--edit` is
accepted only as `null`/omitted semantics? No - `--edit` takes only
the two forms in B; Pluck sends `auth` only when the user picks one.

## D. The tab

A one-shot "send with auth..." picker in the HTTP tab (a lowercase key
free in the request / URL panes - pick one, add it to the Here tables
and help): rows `as saved (<current>)`, each discovered preset, `paste
a token...` (a masked one-line input). The choice applies to the next
send only, through the same code as B. Nothing saved.

## Tests

- discovery: a `test_support::serve` fake with a FastAPI-like `/docs`
  page + `/openapi.json`; a ReDoc page; a bare spec URL; the fallback
  list; Swagger 2.0 refused; a 401 -> exit 3 line; `--token -` sent
  as Bearer and never written anywhere (store scan for the token
  string); `--preset` through a fake token endpoint.
- re-import: same URL twice = one collection; a changed op updated, a
  removed one gone, a hand-made request and the vars kept; `--json`
  fields and `paths` == `http ls` paths.
- `--edit` auth: both forms on the wire, every refusal, masked
  history, the `Debug`.
- `show --json` `edit.auth` for each kind, inherited from a folder, a
  preset, the token masked under `--reveal` too.
- the tab picker: one-shot, nothing saved; glyph guard screen.
- completions / `--help` / CLAUDE.md rows (root + kludge-tab-http).
