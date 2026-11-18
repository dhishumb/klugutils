# Pluck 3.32.0 and Issei 3.2.0: Stories opens with your open Jira stories

## Goal
The user (2026-11-17), once Issei's Jira token worked: "this can be more feature rich where when i land on story i see open and in progress stories and have the option of moving on from here". When asked, they explained: "it means those stories show in the list. then the flow continues as we have designed". This applies to both Pluck's Run › Stories and Issei's own story tab.

Asked about Issei: "this would require issei change as well".

The user also said: "its a or right. we can have it use this token or the api i have". Issei fetches a story with the story API or with the Jira token, as it does today. Listing your stories needs the Jira token, since the story API fetches one story by key.

## Design
### Pluck 3.32.0 (works with Issei 3.1.0; no new Issei verb)
1. **Landing on Stories lists your Jira stories.**
   - Opening Stories runs `story list --json`, as today.
   - It also runs `issei story find @me --json` on its own thread. That is every issue assigned to you that isn't done: To Do, In Progress, In Review, and so on. Jira's `statusCategory != Done` is the filter.
   - **Why:** "when i land on story i see open and in progress stories". `story find @me` is that list already, so Pluck needs no Issei change.
2. **One list.**
   - Your stored stories come first, as today: `KEY  summary`, hint `state · status`.
   - Then the Jira issues that aren't stored, newest updated first: `KEY  summary`, hint `Jira · <status> · not added`.
   - An issue that is already stored isn't listed twice; its stored row stands.
   - Then Help, as today.
   - Typing filters both groups, and the typed-key and `@who` rows (3.26.0) still come first.
   - **Why:** the rows you have started stay where they were, and the new ones follow without a level to open.
3. **The stored rows never wait for Jira.** They show at once. The Jira rows join when `find` returns, with the cursor kept on the row it was on. Each time Stories opens, the Jira rows are fetched again.
4. **Enter on a Jira row adds it** (`issei story add KEY`, as a found issue does today). Stories then lists again, and the row is a stored story, so the flow continues as designed: Enter shows it, Ctrl+Enter branches, and the rest as today.
   - **Why:** "then the flow continues as we have designed".
5. **When Jira can't be asked:**
   - Exit 3 (no Jira address or token, or Jira refused the credentials) adds one dim row at the end: `Jira: <Issei's line>`. Enter on it opens Token › Settings, the `JIRA_UNSET` place.
   - Any other failure adds one dim row too: `Jira: <the error>`.
   - Before Issei 3.1.0, nothing is added.
   - The stored rows show either way.
   - **Why:** after the refused-credentials mix-up, a failing token should be visible without getting in the way.
6. **Hints:**
   - On a Jira row: `Enter add (issei story add)`.
   - The HELP, README, USER_GUIDE and CHANGELOG are updated.

### Issei 3.2.0 (Issei's session builds it)
1. **The story tab's sidebar lists your Jira stories** below the stored ones when Jira is set (*work: jira url* and *work: jira token*). They are the same issues `story find @me` returns, minus the stored ones, newest updated first. Each one shows its key and status, dimmed or marked as not added.
2. **The list is fetched** when the tab first shows, on a thread, without blocking the stored stories. It is fetched again with one plain key that the builder picks from the free ones (`r` is taken by fetch selected) and names in the hints and `?`.
3. **Enter or `a` on a Jira row adds it**, exactly as `a` with that key does, and selects it. The flow continues as designed: `s` picks it up.
4. **With only the story API set** (no Jira token), the group doesn't show and nothing changes. On a refused token or another error, one dim line in the group says why. It is never a dialog.
5. **The CLI is unchanged.** `story find @me --json` stays as it is in 3.1.0, because Pluck depends on it.

## Files
- **Pluck:**
  - `src/sources/issei/mod.rs`: the `Item::Stories` load (a second thread for `find @me`), `stories_level` with the Jira group, the Jira row item (or `Item::Story` with an `added: false` flag; the builder chooses and reports), Enter on it, the dim failure row, the hints and the module doc;
  - `src/sources/issei/parse.rs`, if anything is needed beyond `Issue`;
  - `src/sources/issei/tests.rs`;
  - `Cargo.toml`, `CHANGELOG.md`, `README.md`, `docs/USER_GUIDE.md`.
- **Issei (its session):** `src/tui/views/stories.rs` (the sidebar), `src/work/find.rs` (reusing its search from the TUI), its tests, README and CHANGELOG.

## Tests that must pass
- **Pluck gates:**
  - `cargo fmt --check`
  - `cargo clippy --all-targets -- -D warnings`
  - `cargo test` (XDG_RUNTIME_DIR and PLY_STATE_DIR pointed at scratch)
  - `./scripts/audit.sh`
  - `cargo check --target x86_64-pc-windows-gnu`
  - `cargo check --target x86_64-unknown-linux-gnu`
- **Pluck, Stories:**
  - Opening Stories calls both `story list --json` and `story find @me --json`, once each.
  - Stored rows come first. Jira rows follow without the stored keys, in `find`'s order, each hinted `Jira · <status> · not added`. Help comes last.
  - The stored rows show before `find` returns. A slow fake `find` doesn't delay them, and the cursor stays on its row when the Jira rows join.
  - Enter on a Jira row runs `story add KEY` once. Stories lists again, and the key is then a stored row.
  - Exit 3 gives one dim `Jira: …` row whose Enter goes to Token › Settings. Exit 1 gives one dim row with Issei's line. `[]` gives no Jira rows and no row about them.
  - An Issei older than 3.1.0 never runs `find`.
  - Typing `PAY` filters the stored and Jira rows together. A typed key and `@who` still lead.
- **Issei:** its session's own tests for the points above, plus:
  - with only the story API set, the sidebar makes no Jira call;
  - a 401 shows the dim line, not a dialog.

## Measurement
- Done when the tests pass and, on the work Mac after install:
  - Run › Stories shows your open Jira stories after your stored ones;
  - Enter on one adds it, and it opens as a story;
  - Issei's story tab shows the same group.
- **Hold constant:**
  - Fakes only in tests; no builder calls the real Jira.
  - Live checks run only on the work Mac, by the user.
  - The home Mac has no work Jira, so there the Jira row is the dim one (or nothing).

## Builder brief
Build Pluck 3.32.0 in `~/source/rust/clippro/pluck` from this plan's Pluck part.

**Read first:**
- `src/sources/issei/mod.rs`: the module doc (3.26.0), `stories_level`, `found_level`, the `Item::Stories` and `Item::StoryFind` loads, `story_rows`, `find_call`, and how a found issue is added on Enter;
- `src/sources/issei/parse.rs`: `Issue`, `STORY_FIND`, `JIRA_UNSET`;
- the 3.26.0 story-find tests in `src/sources/issei/tests.rs`.

Reuse the 3.26.0 find code; don't write a second one. Match the existing style. Header docs quote the user.

**Constraints:**
- Fakes only. Never call a real Issei that reaches Jira.
- Spell out key names in user text.
- Bump the version to 3.32.0, and update the CHANGELOG, README, USER_GUIDE and HELP.
- Run all gates.
- Don't commit.
- Leave the untracked `1000017168.jpg` alone.
- Report every departure from this plan.

## Issei brief (for Issei's session, projectrunner-40)
Build Issei 3.2.0 from this plan's Issei part.
- Reuse `work::find`'s search for `@me`; don't build a second JQL.
- Plain keys only. Name the refresh key you pick.
- Leave the CLI as it is.
- The story API path must behave exactly as today when no Jira token is set.
- Fake Jira only in tests.
- Bump to 3.2.0 and update the CHANGELOG and README.
- Release it to its own repo. Pluck syncs it into klugutils afterwards.
