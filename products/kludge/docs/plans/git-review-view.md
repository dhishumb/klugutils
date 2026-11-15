# Git review view

## Goal

Make diffs readable at PR size. The Git tab keeps its lazygit layout,
but the mostly-empty diff pane gives its space to PRs, stashes,
ahead/behind and a short preview, and `Enter` on a file, commit, PR or
stash opens a full-tab **review view**: a file list with change counts
and viewed marks on the left, and on the right the files' diffs as
collapsible sections with both sides' line numbers, word-level
highlighting, syntax colour and expandable context — the shape of
Hunk's viewer and GitHub's "Files changed" page. Unified first;
side-by-side is phase 3 of the same plan.

## Design

### The default view

- **Layout.** Left column unchanged (branches, status, log). The right
  column becomes three panes: **PRs** (open PRs for the repo, with
  number, title, author, check status — `gh pr list --json`), **Stashes**
  (the existing `StashUi` list, always visible), **Preview** (the first
  `N` diff lines of the item under the cursor in Status or Log, `N` =
  pane height; unified, no folding, read-only). Ahead/behind for the
  current branch and the worktree summary (`staged N | unstaged M |
  untracked K`) sit in the status-pane title.
  *Why:* the diff pane was a big box that was mostly blank; the preview
  keeps "what is this?" answerable without opening the review view,
  and PRs/stashes stop being modes you have to enter.
- **Keys.** `Enter` on a Status file / Log commit / PR row / Stash row
  opens the review view on that target. `H` (PR list), `S` (stashes) and
  the other existing overlays keep working; the PR list overlay remains
  for create/approve/comment until phase 2 folds those into the review
  view.
- **Data.** PR list refresh is part of the existing async `dispatch`
  (`gh` on a worker), throttled to once per minute or on `R`; missing
  `gh` leaves the pane saying so. Nothing new runs in `render`; all
  merges happen in `poll` (v3.5.0 rule).

### The review view (phase 1, unified)

- **A `ReviewUi` overlay**, like `BlameUi` / `RebaseUi`: opened with a
  `ReviewTarget` (`Worktree { staged: bool }`, `Commit(sha)`,
  `Range(base, head)` for PRs, `Stash(idx)`), closed with `q` / `Esc`.
  Takes the whole tab body.
- **File list (left, ~32 cols).** One row per changed file: status
  letter, path (tail-shortened, ASCII `...`), `+a -d`, and a viewed mark
  `[x]` / `[ ]`. `j`/`k` move, `Enter` / `l` focuses the diff at that
  file, `v` toggles viewed, `c` (in the list) collapses / expands that
  file's section. Counts come from `git diff --numstat <target>` in one
  call, so a 200-file PR lists instantly. Viewed marks are per
  `(repo, target, path)` and persist in KV (`git/review/viewed`) so a PR
  resumed tomorrow shows what's left.
- **Diff column (right).** One scrollable document made of **file
  sections**: a header row (`▸`-free: `[-] src/app.rs  +12 -3`) followed
  by the file's hunks, unchanged regions folded to a single row
  (`... 14 unchanged lines`), each hunk's rows showing old and new line
  numbers, `-`/`+`/` ` marker, and the text. A collapsed section is its
  header only. The header of the file currently on screen stays sticky
  at the top of the column.
  - **Word-level highlighting.** Adjacent `-`/`+` runs are paired line
    by line; `similar::TextDiff::from_words` on each pair marks only the
    changed words with the bright add/remove colour, the rest of the
    line in the dim one.
  - **Syntax colour.** Each side's full text is highlighted once with
    `kludge_buffer::syntax::highlight_text` (grammar from the path) and
    the diff background is layered over it; cached per blob.
  - **Context.** `x` on a fold row expands 20 lines above/below (`X`
    expands all); folds are recomputed from the full texts, not from
    git's `-U` output.
  - **Keys.** `j`/`k` line, `J`/`K` next/previous hunk, `]f`/`[f` next/
    previous file (also jumps the file list), `zc`/`zo`/`za` collapse/
    expand/toggle the current file section, `zM`/`zR` all, `g`/`G`,
    `PgUp`/`PgDn`, `/` search within the diff, `v` mark the current file
    viewed and advance to the next unviewed one, `o` open the file in
    the Editor at that line (`TabAction::OpenAt`), `y` yank the line,
    `s` / `u` stage / unstage the current hunk (worktree targets only),
    visual `V` + `s` for a line range, `b` blame gutter (phase 2), `q`.
  - **No Ctrl/Alt, ASCII only** (`+ - [x] [ ] ... [-] [+]`); the glyph
    guards must stay green.
- **Diffs are computed in-process.** For each file the two texts are
  fetched (`git show <rev>:<path>`, the worktree file, or the index via
  `git show :<path>`) on the worker, diffed with `similar` (`Algorithm::
  Myers`, line-level), and turned into `FileDiff { hunks: Vec<Hunk>,
  old: Rc<str>, new: Rc<str> }`. Only the selected file and its
  neighbours are diffed eagerly; the rest on demand as they scroll into
  view. Cache key `(old_blob_oid, new_blob_oid)`; worktree files key on
  `(oid, mtime, len)`. Binary files show one row.
  *Why:* owning the diff is what makes expandable context, word-level
  pairs, per-line staging and later side-by-side cheap; parsing
  `git diff` output makes each of those a special case.
- **Staging.** A hunk or line selection becomes a unified patch
  (`similar`'s `unified_diff` with the chosen rows) applied with
  `git apply --cached` (`--reverse` to unstage), the same command the
  current hunk staging uses; then the file is re-fetched and re-diffed.
- **Performance rules.** All fetching/diffing/highlighting on the tab's
  worker, results merged in `Tab::poll`; `render` only lays out cached
  rows. Rows are rendered lazily from the section model (no
  materialised `Vec<Line>` for a 20k-row PR). A diff that takes longer
  than 200 ms shows `... diffing` in that section.

### Phase 2 — review workflow

- **Blame gutter** (`b`): `git blame --porcelain` of the new side,
  cached per blob; a column with `author  age` beside each row, dimmed.
- **PR comments inline.** For `Range` targets from a PR: review threads
  (already fetched by `PrThreadsState`) are rendered under their
  anchored line as indented rows (`  @user 2d: text`); `r` replies, `C`
  starts a new comment at the cursor line, `t` jumps to the next
  thread. Posting goes through the existing `PendingPrAction` path.
- **Approve / request changes** from the review view (`A`), reusing the
  PR body editor.
- **Changes since last viewed:** store the head sha with the viewed
  marks; a file whose blob changed since it was marked shows `[~]`.

### Phase 3 — side-by-side

- `t` toggles unified / split. Split pairs rows: unchanged lines side
  by side, changed runs aligned by the same pairing used for word
  highlighting, with blank filler rows where one side is longer. Each
  side gets its own line numbers; long lines scroll horizontally with
  `h`/`l` (both sides together). Falls back to unified automatically
  under 120 columns. Fold, context, staging and viewed marks are shared
  with unified — they live on the section model, not the renderer.

## Files

- `crates/kludge-tab-git/src/review/` (new): `mod.rs` (`ReviewUi`,
  `ReviewTarget`, keys, layout), `model.rs` (`FileEntry`, `FileDiff`,
  `Hunk`, `Section`, fold/expand, pairing), `diff.rs` (fetch + `similar`
  + patch generation), `render.rs` (unified; split in phase 3),
  `viewed.rs` (KV persistence).
- `crates/kludge-tab-git/src/lib.rs`: default-view layout (PRs /
  stashes / preview panes), `Enter` routing, dispatch of PR-list refresh,
  `poll` merging review results, `help_sections` / `hints` / which-key.
- `crates/kludge-tab-git/src/git/cmd.rs`: `numstat`, `show_blob`,
  `apply_cached(patch, reverse)`, `pr_list_json`.
- `crates/kludge-tab-git/Cargo.toml`: add `similar` (already in the
  tree via kludge-core).
- `crates/kludge-tab-git/CLAUDE.md`, root `CLAUDE.md` (Git tab bullet),
  `README.md`, `docs/guides/git.md`, `docs/USER_GUIDE.md`, `CHANGELOG.md`.

## Tests that must pass

Gates: `cargo test --workspace`, `cargo check --no-default-features -p
kludge-core`, clippy clean on touched lines, both glyph guards green
(add the review view to the render guard's states).

1. **Pairing:** a `-`/`+` run of 3/2 lines pairs (0,0),(1,1) and leaves
   the third removal unpaired; word diff of `let x = 1;` vs `let x = 2;`
   marks only `1`/`2`.
2. **Folds:** a file with changes at lines 10 and 300 yields two hunks
   and three fold rows with the right counts; `x` on the middle fold
   expands 20 lines each side and the row count grows by 40; `X` removes
   the fold.
3. **Sections:** `zc` collapses to the header only; `zM`/`zR`; the
   sticky header names the file whose rows are at the top of the pane.
4. **Numstat → file list:** `3\t1\tsrc/a.rs`, a binary `-\t-\timg.png`
   and a rename line parse to the right entries and counts.
5. **Staging patch:** the patch generated for hunk 2 of a 3-hunk diff
   applies with `git apply --cached --check` in a temp repo, and the
   index then differs from HEAD only in that hunk; `--reverse` undoes it;
   a 2-line selection inside a hunk produces a patch touching only
   those lines.
6. **Viewed marks** persist across a `ReviewUi` reopen with the same
   target and reset for a different target; `v` advances to the next
   unviewed file.
7. **Keys:** `]f`/`[f`, `J`/`K`, `o` posts `OpenAt` with the new-side
   line number, `q` closes, and no key uses Ctrl/Alt.
8. **Preview pane** shows the first `height` diff rows of the cursor's
   Status file and updates when the cursor moves, without opening the
   review view.
9. **PR pane:** `gh pr list --json` output parses; missing `gh` shows a
   one-line message and nothing hangs; refresh is throttled.
10. **Render/poll split:** with a queued diff result, `render` doesn't
    merge it and `poll` does (same shape as the v3.5.0 tests).
11. **Big diff:** a synthetic 200-file target lists in under 50 ms
    (numstat only) and diffs only the visible files eagerly; a 20k-row
    file diff renders a 40-row window without materialising all rows
    (assert the section model's `rows()` iterator is windowed).
12. **Glyph guards** stay green with the review view rendered on a
    worktree target, a commit target, and a collapsed file.

## Measurement

`--release`, no other kludge server, `gh` either present or absent
consistently.

- **Open time:** `Enter` on a 50-file commit in this repo to first
  frame: under 100 ms (numstat + first three files diffed).
- **Scroll:** holding `j` through a 5k-row diff: no frame over 16 ms
  (rows rendered from the windowed model; syntax cached).
- **Memory:** a 200-file PR review holds under 30 MB extra on the
  server after scrolling every file (per-blob caches bounded, e.g. 64
  entries LRU).
- **Idle:** with the review view open and nothing changing, zero frames
  drawn over 10 s (the existing settle-window counter).

## Builder brief

Implement **phase 1** of the Git review view in kludge (repo
`/Users/vgupta/source/rust/kludge`). Read `CLAUDE.md` (Daemon-era rules,
the ASCII-glyph rule and its guards, "results merge in `poll`"),
`crates/kludge-tab-git/CLAUDE.md` and this plan's Design section in
full — it is the spec. Phases 2 and 3 are out of scope; don't leave
stubs for them. Do not commit. Tree rules: you are the only writer;
never `cargo fmt` without `-p`+path, never `git stash`/`checkout --`/
`restore`/`reset --hard`; format only your own hunks.

1. **Default view.** Replace the diff pane with PRs / Stashes / Preview
   panes as designed; move ahead/behind and the worktree summary into
   the status-pane title. `Enter` on Status / Log / PR / Stash rows opens
   `ReviewUi`. PR list via `gh pr list --json number,title,author,
   statusCheckRollup,headRefName` on the worker, throttled; absent `gh`
   → one-line message. Keep every existing overlay and key working.
2. **`review/` module** with `ReviewUi`, `ReviewTarget`, the section
   model (`FileEntry`, `FileDiff`, `Hunk`, `Section`, fold rows,
   viewed marks), in-process diffing with `similar` (add it to
   `Cargo.toml` — it's already in the tree), word-level pairing, syntax
   colour via `kludge_buffer::syntax::highlight_text` cached per blob,
   expandable context, the unified renderer with sticky file header,
   and the keys listed in Design. Viewed marks persist in KV under
   `git/review/viewed` keyed by `(repo root, target id, path)`.
3. **Staging** for worktree targets: hunk and visual line-range → unified
   patch → `git apply --cached` (`--reverse` to unstage) → re-fetch and
   re-diff that file.
4. **Threading:** every fetch/diff/highlight runs on the tab's existing
   worker and comes back through its channel; merge in `poll`; `render`
   only reads the cached model. Rows are produced by a windowed iterator
   over sections — never a full `Vec` of lines for the whole review.
5. **ASCII only** in everything drawn (`+ - [x] [ ] [-] [+] ...`); add the
   review view (worktree, commit, collapsed file) to
   `app::glyph_guard_tests` states; `glyph_scan` must stay green with no
   new allowlist entries.
6. **Docs:** `crates/kludge-tab-git/CLAUDE.md` (default view, review
   view, keys, the section model and cache keys), `README.md` Git
   section, `docs/guides/git.md`, `docs/USER_GUIDE.md`, `help_sections`
   / `hints` / which-key rows, `CHANGELOG.md` `[Unreleased]` → Added.

**Tests:** 1–12 above, next to the code (temp repos via `git init` as
the existing git tests do; skip gracefully without `git`).

**Gates:** `cargo test --workspace`, `cargo check --no-default-features
-p kludge-core`, clippy clean on touched lines, both glyph guards. No
release build, no live binary, don't touch `~/.kludge` or the running
server. Measurement numbers via `#[ignore]` release-mode probes with
`CARGO_TARGET_DIR=target/probe`.

**Report:** files changed; the section model's types and the windowed
row iterator; cache keys and bounds; per-test pass/fail 1–12; the
Measurement numbers; what the default view shows when `gh` is missing;
anything unverified or deviated from.
