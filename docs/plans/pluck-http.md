# Pluck: HTTP on the main menu (3.18.0)

## Goal

"the http works great. can the response have some basic json
formatting. it is hard to read. also can i edit the request/headers when
i send? lastly kludge runs adapt which is a very customized way of
running can it be included? lastly maybe http just needs to move out of
kludge and be an http tab on the main menu" (the user, 2026-11-09).

Four things, in the order the release builds them:

1. **HTTP is its own entry** on the launcher's root, beside Kludge.
2. **A response body reads as JSON**: pretty-printed, coloured.
3. **Providers** ("adapt"): Kludge's runprovider bodies, listed, shown
   and sent.
4. **Edit and send**: a form over a saved request, sent once with the
   changes, nothing saved.

## Facts (Kludge 7.2.0 installed; 7.3.0 tagged for `--edit`)

Read from `~/source/rust/kludge/crates/kludge-core/src/http_cmd.rs`,
`kludge-tab-http/src/{headless,providers}.rs` and their tests (not
edited), and the coordinator's contract for 7.3.0's `--edit`.

- **`http send <path> -i --json`** prints the whole `SendOutcome` on
  stdout: `{"method","url","status","status_text","elapsed_ms",
  "size_bytes","headers":[[k,v]…],"body","truncated","checks":[…],
  "history_id","provider","notes":[…]}`. With `--json` the status line
  (`HTTP 200 OK  12 ms  64 B`), a provider's note, script notes and
  checks go to stderr. The body is as received (lossy UTF-8, cut at
  16 MB, `truncated`). A non-2xx status still exits 0 (no `--fail`).
- **Providers.** `http providers [filter] --json` →
  `[{"name":"provider-000","saved":false},{"name":"provider-002","saved":true}]`
  (names under `[http.providers] prefix` in Valkey; a saved entry
  marked). `http providers show <name> --json` →
  `{"name","source":"saved"|"schema"|"sample"|"text"|"empty","body"}`.
  Without the Cloud addon both exit 1 with `http providers: providers
  (needs the Cloud addon)` on stderr. `http send <path> --provider
  <name>` fills the body first; the CLI needs the runprovider request's
  path. With none, Kludge's tab says `no runprovider request open or in
  a collection - make one first (POST {{BASE}}/runprovider)`. A
  runprovider request is one whose URL's last segment is `runprovider`
  (`is_runprovider`: any case, a trailing `/`, query and fragment
  ignored).
- **`http history -n N --json`**: `[{"id","time","method","url",
  "status","elapsed_ms","size_bytes","request","profile","snippet",
  "masked"}]`, newest first.
- **`--edit -` (Kludge 7.3.0, final contract).** `kludge http send
  <path> -i --json [--provider <name>] --edit -`, one JSON object on
  stdin (`{}`: as saved): `{"method"?, "url"?, "headers"?: {"Name":
  "value"|null}, "body"?: "…"|null, "body_kind"?:
  "none|raw|json|form|multipart|graph_q_l"}`. Unknown or duplicate
  fields are an error. Method one of GET POST PUT PATCH DELETE HEAD
  OPTIONS (any case); url non-empty, one line. A header named as one of
  the request's (any case) is set in place and enabled; `null` removes
  every row of that name; a new name is appended; inherited collection
  or folder headers can be overridden by name, not removed. `body: null`
  means none; a form or multipart body takes no text. With `--provider`
  the provider fills the body first. Nothing is saved; stderr says
  `http send: edited for this send, not saved: <names>`. A value sent
  back equal to its masked form keeps the saved one; a value that holds
  `********` but is not the masked form is refused. Exit 2 on any edit
  problem, nothing sent, one stderr line `kludge: http send --edit:
  <problem>`.
- **`http show <path> --json`** gains (7.3.0) an `edit` object: the
  request as saved, `{{KEY}}` kept, masked, only its own headers:
  `"edit":{"method","url","headers":[{"name","value","enabled"}],
  "body"(null for none, absent for form and multipart),"body_kind"}`.
  The top level stays the wire form (`headers` `[[k,v]]`, all of them).
- **The global copy chord is `Ctrl+Shift+c`** (config `copy_hotkey`,
  registered system-wide), so the panel never sees it: the pretty copy
  needs another key.
- `serde_json`'s `preserve_order` is not on, and turning it on would
  reorder every `serde_json::Map` in Pluck; a `Value` round trip also
  rewrites numbers. `indexmap` is in `Cargo.lock` only for Android's
  build.

## Design

### Shape

```text
HTTP                  (root entry, after Kludge; config http_hotkey)
  Profile: local      its own profile (config http_profile)
  Collections         http ls: collections › folders › requests
  Token presets       http presets
  History             http history -n 50 --json
  Providers           http providers --json
    Runprovider request: providers/runprovider   (a picker with >1)
    provider-000 …
  Import curl         the form (3.11.0)
  Import file…        files.rs (3.9.0)
  Help                kludge http --help
```

### Decisions

1. **One tree engine, two menus.** `KludgeSource` gains `Menu::Kludge |
   Menu::Http`; HTTP is a second instance (`sources::http::HttpSource`)
   built with HTTP's top (`http::top`), answering as `SourceId::Http`,
   its actions `Action::Http(Op)`. No HTTP code is copied: the engine's
   arena, runs, details and calls are shared; what is HTTP's alone moved
   out of `kludge/` into `src/sources/http/` (the Import curl form, the
   file scan, the formatter, Providers, Edit and send). Kludge's menu
   lists no HTTP; for 3.18.0 its old place is a dim `HTTP moved to the
   main menu` row whose `Enter` opens HTTP (remove it in 3.19).
2. **Remembered state follows the move.** `http_profile` starts as
   `kludge_profile` when a config has none; `kludge_import_collection`
   becomes `http_import_collection` (the old key loads, then is dropped
   on the rewrite). Kludge keeps `kludge_profile` for Cloud. `run_places`
   had no HTTP keys. New: `http_hotkey` (empty: off; Settings ›
   Hotkeys "Show HTTP"), `http_runprovider` (by profile).
3. **A send is `--json`.** The run view is built once, when it ends
   (`http::send_view`): the status line, each header on its line, a
   blank line, the body, then Kludge's stderr notes dim (not the status
   line twice). A send has one answer, so nothing is lost by not
   streaming it. Stdout that does not parse (another Kludge) is shown
   line by line as before.
4. **The body as JSON.** When `content-type` says JSON, or the body
   starts with `{` or `[` and parses, it is pretty-printed by
   `http::json` (hand-written, see Facts: two spaces, keys in order,
   every string and number byte for byte) up to `PRETTY_CAP` (2 MB);
   larger is shown as it came with a dim note; anything else as it came.
   Pieces carry a `Tone` (key, string, number, `true/false/null`,
   punctuation) that the panel colours as a muted hue mixed 60% into
   the text colour (punctuation dim), so it reads on light, dark and a
   custom theme. The view is cut at 1 MiB (`… truncated`).
5. **Secrets stay masked.** Only what Kludge returned is formatted, and
   each formatted line goes through `cli::secret_span` as the old view's
   lines did: credential and secret-named headers, and every JSON field
   whose name looks secret (one per line now, so all of them, where the
   raw one-line body masked only the first).
6. **Copies.** `Ctrl+c` copies the body as received; `Ctrl+j` the
   pretty form. Both are real values and skip the clipboard history when
   anything was masked. `Ctrl+j` because `Ctrl+Shift+c` is the global
   copy chord.
7. **Providers.** A lazy level of names (`provider_rows`), typed text
   filtering them (the tree's own search). `Enter` shows the body
   formatted (`providers show --json`, dim "provider X · body from the
   schema" above it). `Ctrl+Enter` (on the row or in its detail) runs
   `http send <runprovider> -i --json --provider <name>`, a run view as
   any send. The runprovider request is found in the loaded Collections
   (their requests' URLs, `is_runprovider`): with one, it is used; with
   more, the first row is a picker (`Pick the runprovider request`) and
   the pick is kept per profile (`http_runprovider`); with none, the row
   is Kludge's own line and a send says it. Without Valkey or the Cloud
   addon the level is Kludge's stderr line.
8. **Edit and send.** `Ctrl+Shift+Enter` on a request (row or detail)
   opens the form (gated on `kludge --version` ≥ `EDIT`, 7.3.0, asked
   once; below it the footer says `Edit and send needs Kludge 7.3.0
   (this is 7.2.0)`). It reads `http show --json`'s `edit` object
   (never `--reveal`); the other headers are listed read-only ("Also
   sent"); a form or multipart body is read-only. The patch has only
   what changed (`{}` when nothing did), keys in the form's order; a
   changed value still holding `********` is refused in the form ("this
   field holds a secret; edit it in Kludge"), so Pluck never builds a
   reveal. A body given to a request that had none says its kind (json
   or raw). The patch goes on stdin. The form stays until the run ends:
   Kludge's exit-2 line shows under it; otherwise its run view opens
   over the request. "Nothing here is saved to Kludge: it changes this
   one send only." is in the form.

## Files

- `src/sources/http/mod.rs` (new): `HttpSource`, `top`, `history_rows`,
  `provider_rows`, `is_runprovider`, `Formatted`, `body_spans`,
  `send_view`, `provider_view`, `copy_body`; Providers' runprovider
  pick, `ask_version`, `edit_refused`, `ctrl_shift_enter`.
- `src/sources/http/json.rs` (new): the formatter.
- `src/sources/http/edit.rs` (new): `EditSend`, `Original`, `shown`,
  `patch`, the form's calls.
- `src/sources/http/{form,files}.rs`: moved from `kludge/`.
- `src/sources/kludge/{mod,run}.rs`: `Menu`, the engine's visibility
  within `sources`, the new items and payloads, `--json` sends,
  `launch_edit`.
- `src/sources/mod.rs`: `SourceId::Http`, `Action::Http`, `Span::tone`,
  `Tone`, `Source::copy_pretty`, the registry.
- `src/app.rs`: `View::EditSend` (keys, drawing, footer), HTTP's events
  and chords, `Ctrl+j`, `Ctrl+Shift+Enter`, the tones' colours.
- `src/config.rs`, `src/settings.rs`, `src/main.rs`: the keys, the
  hotkey.

## Tests

- `http::json`: indent, key order, lexemes kept, what is not JSON.
- `http::edit`: the form from the `edit` object, inherited headers, a
  fixed body; only changes in the patch; masks refused; `body: null`;
  `body_kind` for a new body.
- `http::tests` (the fake Kludge): the top and its profile, Kludge's
  moved row, collections, tokens, a send formatted, coloured and masked,
  a text body, History, Providers (list, filter, body, send), the
  runprovider pick per profile, no Cloud addon, Edit and send (the gate,
  the patch on stdin, `{}`, Kludge's refusal under the form, a mask
  never sent), and the pre-3.18 HTTP tests at HTTP's levels.
- `app::tests`: HTTP beside Kludge from the root, its hotkey, the Import
  curl form under HTTP, `Ctrl+Shift+Enter` → the form → `Esc` / send.
- `config`: the old keys load into HTTP's.

## Not verified

- No real send ran (by rule): `--json` shapes are from Kludge's code and
  tests, not a captured run; a 7.3.0 `--edit` and its `edit` object were
  not run against a Kludge (7.2.0 is installed).
- Providers against a real Valkey were not run.
- The colours were not looked at on screen.

## Asks

- Kludge: none.
