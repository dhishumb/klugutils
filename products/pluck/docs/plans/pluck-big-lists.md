# Pluck 3.32.0: big lists stay smooth: rows built once, drawn on screen only, loaded lazily

## Goal
The user (2026-11-17), after the 3.31.3 finding ("choppy"): "can you try it with s3 and other github loading a lot of data? i think we should so lazy laods if possible and use search to effectively show data".

## What was found (2026-11-17)
- **Every row is drawn every frame.** `draw_list` (`src/app.rs`) lays out every row, not only the ones on screen. So does `node_key_column`, which measures all rows. A 1,000-key S3 page or 200 Repos hits is 1,000 or 200 row layouts per frame, at 4 frames a second idle and more while typing.
- **Rows are rebuilt many times per frame.** `rows()` is called twice in `frame_ui`, and 13 more times in key handlers and refreshes (`self.rows().get(self.selected)`). Each call re-filters the whole level:
  - In Repos, that is `browser::fuzzy` over every path of the repository. rust-lang/rust has 64,671 paths and torvalds/linux 71,474.
  - In S3 after a wildcard, it is the whole folder.
- **Repos fetches the whole tree up front.** Opening a repository is one `git/trees/<ref>?recursive=1`:
  - rust-lang/rust: 16.6 MB in 2.7 s, truncated by GitHub;
  - torvalds/linux: 17.6 MB in 3.8 s, truncated.
  - Nothing shows until it arrives, even to browse the top folder.
- **S3:** a folder shows one page (up to 1,000 entries), and a wildcard lists the whole folder (`--all`). Kludge's JSON doesn't say whether more pages exist.
  - S3 can't be tried on the home Mac (no AWS login); it works on the work Mac.
- **GitHub pull request lists** are capped at 100 per list, and repository search at 20. Those are fine.

## Design
1. **Rows are built once per change, not per call.**
   - `frame_ui` keeps the level's rows in a cache keyed by what they depend on: view, trail, section, query, mode, and each source's data generation.
   - `rows()` returns the cached rows and rebuilds them only when a key changes. Key handlers read the cache.
   - **Why:** typing one character should filter 65,000 paths once, not 15 times a frame.
2. **Only the rows on screen are drawn.** The main list uses `ScrollArea::show_rows` with `ROW_HEIGHT`; every row is one height already.
   - The key column (`node_key_column`) is measured over the rows on screen, or cached with the rows.
   - Scrolling to the selected row, clicks, hover and the image thumbnails behave as today.
   - **Why:** a frame should cost the same for 20 rows and for 20,000.
3. **Filtering a big level doesn't hold up the frame.**
   - When a level has more than `BIG_LEVEL` rows (5,000 to start; the builder measures and sets it), typed text is filtered on a worker, about 60 ms after the last key.
   - Meanwhile the previous result stays on screen, with `searching N…` in the footer. A newer text replaces a running one.
   - Below `BIG_LEVEL`, filtering stays on the frame (cached, per step 1).
   - **Why:** "use search to effectively show data". The search is what narrows a big list, so it must never stutter.
4. **Repos loads lazily.**
   - Opening a repository lists its top folder with one non-recursive `git/trees/<ref>` call, and each folder with its own call when opened, cached as now for `REPO_FRESH`.
   - The full path list (`recursive=1`) is fetched on a thread the first time something is typed in that repository, or in the background right after the top folder shows; the builder picks one and reports which.
   - Until it arrives, typing filters the folders already loaded, and the footer says `indexing paths…`.
   - Truncated trees keep today's rule and footer.
   - **Why:** "lazy laods if possible". Browsing a big repository starts in well under a second instead of 3 to 4 seconds.
5. **S3 loads lazily.**
   - A folder shows its first page as today.
   - A page of exactly 1,000 entries (S3's page size) gets a last row: `More keys may follow: Enter lists the whole folder`. Enter runs the `--all` listing on a thread (the 3.31.1 code) and replaces the rows.
   - A wildcard that starts with literal text (`report-2026*`) lists only that prefix, `cloud s3 ls <bucket>/<prefix><literal> --all --json`, and not the whole folder. A wildcard that starts with `*` or `?` lists the whole folder, as in 3.31.1.
   - **Check with Kludge's fake first** whether a prefix that doesn't end in `/` returns the names Pluck expects. If Kludge cuts it oddly, keep the whole-folder listing and report it.
   - **Why:** the search narrows on S3's side, so a big bucket isn't downloaded to find a few keys.
6. **GitHub pull request lists** stay at 100.
   - When a list is full (100) and text is typed, a last row `Search GitHub for "<text>"` runs the same list's search on GitHub with that text added (`gh search prs <text>` plus the list's qualifiers), on a thread.
   - **Why:** the search reaches what the first 100 left out.
7. **The slow-frame line from 3.31.3** is used to confirm all of this, in the tests and on the Mac.

## Files
- `src/app.rs`: the rows cache, `draw_list` with `show_rows`, `node_key_column`, the worker filter, and every `self.rows()` caller;
- `src/sources/repos.rs` and `src/sources/github.rs`: per-folder trees, the background path list, and the pull request search row;
- `src/sources/kludge/mod.rs` and `parse.rs`: the S3 more-keys row and the literal-prefix wildcard;
- the tests next to each;
- `Cargo.toml` (3.32.0), `CHANGELOG.md`, `README.md`, `docs/USER_GUIDE.md`, HELP.

## Tests that must pass
- **Gates:**
  - `cargo fmt --check`
  - `cargo clippy --all-targets -- -D warnings`
  - `cargo test`, with XDG_RUNTIME_DIR and PLY_STATE_DIR pointed at scratch
  - `./scripts/audit.sh`
  - `cargo check --target x86_64-pc-windows-gnu`
  - `cargo check --target x86_64-unknown-linux-gnu`
- **Speed,** measured with a test that drives `frame_ui`. The numbers before and after go in the report.
  - A level of 70,000 fake rows: a frame with nothing typed, and one with a typed word, each under 8 ms in a release test run.
  - The row source is asked to filter at most once per typed change.
- **Drawing:** with 10,000 rows, only the rows on screen are laid out (count the row draws). Selection, scrolling to the selection, clicks and the key column behave as before; the existing list tests pass.
- **Repos:**
  - Opening a repository makes one non-recursive tree call and no recursive call before anything is typed (or, if the background option is chosen, the folder rows show before it returns).
  - Opening a folder makes one call, and makes none again within `REPO_FRESH`.
  - Typed text before the path list arrives filters the loaded folders and shows `indexing paths…`.
  - After it arrives, the hits are as today.
- **S3:**
  - A page of 1,000 fake entries has the more-keys row, and a page of 999 doesn't.
  - Enter on it runs `--all` once.
  - `report-2026*` runs `ls <b>/<p>report-2026 --all`, and `*.json` runs `ls <b>/<p> --all`.
- **GitHub:** a full list of 100 plus typed text has the `Search GitHub` row, and Enter runs one `gh search prs` with the text and the list's qualifiers. A list of 99 has no such row.
- **Big level:** above `BIG_LEVEL`, the typed filter runs on a worker. The frame returns before a blocking fake filter is released, and the previous rows stay on screen meanwhile.

## Measurement
- **Done when:**
  - the tests pass, with the before and after frame times in the report;
  - after install on the home Mac, `rust-lang/rust` in Repos opens its top folder in under a second, and typing a word there leaves no `slow frame` line in `~/.pluck/pluck.log`.
- **S3** is checked by the user on the work Mac.
- **Hold constant:**
  - only the real daemon is running;
  - the same repository, measured against a cold `REPO_FRESH` cache;
  - fakes only in tests.

## Builder brief
Build Pluck 3.32.0 in `~/source/rust/clippro/pluck` from this plan, on top of 3.31.3.

**Read first:**
- `src/app.rs`: `frame_ui`, `rows`, `draw_list`, `node_key_column`, and every `self.rows()` caller;
- `src/sources/repos.rs` (module doc, `HITS_MAX`, the tree loads);
- `src/sources/github.rs` (the tree and PR list calls);
- the S3 parts of `src/sources/kludge/mod.rs` and `parse.rs` (3.31.1's wildcard);
- `docs/plans/pluck-smooth-frames.md` (3.31.3).

Match the existing style; header docs quote the user.

**Constraints:**
- Fakes only in tests. Never call real AWS, and don't call GitHub from tests.
- Spell out key names in user text.
- Bump the version to 3.32.0, and update the CHANGELOG, README, USER_GUIDE and HELP.
- Run all gates.
- Don't commit.
- Leave the untracked `1000017168.jpg` alone.
- Report:
  - every departure from this plan;
  - the frame times before and after;
  - the Repos option chosen in step 4;
  - what Kludge did with a prefix that doesn't end in `/`.

## As built (Pluck v3.32.0, 2026-11-17)
- **Frame times** on a 70,000-row S3 level (release test):
  - nothing typed: 115.8 ms before, about 0.3 ms after;
  - the frame a key is typed in: 114.4 ms before, about 0.2 ms after.
- **BIG_LEVEL is 5,000.** A wildcard over 5,000 keys filters in about 1.5 ms on the frame.
- **The rows cache** is used only where a source can vouch for its change counter: S3 levels (Kludge's `stamp`) and Repos repositories (`version`). The root and other levels are built per call, as before.
- **Repos** fetches the full path list the first time something is typed, not in the background. Folders load by sha, one call each.
- **S3:**
  - The more-keys row follows Kludge's stderr note `one page of … (--all lists every page)`, falling back to a page of exactly 1,000.
  - A literal-prefix wildcard is case-sensitive on S3's side. When it finds nothing, Pluck lists the whole folder once and matches in any case, and the footer says so.
- **GitHub:** the "Search GitHub" row appears at 100 PRs or more. For My repos, which merges batches, it can appear when nothing was cut off.
- **Gates:** 757 tests pass, the audit is clean, and the Windows and Linux checks pass.
- **Not yet seen on screen:**
  - rust-lang/rust in Repos on the home Mac;
  - S3 on the work Mac.
