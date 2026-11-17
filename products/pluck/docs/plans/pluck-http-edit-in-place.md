# Pluck 3.30.0: a request opens editable

## Goal
The user (2026-11-13) said "when using http once i get to the point where i see the request i am trying to run, i cant edit it at run time". Asked where, they said: "i went to collections, opened a request and pressed enter and then right before ctrl enter".

Enter on a request opens a read-only "the request as sent" detail, and Edit and send (3.18.0) hides behind Ctrl+Shift+Enter. The screen where the user looks at the request before sending must be the one where they edit it.

## Design
1. **Enter on a request** (no flows) opens Edit and send directly: Auth, method, URL, headers and body, filled from `http show --json`'s `edit` object, as today.
   - Ctrl+Enter sends from it.
   - With nothing changed, the patch is `{}`, which sends as saved. So Enter then Ctrl+Enter does what it did before.
   - Nothing is saved to Kludge, as before.
   - **Why:** the place the user looks at the request is where they edit it.
2. **The old read-only view** (the request as sent: resolved values, secrets masked, Ctrl+e reveals) stays one key away from the form. The builder picks a free key and reports it.
   - Esc from that view goes back to the form, with any edits kept.
   - **Why:** it shows the resolved values; the form keeps `{{KEY}}`.
3. **Flows:**
   - Enter on a request with flows still opens its flows level.
   - Enter on a flow or on `As saved` now opens the form, filled from that flow (`http show --entry`). This is the same as Shift+Enter today.
   - Ctrl+Enter on a flow row sends with it straight away.
   - **Rule everywhere:** Enter shows the request ready to edit, and Ctrl+Enter sends.
4. **Ctrl+Enter on a request row** sends at once, as today. Ctrl+Shift+Enter and Shift+Enter keep working, as aliases.
5. **Hints:**
   - the form's footer reads `Ctrl+Enter send · <key> as sent · Esc back`;
   - the request rows read `Enter open (edit before sending) · Ctrl+Enter send`;
   - the HELP text and the docs are updated to match.
6. **Older Kludge** (under 7.3.0, no `--edit`): Enter shows the read-only view, as before.

## Tests that must pass
- **Gates:**
  - `cargo fmt --check`
  - `cargo clippy --all-targets -- -D warnings`
  - `cargo test`
  - `./scripts/audit.sh`
  - `cargo check --target x86_64-pc-windows-gnu`
- **Requests:**
  - Enter on a request opens View::EditSend.
  - Ctrl+Enter with no change sends `{}` once.
  - A changed header sends only that change.
  - The as-sent key shows the read view, and Esc returns to the form with the edits kept.
- **Flows:**
  - Enter on a flow opens the form filled from the entry.
  - Ctrl+Enter on a flow sends with it.
  - Enter on a request with flows opens the flows level.
- **Older Kludge:** below 7.3.0, Enter gives the read view.
- **Hints:** the footers show the new hints.
- **Unchanged:** Ctrl+Shift+Enter and Shift+Enter still open the form.

## Builder brief
Build Pluck 3.30.0 in `~/source/rust/clippro/pluck` from this plan.

**Read first:**
- `src/sources/http/edit.rs` (Edit and send);
- `src/sources/http/mod.rs` (`ctrl_shift_enter`, `shift_enter`, the row keys, `HELP`, `flow_keys_only`);
- the request-detail and EditSend paths in `src/app.rs`.

Match the existing style. Header docs quote the user.

**Constraints:**
- Fakes only in tests. Never send a real request.
- Spell out key names in user text.
- Bump the version to 3.30.0, add a CHANGELOG entry, and update the README, USER_GUIDE and HELP text.
- Run all gates.
- Don't commit.
- Report the key you chose for "as sent", and every departure from this plan.

## As built (v3.30.0)
- **Gates:** all pass. 721 tests; audit clean; the Windows check passes.
- **As sent:** the key is Ctrl+d. In that view:
  - Esc, Left, Ctrl+d or Ctrl+Shift+Enter return to the form, with the edits kept;
  - Ctrl+Enter sends the edited form.
- **Flows:** a flow's read view uses `http show --entry` (and `--reveal` on Ctrl+e). Its text format is unchecked against a real entry, since the home Mac has none.
- **Hints:** the footers list `Ctrl+Enter send   Ctrl+d as sent   Esc back` first, so a compact view keeps them.
