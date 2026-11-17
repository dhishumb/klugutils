# Pluck 3.31.0: a provider opens editable, and can be saved

## Goal
The user (2026-11-16): "kludge has access to providers which i run through pluck. they work sort of similarly as flows. the providers once saved are fetched from sqlite. can it also get similar treatment where if i load a provider and edit it. it can be saved if i choose to".

Today, Enter on a provider shows its body read-only (`http providers show`), and Ctrl+Enter sends the runprovider request with it (`send <runprovider> --provider <name>`). Two things are missing:
- editing the body before sending;
- saving the edited body as the provider's entry, the one Kludge then fetches from its store.

Kludge's TUI can save an entry (`s` on a provider row, `http/providers` tree, `ProviderEntry { v, name, body, header, saved_at }`). Its CLI cannot, so Kludge needs one new verb.

## Design
### Kludge 8.4.0: `http providers save` (Kludge's session builds it)
1. **The verb:** `kludge http providers save <name> - [--profile p] [--json]`.
   - The body is read from stdin, never argv, where `ps` sees it.
   - It writes the `http/providers` entry for `<name>`, exactly as the TUI's `s` does. `saved_at` is now.
   - The `header` field keeps the existing entry's header. A new entry has none, so the collection's applies.
   - `{{KEY}}` placeholders are stored as typed, not resolved.
   - **Why:** this is the one write Pluck needs, and it reuses the TUI's own format, so the TUI's `[x]`, `providers show` and `send --provider` all read it unchanged.
2. **Name check:** `<name>` must be one the providers verb lists (Valkey) or one that already has an entry. Otherwise exit 1, `provider <name>: not a provider`.
   - An empty body is exit 2.
3. **With a server running,** the write goes through it, as `entries delete` does, so an open HTTP tab sees the entry (its `[x]`) without `r`.
4. **Output:**
   - text: `provider <name>: entry saved (N bytes)`, or `entry replaced` when one was there;
   - `--json`: `{name, saved: true, replaced, bytes}`.
   - The body is never echoed.
5. **Usage:** `providers --help` and `http --help` list it.

### Pluck 3.31.0
1. **Enter on a provider row opens Edit and send** for the runprovider request, with the body filled from `providers show <name> --json`. Method, URL, headers and Auth come from `http show <runprovider> --json`'s `edit`, as for a request.
   - The form's title names the provider and where the body came from: `provider-001 · body from the saved entry` (or `the schema`).
   - **Why:** the same rule as 3.30.0. Enter shows it ready to edit, and Ctrl+Enter sends.
2. **Ctrl+Enter sends** `send <runprovider> --provider <name> -i --json --edit -`. The patch holds only what changed, as for a request.
   - Kludge fills the provider's body (and the entry's header) first, then applies the edit (`send_edited_headless`), so a changed body wins.
   - Left alone, the patch is `{}`, which is exactly today's Ctrl+Enter.
   - Sending never saves.
3. **Ctrl+s saves the body** as the provider's entry: `http providers save <name> -`, with the form's body on stdin.
   - **When an entry already exists,** the first Ctrl+s asks under the form: `Ctrl+s again replaces the saved entry for provider-001 · Esc keeps it`. Only the second Ctrl+s writes.
   - **When the body came from the schema,** one Ctrl+s saves it.
   - Only the body is saved. Changes to the method, URL, headers or Auth stay for this send, and the line after the save says so when any were changed: `saved the body; header and URL changes are not saved`.
   - After a save, the form's title reads `body from the saved entry`, and the providers rows refresh (the saved marker).
   - Kludge's error line shows under the form, which stays open.
   - **Why:** "it can be saved if i choose to". It saves only on an explicit key, never when sending, and asks before replacing an entry, since the old body is gone once it's replaced.
4. **Ctrl+d** shows the old read view: the body Kludge would fill, and where it comes from. Esc there goes back to the form with the edits kept, as for a request.
5. **Ctrl+Enter on a provider row** sends at once, as today.
6. **The runprovider request:** the existing rules hold. With none, Enter on a provider shows `NO_RUNPROVIDER`. With more than one, the picked one is used, or the row says to pick one first.
7. **Older Kludge:**
   - Before 8.4.0, the form opens and sends, but Ctrl+s says `saving a provider needs Kludge 8.4.0 (this is x.y.z)`, and the footer leaves Ctrl+s out.
   - Before 7.3.0 (no `--edit`), Enter shows the read view, as today.
8. **Hints:**
   - provider rows: `Enter open (edit before sending) · Ctrl+Enter send`;
   - the form, for a provider: `Ctrl+Enter send   Ctrl+s save body   Ctrl+d as filled   Esc back`;
   - the footer still says nothing is saved unless Ctrl+s is pressed.
   - HELP, the README, the USER_GUIDE and the CHANGELOG are updated.
9. **Flows are unchanged.** Saving an edited flow (entry) is a separate change, if the user wants it.

## Files
- **Pluck:**
  - `src/sources/http/edit.rs`: a provider mode on the form (the name, the source, Ctrl+s, the replace question);
  - `src/sources/http/mod.rs`: Enter on `Item::Provider`, `HELP`, the hints, the version gate;
  - `src/sources/kludge/mod.rs`: the 8.4.0 gate constant, if gates live there;
  - the EditSend paths in `src/app.rs`;
  - `src/sources/http/tests.rs`, plus fixtures in `src/sources/testdata/` (`kludge-8.4-http-providers-save.json`);
  - `Cargo.toml`, `CHANGELOG.md`, `README.md`, `docs/USER_GUIDE.md`.
- **Kludge (its session):** `crates/kludge-core/src/http_cmd.rs`, `crates/kludge-tab-http/src/headless.rs` and `providers.rs`, the server route, and its tests and docs.

## Tests that must pass
- **Kludge:**
  - save writes an entry that `providers show` reads back as `saved`, with that body;
  - replacing keeps the old header and reports `replaced: true`;
  - an unknown name is exit 1, an empty body exit 2;
  - with a server running, the write goes through it;
  - `--json` never contains the body.
- **Pluck gates:**
  - `cargo fmt --check`
  - `cargo clippy --all-targets -- -D warnings`
  - `cargo test`
  - `./scripts/audit.sh`
  - `cargo check --target x86_64-pc-windows-gnu`
  - `cargo check --target x86_64-unknown-linux-gnu`
- **Pluck, provider form:**
  - Enter on a provider opens View::EditSend with the provider's body and title.
  - Ctrl+Enter left alone sends `{}` with `--provider <name>`, once.
  - Ctrl+Enter after a body change sends only `body`.
  - Sending never runs `providers save`.
- **Pluck, saving:**
  - Ctrl+s on a schema body runs `providers save <name> -` once, with the body on stdin and not in argv.
  - Ctrl+s on a saved body asks first. A second Ctrl+s saves. Esc after the question saves nothing.
  - After a save, the title says `saved entry` and the rows refresh.
  - A changed header plus Ctrl+s saves only the body, and the line says so.
  - Kludge's error shows under the form, which stays open.
- **Pluck, other cases:**
  - Before 8.4.0, Ctrl+s runs nothing and shows the version line.
  - No runprovider request: Enter shows `NO_RUNPROVIDER`.
  - Ctrl+d shows the read view, and Esc returns with the edits kept.
  - Ctrl+Enter on a provider row still sends at once.

## Measurement
- **Done** means all of the above pass and, on the home Mac after install:
  - Enter on a provider, change a field, then Ctrl+Enter sends the changed body. Check with `http history` (the body as sent);
  - Ctrl+s, then `kludge http providers show <name>` reads `body from the saved entry` with the edit.
- **Hold constant:** use a scratch provider name only. Never overwrite a real entry in a live check. Kludge's fixture providers (`provider-000`…) and a scratch `KLUDGE_HOME`/store are used for tests.
- Nothing is sent to a real runprovider endpoint by a builder.

## Builder brief
Build Pluck 3.31.0 in `~/source/rust/clippro/pluck` from this plan's Pluck part.

**Read first:**
- `src/sources/http/edit.rs` (Edit and send, and the 3.30.0 notes);
- `src/sources/http/mod.rs`: `open_provider`, `provider_rows`, `provider_view`, the runprovider helpers, `HELP`, and the Kludge version gates;
- the EditSend and request-detail paths in `src/app.rs`.

Match the existing style. Header docs quote the user.

**Kludge 8.4.0 may not be installed yet.** Code against the contract above, and test with fakes and a fixture for its `--json` output.

**Constraints:**
- Fakes only in tests. Never send a real request, and never run a real `kludge http providers save`.
- Spell out key names in user text.
- The body goes on stdin, never argv.
- Bump the version to 3.31.0, add a CHANGELOG entry, and update the README, USER_GUIDE and HELP text.
- Run all gates, the Linux check included.
- Don't commit.
- Report every departure from this plan.

## As built (Kludge v8.4.0 4c6cdba, Pluck v3.31.0 fa6ffe9, 2026-11-16)
- **Kludge:**
  - The JSON is as planned.
  - Error lines start `kludge: http providers save: `.
  - A whitespace-only body counts as empty (exit 2), and so does a terminal stdin.
  - One trailing newline is dropped from stdin.
  - A name with no entry when Valkey can't be listed is exit 1.
  - The save goes through the server as protocol 25, so an older server must be restarted (`kludge server restart`).
- **Pluck:**
  - The send is `http send <runprovider> -i --json --provider <name> --edit -`.
  - Esc during the replace question keeps the entry and the form.
  - Ctrl+s refuses an empty or masked body itself.
  - An untouched body saves Kludge's own text.
  - Ctrl+d's title is "As filled".
  - 728 tests.
- **Open:**
  - The form shows a provider body unmasked, as Kludge's tab does. The user was told.
  - Nothing has been sent or saved for real yet.
- **Synced into klugutils** (b7f65a1c) and pushed.
