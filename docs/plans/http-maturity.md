# HTTP tab maturity

## Goal

Bring the HTTP tab up to the everyday feature set of Bruno: import
collections (Bruno folders first), clone / rename / move requests,
several requests open at once in a tab strip, arrow-key and `[`/`]`
navigation between areas, real editors for JSON and script sections
(2-space formatting, paste, basic vim editing), a full-size response
view with search and copy, and linked collection folders that refresh on
a key (or watch).

## Design

- **Import.** `kludge http import <path>` and `I` in the Collections
  sidebar. Formats: Bruno collection folders (`bruno.json`, `*.bru`
  requests, `environments/*.bru` → profiles' http section), Postman
  v2.1 JSON, OpenAPI 3 (one request per operation, examples as bodies).
  A Bruno folder can be imported as a **link**: the collection remembers
  its path, `R` re-reads it (adds / updates / removes requests, keeps
  kludge-side history), and `[http] watch_linked = true` uses the
  existing `notify` watcher to refresh automatically with a status
  note. Unlinked import copies once.
- **Collection tree operations.** `c` clone request (name prompt,
  `copy` suffix default), `r` rename (compact one-field form), `m` move
  to another folder (picker), `d` delete with confirm, `n` new request,
  `N` new folder, `J`/`K` reorder within a folder, `y`/`p` copy and
  paste a request between collections, `E` export a collection to a
  Bruno folder.
- **Navigation.** `Left`/`Right` (and `h`/`l`) move between the sidebar,
  the request pane and the response pane; `Up`/`Down` (and `j`/`k`)
  move within; `[`/`]` cycle the areas the same way; `Tab`/`S-Tab`
  switch sub-tabs (Params / Headers / Body / Auth / Scripts) inside the
  request pane. No key that captures typing changes meaning while a
  field is being edited.
- **Request tabs.** Opening a request adds it to a strip above the
  request pane; `gt`/`gT` (or `]t`/`[t`) switch, `x` closes, dirty
  marker `+`, up to 12 open, restored with the session. The response
  pane belongs to the active request tab.
- **Editors for JSON and code.** Body (JSON / text / GraphQL), scripts
  and any multi-line field open in the shared vim `Buffer` (the Notes /
  Settings raw-mode pattern) with the file grammar for highlighting;
  `=` reformats JSON with 2-space indent (`serde_json` pretty), paste
  works, `:w` applies back to the request, invalid JSON is flagged with
  the position but still saved as text. Single-line fields keep the
  compact form.
- **Response view.** `f` toggles full-size (the response takes the
  whole tab, `f`/`q` back); JSON responses are pretty-printed with
  2-space indent and foldable (`za`, `zM`, `zR`) with the same fold
  model as the editor; `/` search with `n`/`N` and match count; `y`
  copies the selection or the current line, `Y` the whole body, `yh`
  the headers; `o` opens the body in the Editor tab as a scratch buffer;
  `s` saves the body to a file (path prompt). Large bodies (> 2 MB)
  are windowed like the review view, never materialised as lines.
- **Everyday extras (third pass).**
  - **cURL both ways:** `yc` copies the request as a `curl` command
    (secrets substituted, profile vars resolved); pasting a `curl`
    command into the URL field, or `kludge http import --curl`, creates
    a request.
  - **Inheritance:** a collection or folder carries its own auth,
    headers and vars; requests inherit unless overridden, shown dimmed
    in the request pane with `(from <folder>)`.
  - **Assertions and a runner:** an `Assert` sub-tab with one line per
    check (`status == 200`, `body.items[0].id exists`, `headers.x-id
    matches ^\d+$`, `time < 500ms`); `Enter` on a folder or collection
    runs every request in order with a pass/fail table and total time,
    off the render path, cancellable with `Esc`; results kept per run.
  - **Response tools:** a JSON path filter line (`.data.items[0]`)
    narrows the pretty view; `x` on a JSON value extracts it into a
    profile var (prompt for key and section); `e` saves the response as
    a named example on the request, `E` diffs the current response
    against an example (review-view renderer).
  - **Streaming:** chunked and SSE responses render as they arrive with
    an elapsed counter and `Esc` to stop.
  - **Scripts stay external.** Pre/post scripts keep running through
    the `node` / `python` on `$PATH`; no embedded engine. The buffer
    editor gives them the JS / Python grammar, and the active profile's
    env section is in their environment. Assertions and `x` extract sit
    beside scripts for the cases that don't need one.
  - **Per-profile connection settings:** timeout, follow-redirects,
    proxy and TLS verify live on the profile's http section as
    reserved keys (`_timeout_ms`, `_proxy`, `_tls_verify`, `_redirects`).
- **Rules held.** ASCII only (both guards); all I/O (import, refresh,
  watch events, send) off the render path and merged in `poll`;
  per-session tab strips and cursors; collections remain shared rows;
  no Ctrl/Alt.

## Files

- `crates/kludge-tab-http/src/import/{bruno,postman,openapi}.rs` (new),
  `src/tree.rs` (tree ops), `src/tabs.rs` (request strip),
  `src/response.rs` (full-size view, folds, search), `src/lib.rs`
  (navigation, editors via `kludge_buffer::Buffer`), `Cargo.toml`
  (`notify` — already in the tree via the coder index).
- `crates/kludge-core/src/main.rs` (`kludge http import`),
  `crates/kludge-tab-http/CLAUDE.md`, `docs/guides/http.md`, README,
  CHANGELOG.

## Tests that must pass

1. Bruno folder import: a fixture collection with two folders, three
   requests (GET with params, POST JSON body, one with auth) and an
   environment file → the tree, bodies, headers and the profile's http
   vars match; re-import of a linked folder after editing a `.bru`
   updates that request only and keeps its kludge history.
2. Postman v2.1 and OpenAPI 3 fixtures import with the expected request
   count and methods.
3. Clone / rename / move / reorder / delete produce the expected tree
   and persist; `y`/`p` copies a request between collections.
4. Navigation: `Right` from the sidebar lands on the request pane,
   `Right` again on the response, `Left` back; `]`/`[` cycle the same;
   `Tab` switches sub-tabs; an editing field swallows arrows.
5. Request tabs: open three, `gt` cycles, `x` closes the active one and
   the response pane follows, the strip is restored from the session.
6. Editors: a body of `{"a":1,"b":[1,2]}` after `=` is 2-space pretty;
   paste of multi-line JSON lands intact; invalid JSON is saved and
   flagged with a position.
7. Response: `f` fills the tab; a 5k-line JSON is foldable and windowed
   (row builder count ≤ window); `/` finds and `n` steps; `y`/`Y`/`yh`
   copy the right text; `o` opens a scratch buffer in the Editor.
8. Linked folder refresh: `R` after a file change updates the tree; with
   watch on, the change is merged via `poll` without a key.
9. Glyph guards with the new screens (sidebar Profiles + Collections
   ops, request strip, full-size response, search) and the Clear scan.

## Measurement

Release probes: Bruno import of 200 requests under 200 ms; opening a
2 MB JSON response full-size under 50 ms and scrolling at ≤ 1 ms per
frame; `R` refresh of a linked 200-request folder under 100 ms.

## Builder brief

Three runs (the third: cURL, inheritance, assertions + runner, response
tools, streaming, per-profile connection settings — tests: cURL
round-trip, inherited auth reaches the sent request, a 3-request folder
run yields a pass/fail table, `x` extracts into a var, SSE fixture
renders incrementally, `_timeout_ms` is honoured). The first two: (1) import + tree ops + linked refresh/watch + `kludge http
import` (tests 1–3, 8, 9-part); (2) navigation, request tabs, editors,
response view (tests 4–7, 9-part, measurements). Each: read `CLAUDE.md`,
`crates/kludge-tab-http/CLAUDE.md`, `crates/kludge-buffer/CLAUDE.md`,
`crates/kludge-tab-api/CLAUDE.md`, this plan; do not commit; tree rules
(single writer, no tree-reverting git commands, no `cargo fmt` without a
path); no live binary. Docs per run: `crates/kludge-tab-http/CLAUDE.md`,
`docs/guides/http.md`, README HTTP section, help rows, CHANGELOG
`[Unreleased]`. Report: files, the design as built, per-test results,
measurements, deviations, unverified.
