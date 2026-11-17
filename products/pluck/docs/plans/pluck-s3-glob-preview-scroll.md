# Pluck 3.31.1: S3 wildcard search in a folder; the Repos preview follows its cursor

## Goal
The user (2026-11-17), after using 3.31.0:
- "the s3 bucket view is good. can it have wildcard search within a folder?"
- "once i open the preview pane for git preview. it shows the file but the cursor goes beyond the screen and the view does not move"

## Design
1. **S3 wildcard search.** At an S3 folder (a bucket or a prefix), typed text containing `*` or `?` is a wildcard over that folder's names: the part of each key after the prefix, and the subfolder names (`PRE`).
   - `*` matches any run of characters, `?` one character. The match is case-insensitive, like the other filters, and anchored at both ends: `*.json` is names ending in `.json`, `report-2026*` names starting with it.
   - A wildcard can't cross a `/`. It covers this folder, not the subfolders below it.
   - **The whole folder is searched.** A plain listing is one page, so the first wildcard typed at a folder lists it with `--all` (`cloud s3 ls <bucket/prefix> --all --json`), on a thread, once per folder. The rows say `searching all keys…` while it runs. Later wildcards at the same folder reuse that listing.
   - Text without `*` or `?` filters as today.
   - The hint at an S3 folder mentions it: `* and ? match names in this folder`.
   - **Why:** the user wants to find keys by pattern in a folder. A filter over one page would silently miss keys on later pages.
2. **The Repos preview follows its cursor.**
   - Wherever the cursor moves in the file preview (arrow keys, Page Up and Page Down, Home and End, a search hit), the view scrolls so the cursor's line stays on screen. That includes the first frame after the preview opens.
   - Mouse scrolling still works freely.
   - **Why:** the cursor ran off the bottom of the screen and the view stayed put.
   - **Also:** check the other code and JSON views that share the same code (`src/app/jsonui.rs`). If they have the same bug, fix it there too and report it.

## Files
- **S3:**
  - `src/sources/kludge/mod.rs` (the S3 items and their listing);
  - `src/sources/kludge/parse.rs` (`s3_page`);
  - the filter path for S3 rows.
- **Repos preview:**
  - `src/app/repos.rs`, and `src/app/jsonui.rs` or wherever the preview's code view is drawn.
- **Tests:**
  - `src/sources/kludge/tests.rs`
  - `src/sources/repos_tests.rs`
  - the app tests
- **Release:** `Cargo.toml`, `CHANGELOG.md`, `README.md`, `docs/USER_GUIDE.md`, HELP.

## Tests that must pass
- **Gates:**
  - `cargo fmt --check`
  - `cargo clippy --all-targets -- -D warnings`
  - `cargo test`
  - `./scripts/audit.sh`
  - `cargo check --target x86_64-pc-windows-gnu`
  - `cargo check --target x86_64-unknown-linux-gnu`
- **S3:**
  - `*.json` at a prefix matches only names ending `.json`, any case.
  - `a?c` matches `abc` and not `abbc`.
  - A wildcard doesn't match across `/`.
  - The first wildcard at a folder runs `ls … --all --json` once, and a second wildcard there runs nothing new.
  - Plain text filters as before.
  - The fake's second page is included in wildcard results.
- **Repos preview:**
  - Moving the cursor down past the last visible line scrolls the view so the cursor's line is visible. The same holds for Page Down, End, and moving up past the top.
  - The view isn't forced back to the cursor while the user scrolls with the mouse and the cursor doesn't move.

## Measurement
- Done when the tests pass.
- After install, on the user's machine: the user's S3 bucket with a pattern, and a long file in Repos preview with the Down arrow held.

## Builder brief
Build Pluck 3.31.1 in `~/source/rust/clippro/pluck` from this plan.

**Read first:**
- the S3 handling in `src/sources/kludge/mod.rs` and `parse.rs`;
- the Repos preview in `src/app/repos.rs` and `src/sources/repos.rs`;
- `src/app/jsonui.rs`.

Match the existing style. Header docs quote the user.

**Constraints:**
- Fakes only in tests. Never call real AWS or GitHub.
- Spell out key names in user text.
- Bump the version to 3.31.1, add a CHANGELOG entry, and update the README, USER_GUIDE and HELP.
- Run all gates.
- Don't commit.
- Leave the untracked `1000017168.jpg` in the repo root alone. It is the user's work photo: never add, move or read it.
- Report every departure from this plan, and the cause of the preview bug as found.
