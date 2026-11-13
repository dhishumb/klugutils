# Pluck 3.28.0: Browser as a jump list, pull requests, curl import leaves credentials out

## Goal

The user's words (2026-11-13):

> the import curl does not work. i tried copy code from bruno and it just gives an error that curl is not valid ... when importing from a curl from bruno it copies over the authorization. that needs to not be part of our import since it comes form our presets. seconding the browser stuff is just not helpful right now ... the idea is to use ermine and broser in pluck for easy access ... the prs should be pr maybe? it has shortcuts for author and all open prs which are the most useful ones. we dont do prs where there is indivudual assignment. there are open prs and the view that is show in ermine is super good. i feel like those options need to be in pluck. same for bookmoraks. the :jump is good but i want to that and search in pluck and not use ermines if it makes sense. also can pluck have its own search to get to where i want to go

Asked, the user chose:
- **PR lists:** all four — mine (authored), waiting on my review, all open in my repos (local clones), all open in an org.
- **Search scope:** both. Browser has the full list, and the main menu's search finds the same places a few at a time.
- **Browser top:** jump list first.

```text
Browser          type: tabs, bookmarks, PRs, PROJ-12, @user, words
  t1   Jira board · work.atlassian.net
  t2   PR #812 fix retry · github.com
  t2.2 Grafana · grafana.work
  ──
  Pull requests  ›   mine · review · my repos · orgs
  Bookmarks      ›
  New tab
```

## Design

1. **Curl import (Kludge 8.3.1).** Kludge now reads Bruno's `--url`, `--url=`, combined short flags, CRLF and so on. It also never imports credentials: `Authorization`, `Proxy-Authorization`, `-u`, `--oauth2-bearer` and URL userinfo are listed in `dropped`, and `auth` is always null.
   - Pluck needs nothing for the parsing.
   - **The preview shows `dropped`**, which Pluck parsed but never displayed:
     - `Left out: Authorization (your presets supply it)` when a credential is among them;
     - otherwise `Left out: Cookie, X-Tenant`.
   - **Why:** the user should see that the token was not copied, and why.

2. **Browser's top is the jump list.** With nothing typed, it lists:
   - every tab and pane in every Ermine window (`ermine-cli --json tabs`), labelled like Ermine's `:jump`: `t3` is a tab of the active window, `t3.2` a pane (listed only for tabs with several panes), `w2:t1` a tab of another window;
   - then a separator, then `Pull requests ›`, `Bookmarks ›`, `New tab`.

   Enter on a tab or pane focuses it and raises Ermine, as the old Tabs submenu did. **Gone:**
   - Tabs (now the top);
   - Extensions (`:jump`, `:prs`, `:term`);
   - Help. Setting up Confluence moves to Settings › Browser's hint text.

   **Why:** the user said the current Browser "is just not helpful", and wants `:jump` in Pluck rather than Ermine's.

3. **Typing in Browser's top**, in this order:
   - the existing first rows: a Jira key, `@user`, `Open: <address>`;
   - matching tabs and panes, all of them;
   - matching bookmarks (at most 5, then `N more in Bookmarks`, as 3.27.0 does);
   - matching PRs (at most 5, then `N more in Pull requests`, with the typed text carried in);
   - the search-engine rows.

   **Matching** is Ermine's fuzzy rule: each typed word appears, in order and ignoring case, in the label, title or URL (a bookmark also matches its folder; a PR its `owner/repo#N`, title and author). Rows whose label starts with the text come first. This replaces 3.27.0's substring `mark_hit`, so `work board` finds `Work/Jira/Board`.

   **PR filters:**
   - **A leading `pr` word** (`pr`, `prs`, `pr retry`, any case, followed by a space or the end) lists only PRs, filtered by the rest. This answers "the prs should be pr maybe?".
   - **A Jira key** like `PRAB-21` is not a `pr` word: it has no space after `pr`, and it keeps going to Jira.
   - **`#812`** matches PR number 812.

4. **Pull requests ›** has four rows. Each opens a list with `gh search prs --state=open --json number,title,repository,url,author,updatedAt,isDraft --limit 100`:

   | Row | `gh` qualifiers |
   |---|---|
   | Mine | `--author=@me` |
   | Waiting on my review | `--review-requested=@me` |
   | My repos | `--repo owner/name` for each local clone (below) |
   | Orgs | `--owner <org>` for each org in Settings › Browser `browser_pr_orgs` (none: the row says to set it) |

   - **A row:** `owner/repo#812  title`, with the right side showing `author · 3h · draft`. Newest first.
   - **Opening a PR** works like any page: Enter for a new tab, Shift+Enter for a new pane, Ctrl+Enter for private. A PR is a URL, so it starts Ermine when Ermine isn't running. **Why** these keys rather than `:prs`'s "pane by default": every page-opening row in Browser uses the same keys.
   - **Not offered:** "Assigned to me". The user said they never use it.

5. **GitHub host and clone roots:**
   - **Host:** Settings › Browser `browser_github_host`, else Ermine's `~/.ermine/extras.toml` `[github] host` (read only), else `github.com`.
   - **Roots:** `browser_repo_roots`, else extras.toml `[repos] roots`, else `~/source`.
   - **Every `gh` call** runs with `GH_HOST` set to the host. `gh` is found as Ermine's extras find it: `$PATH`, then `/opt/homebrew/bin`, `/usr/local/bin`, `~/.local/bin`.
   - **Clones** are found as Ermine's `:term` finds them:
     - up to 4 directories deep;
     - hidden directories are skipped, along with `node_modules`, `target`, `vendor`, `build`, `dist` and `Library`;
     - a clone is a directory whose `.git/config` `origin` names `owner/repo` on the host (`git@host:o/r.git`, `https://host/o/r(.git)`, `ssh://git@host[:port]/o/r.git`, ignoring case);
     - duplicates are removed;
     - the scan runs once per run, and again on Ctrl+r in Pull requests.
   - **Many repos:** GitHub search caps a query's length, so My repos sends the `--repo` qualifiers in batches. The builder measures the real cap live with `gh` and keeps each query under it. The batches run one after another, and the merged list is deduped by URL.
   - **No `gh`, or not logged in:** each list is one dim row saying what to run (`brew install gh`; `gh auth login --hostname <host>`), as `:prs` does. Pluck never runs `gh auth` itself.
   - **Why:** this is the same host and roots Ermine's extras already use, so the work Mac's GitHub Enterprise setup is shared. Settings can still override them.

6. **PRs are cached in the daemon** for 5 minutes per list:
   - Opening Pull requests or Browser's top shows the cache at once, with `updated N min ago`. If the cache is stale, the lists refresh in the background and the view updates.
   - Ctrl+r refreshes now.
   - The main menu's search uses the cache. When the main menu shows and the cache is older than 15 minutes, it starts one background refresh of Mine and Review only.
   - Typing never runs `gh`.
   - **Why:** search is network-bound and rate-limited (30 a minute), while the panel must open instantly.

7. **The main menu's search** also lists matching tabs and panes (at most 3) and PRs (at most 3), next to the 3.27.0 bookmarks (at most 3). The `pr` word works there too. Tabs come from `ermine-cli --json tabs`, read once per panel show while Ermine runs, like the bookmarks. The rows are the same rows, so the keys are the same.

8. **Ermine not running:**
   - The top's tab section is one row: `Ermine isn't running · Enter starts it`.
   - PRs and bookmarks: bookmarks need Ermine, as today; PRs don't.
   - The jump rows never start Ermine on a keystroke.

## Files
- `src/sources/browser.rs`: top rework, jump rows, fuzzy match, `pr` word, removal of Tabs, Extensions and Help rows.
- `src/sources/github.rs` (new): `gh` lookup, host and roots, clone scan, search calls, parse, cache.
- `src/sources/mod.rs`: main-menu search adds tabs and PRs.
- `src/settings.rs` and `src/config.rs`: `browser_github_host`, `browser_repo_roots`, `browser_pr_orgs`.
- `src/sources/http/form.rs` (and its render): the `Left out:` line.
- Test data: `src/sources/testdata/gh-search-prs-*.json`, `kludge-8.3.1-spec-import-dropped.json`.
- `CHANGELOG.md`, the Browser docs in `browser.rs`'s header, README key tables if Browser is listed.

## Tests that must pass
- **Gates:**
  - `cargo fmt --check`
  - `cargo clippy --all-targets -- -D warnings`
  - `cargo test`
  - `./scripts/audit.sh`
  - `cargo check --target x86_64-pc-windows-gnu`
- **Import preview:**
  - With `dropped: ["Authorization"]` it shows `Left out: Authorization (your presets supply it)`.
  - With `["Cookie"]` it shows `Left out: Cookie`.
  - With `[]` it shows no line.
- **Jump labels:** built from a `--json tabs` fixture with 2 windows, one tab of which has 3 panes, they give `t1`, `t2`, `t2.1`–`t2.3` and `w<id>:t1`. Enter on a pane row calls the same focus as the old Tabs rows.
- **Fuzzy:**
  - `work board` matches `Work/Jira/Board` and not `Board/Work`.
  - Prefix matches rank first.
  - `#812` matches PR 812.
- **`pr` word:**
  - `pr` and `PR retry` list only PRs.
  - `prab-21` stays a Jira row.
  - `print` is not a `pr` word.
- **Caps and order:** at most 5 bookmarks and 5 PRs in Browser, each with an `N more` row; at most 3 tabs, 3 bookmarks and 3 PRs in the main menu.
- **`gh`:**
  - Parse the fixture's newest-first list, author, age and draft.
  - A missing `gh` or a not-logged-in stderr gives the dim "what to run" row.
  - `GH_HOST` is set on every call.
  - The My repos batches stay under the cap, cover every repo exactly once, and dedupe the merged result.
- **Clone scan** on a temp tree: all three remote URL forms are found, and hidden directories and `node_modules` are skipped. Depth 5 is not found.
- **Cache:**
  - A second open within 5 minutes runs no `gh`.
  - A stale cache shows old rows, then refreshes.
  - Typing runs no process.
  - All of this is checked with a fake `gh`, as the Kludge fakes are.
- **Settings:** the host and roots override extras.toml; an absent extras.toml falls back to `github.com` and `~/source`.
- **Gone:** the Tabs, Extensions and Help rows are no longer in Browser's top.

## Measurement
- **Live, read-only, on the home Mac** (`gh` is logged in to github.com as dhishumb):
  - the Mine and Review lists through Pluck's `gh` path, with the exit code and time logged;
  - My repos over `~/source`, with the batch count and query lengths.
- **Not live:** the Org list, because no org is set here. It is tested with the fake.
- **No real Ermine `:pane-close` or other call that changes the user's browser.** Tab listing is read-only.
- **Hold quiet:** don't run the real `gh auth`; don't write to `~/.ermine`.

## Builder brief

Build Pluck 3.28.0 in `~/source/rust/clippro/pluck`, following this plan's Design 1–8. The existing code to read first:
- `src/sources/browser.rs`: its header docs describe the 3.22–3.27 Browser, along with `visit`, `visit_root`, `mark_hit`, `mark_row`, `Where` and the Tabs rows;
- `src/sources/mod.rs`: the root search;
- `src/sources/http/form.rs` and `src/sources/kludge/parse.rs` `CurlPreview` (`dropped`).

Match the surrounding code's style and its comment density. Header docs quote the user, as the existing ones do.

**Constraints:**
- Every external call is a process with each value its own argument, never a shell. Typed text never reaches an Ermine `:command`.
- The log has the verb, exit code and time, never a URL or a token.
- Tests use fake `gh` and `ermine-cli` scripts and temp dirs. They never touch the real `~/.ermine`, Keychain or stores.
- If a test isolates HOME and could start Ply, set `XDG_RUNTIME_DIR` and `PLY_STATE_DIR`.
- Do not edit the Ermine, Kludge, Issei, Ply or Tatami repos.
- Spell out key names in user text (Ctrl+r, Shift+Enter).
- Bump the version to 3.28.0 and write the CHANGELOG entry.
- Run every gate in "Tests that must pass". Run the live read-only `gh` checks in Measurement and report the numbers.
- Do not commit; the session commits.
- Report any departure from this plan, with its reason.

## As built (v3.28.0, 1daafff)
- **Gates:** all pass. 694 tests; audit clean; the Windows check passes.
- **Live, read-only (github.com as dhishumb):**
  - Mine: 0 PRs in 1.4 s.
  - Review: 0 PRs in 1.2 s.
  - My repos: 17 clones under `~/source` (the scan took 29 ms), 1 batch with a 398-character query, 14 PRs in 1.1 s.
- **Search cap:** queries worked up to 214 repos (5760 characters). Above that GitHub answered 502, and from about 6500 characters 414. Pluck batches at 3000 characters or 100 repos, whichever comes first.
- **Departures, accepted:**
  - Matching is words-in-order substrings (stricter than Ermine's scored fuzzy, as this plan's test asks).
  - A rate-limit row says to try again with Ctrl+r.
  - Typed text no longer matches the fixed rows.
  - `pr` at Browser's top lists every matching PR, with no cap.
  - "updated N min ago" is the last row of each list.
  - Refreshes run one at a time.
  - Mixed credential and other dropped headers read "(your presets supply Authorization)".
  - USER_GUIDE and DEVELOPER docs were updated as well.
- **Not verified:** tabs against a real Ermine, the Orgs list live, GitHub Enterprise, and anything on screen.
