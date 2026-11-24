# Flows get their own section (Kludge 8.9.0, Pluck 3.37.0)

## Goal

The user, 2026-11-24: "when we do flow imports. it is importing correctly.
however it is saving it as part of http calls in the database. that is
incorrect. it should be similar to providers in its own section. when i
select excuteflow or preview i should be asked which flow and shown a list
and then when i choose we use flowid from the variables and populate body
and headers. currently it just shows as a item in the http call list."

The proposal, which the user approved: a Flows section of its own, like
Providers, in both Kludge and Pluck. Choosing executeflow or preview
always asks which flow from a list, then fills FLOWID, body and headers. A
curl import of a flow never becomes a request. A command finds flows that
were already saved as requests and moves them into Flows, showing you
first and taking a backup.

## Design

Today (8.8.0 / 3.36.0), flows are `http/entries` rows (`entries.rs`),
keyed `<collection>\x1f<name>`, holding `vars.FLOWID`, body and headers.
They are shown only *under* a request: Pluck turns every request of the
collection into a level, and the Kludge TUI reaches them with `n` on an
open request. After an import, Pluck jumps to the matched request.
`kludge http import <file>` (Pluck's "Import file…") and an unmatched curl
create real requests.

1. **Storage stays `http/entries`**, so no format change and no data
   migration. A flow is still tied to its collection, because its
   collection's variables and requests are what it fills.
2. **Targets** are found by URL, as `runprovider` is: the requests of the
   flow's collection whose URL uses one of the flow's vars (`applies_to`,
   `entries.rs:132`). In the user's cfaas collection those are executeflow
   (`executeFlow/{{FLOWID}}`) and previewWorkflow
   (`previewWorkflow/{{FLOWID}}`).
3. **New CLI**, in the same style as `providers`:
   - `kludge http flows [filter] --json` →
     `[{name, collection, flowid, targets:[path…], saved_at}]`, across all
     collections, with no body;
   - `kludge http flows show <collection> <name> [--reveal] --json`
     (as `entries`, one row);
   - `kludge http flows targets <collection> <name> --json` →
     `[{path, name, method, url}]`;
   - `kludge http flows delete <collection> <name>` (the existing entry
     delete);
   - `kludge http flows adopt [--dry-run] --json`, described in Design 6.

   `http entries …` stays as an alias, because Pluck 3.36.0 and older
   still call it. Help, completions and `VERBS` are updated. Writes go
   through the server when one is running, as entries do today. Add a
   protocol bump only if a new write needs one.
4. **Import:** a curl whose URL matches a flow target pattern is always
   a flow, even through `kludge http import <file>` and when the
   collection's request cannot be matched.
   - The flow is placed in the collection that holds a request with that
     target pattern, if exactly one does.
   - Otherwise the import fails with a clear message listing the
     candidate collections. It never quietly makes a request.
   - The pattern is any URL whose path ends in `executeFlow/<id>` or
     `previewWorkflow/<id>`. Keep it as a small table in `curl_match.rs`,
     next to the existing matching code.
   - A plain request stays a request.
5. **The Kludge TUI:**
   - **A Flows block** in the sidebar, above or below Providers. It is
     modelled on `providers.rs` (`render_providers`, `lib.rs:5893`).
     Enter on a flow asks which target (executeflow or preview); a single
     target is chosen directly. The request then opens with the flow
     applied.
   - **Opening executeflow or preview** from the tree (any request with
     flows) opens the flow picker (`entries_picker.rs`) straight away. It
     lists "As saved" first, then the flows. Enter applies one, Esc means
     as saved.
   - After a TUI curl import of a flow, the Flows block selects the new
     flow instead of the tree's request.
6. **Adopt:** `kludge http flows adopt`.
   - It finds saved *requests* whose URL is a flow target with a literal
     id (`executeFlow/<literal>` or `previewWorkflow/<literal>`) in a
     collection that also has the `{{FLOWID}}` request.
   - `--dry-run` lists what would move: `{request, collection, flow name =
     the id, flowid}`.
   - Without it, it first makes a store backup (Kludge's existing backup
     path, the same one `db unlock --keep-rollback` and upgrades use), then
     saves each as a flow (FLOWID = the literal, body, headers less the
     never-stored ones). It reads each flow back and compares it, and only
     then deletes the request.
   - It is idempotent. It never touches a request whose flow name already
     exists with a different body; it reports it and skips it.
   - The TUI offers it once, as a dim line in the Flows block ("3 flows
     are saved as requests: press a to move them") when there are any.
7. **Pluck:**
   - **The HTTP top menu gains a Flows row**, after Providers. It lists
     `http flows --json` as `name · collection · FLOWID`. Enter on a flow
     works like a provider: when there are several targets, a level asks
     which, then Edit and send opens for that target with the flow applied
     (`http show <path> --entry <n> --json`). Ctrl+Enter sends. Ctrl+s
     saves the body back to the flow, if the existing provider-save
     equivalent exists for entries; otherwise it is left out. Ctrl+Backspace
     twice deletes.
   - **Collections:** Enter on executeflow or preview (any request with
     flows) goes to the level that lists "As saved" plus its flows, which
     is today's level. The other requests in the collection are no longer
     made into levels just because the collection has flows (stop
     `flows_known` from marking every request).
   - **After an import,** a flow lands in Flows with the new flow selected
     (`form_imported`, `app.rs` 4357-4400), not on the request.
   - **"Import file…"** with a flow curl goes through the flow import.
   - Pluck reads `http flows` when Kludge is 8.9.0 or newer, and falls
     back to today's behaviour with an older Kludge (the version check
     Pluck already does).
8. **Docs:**
   - **Kludge:** CLAUDE.md, `crates/kludge-tab-http/CLAUDE.md`,
     `docs/guides/http.md`, CHANGELOG 8.9.0.
   - **Pluck:** USER_GUIDE, DEVELOPER, CHANGELOG 3.37.0.
   - Fix `pluck/scripts/live-kludge-flows.sh`'s old default path
     (`~/source/rust/kludge` becomes the monorepo's `products/kludge`).

## Files

- **Kludge:**
  - `crates/kludge-tab-http/src/{entries.rs, headless.rs,
    import/curl_import.rs, import/curl_match.rs, import/mod.rs,
    curl_import_form.rs, entries_picker.rs, providers.rs (pattern only),
    lib.rs, tree.rs, help.rs}`, plus a new `flows.rs` if it is cleaner;
  - `crates/kludge-core/src/http_cmd.rs`;
  - the server and IPC, only if needed;
  - tests and fixtures (`tests/fixtures/live-cfaas.postman.json`).
- **Pluck:** `src/sources/http/{mod.rs, edit.rs, form.rs, tests.rs}`,
  `src/sources/kludge/{mod.rs, parse.rs}`, `src/app.rs`, testdata, docs.
- `klug.toml`: the kludge pin v8.9.0 and the pluck pin v3.37.0. Pluck
  3.36.0 is already pinned and not yet installed. This one supersedes it in
  the same update.

## Tests that must pass

**Kludge:**
- `http flows --json` lists flows across two collections, with their
  targets.
- `flows targets` gives executeflow and previewWorkflow for the cfaas
  fixture.
- A curl for `executeFlow/<id>` through `http import <file>` becomes a
  flow, not a request.
- An ambiguous collection fails with candidates, and nothing is saved.
- **adopt:**
  - the dry-run lists, and changes nothing (the store is byte-identical);
  - the real run takes a backup, moves, reads back, then deletes the
    requests;
  - a second run does nothing;
  - a conflicting name is skipped.
- **TUI:**
  - opening executeflow opens the picker;
  - Enter on a flow in the Flows block with two targets asks which one;
  - after an import, the new flow is selected.
- `http entries` still works, as the alias.
- The workspace `cargo test`, clippy `-D warnings` and fmt are clean, plus
  Kludge's own required scripts (see its CLAUDE.md).

**Pluck:**
- The Flows row lists the fixture's flows.
- Enter with two targets asks which, then Edit and send has FLOWID, body
  and headers applied.
- In Collections, only requests with flows are levels.
- An import lands on the flow in Flows.
- With an older Kludge (the version check), Pluck falls back.
- `cargo test`, clippy and fmt are clean.

## Measurement

Tests on fixtures and scratch stores.

**Noise:** never talk to the user's Kludge server (pid 63624) or its
socket, and never open the real store. Scratch Kludge runs use a debug
build with `KLUDGE_TEST_DB_KEY=6b6c756467652074657374206b6579202d206e6f742061207365637265742121`,
and an isolated HOME, `XDG_RUNTIME_DIR`, `KLUDGE_DB_PATH` and
`DHISHUMB_RECOVERY_PUB`. Never start a Pluck daemon outside an isolated
`PLUCK_HOME` and HOME.

## Builder brief

Implement Design 1-8 in worktree `~/source/rust/kw-flows` (branch
`flows-8.9.0`), products `products/kludge` and `products/pluck`. Leave it
uncommitted. Read `products/kludge/CLAUDE.md` and
`crates/kludge-tab-http/CLAUDE.md` first and follow them. Do Kludge first,
then Pluck against the debug Kludge.

**Rules:** the Noise list above.

**Report:**
- the files changed;
- the gates, with counts, for both products;
- each test above, by name;
- the exact new CLI JSON shapes;
- anything you changed from the plan.
