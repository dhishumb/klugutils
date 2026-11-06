# kludge-tab-git — Git tab (lazygit-flavored)

A lazygit-style browser for any repo configured under `[git]
repos`. The header shows the active repo and current branch; below it,
lazygit's shape: a **left column** of stacked panes — Status (files),
Branches, Log (commits), Stashes, PRs — and the **Preview** as the main
pane on the right, full height. From 180 columns the left column splits
in two (Branches / Log, then Status / Stashes / PRs). `Enter` on a
Status file, Log commit, PR or stash opens the full-tab **review view**
(`src/review/`).

## Default view

Geometry is the pure `layout::layout_git(area, PaneCounts, focus) ->
Vec<Rect>`: six rects in the same order in both modes (Status,
Branches, Log, Stashes, PRs, then the main pane).
`layout::layout_git_is_three_column(area)` (width >= 180) says which
mode; the renderer and the h/l keys read it.

**Heights (both modes): equal shares that bend toward content.**
`layout::balance` sizes every column's panes:

- Each pane starts with an equal share of the column height (the
  remainder goes to the bottom panes): column 1 Branches / Log 50/50,
  column 2 Status / Stashes / PRs in thirds, the two-column left column
  in fifths.
- A pane asks for `items + 2` rows (border + rows; an empty pane counts
  one row, so it shows its title and `no stashes` / `no open PRs` / `gh
  not found - ...`). Asking for more than its share makes it
  **hungry**; less makes it **full**. Full panes give rows to hungry
  ones but never drop below `max(items + 2, 25% of the column height,
  4)` (`KEEP_PCT`, `MIN_KEEP`); the hungry receive in proportion to their
  overflow, never past `items + 2`. Nothing hungry: the shares stay
  equal — an empty Stashes keeps its third instead of 3 rows.
- A column shorter than 3 rows per pane fills the focused pane first
  (3 rows), then top to bottom; `focus` matters only there.
- Consequence in two-column mode: a fifth (20%) is under the 25% floor,
  so no full pane can give and the five panes stay even whatever their
  counts (a 60-commit Log gets its fifth, and scrolls).

**Two columns (under 180 wide):** left column width `max(34, 38%)` of
the tab, capped at 60, stacking all five panes. 160x50: left 60 wide,
10 / 10 / 10 / 10 / 10; 100x33: left 38, 6 / 6 / 7 / 7 / 7.

**Three columns (180 wide and up):** column 1 `max(34, 30%)` wide
(Branches / Log), column 2 `max(34, 22%)` (Status / Stashes / PRs), the
Preview gets the rest.

- 250x65 with 6 files / 4 branches / 60 commits / 0 stashes / 7 PRs:
  Branches `(0,0) 75x16` (held at 25%), Log `(0,16) 75x49`, Status
  `(75,0) 55x21`, Stashes `(75,21) 55x22`, PRs `(75,43) 55x22` (nothing
  in column 2 is hungry, so thirds), Preview `(130,0) 120x65`.
- With 30 files / 20 stashes / 2 PRs: thirds 21 / 22 / 22; Status wants
  32, Stashes exactly 22, PRs give 6 down to 25% -> Status 27, Stashes
  22, PRs 16.

Pane details:

- **Status** (left, top): the title carries the worktree summary and
  ahead/behind — ` Status  staged N | unstaged M | untracked K | ahead
  A behind B ` (the ahead/behind part only with an upstream; a pane too
  narrow for it gets ` Status  S1 U2 ?3 ^A vB `).
- **PRs** (left, bottom): `gh pr list --json number,title,author,
  statusCheckRollup,headRefName,baseRefName,headRefOid` via
  `cmd::pr_list_json`, rows `#N pass|fail|pend|- title @author`
  (`cmd::check_summary`). Runs on the worker as part of every
  `GitOp::Refresh`, throttled to once a minute (`pr_refresh_due`);
  `R` forces it. Not counted in `in_flight`, so a slow network never
  pins the header's `loading...`. Without `gh` the pane says `gh not
  found - install the GitHub CLI to list PRs here`; other failures
  show `gh: <first stderr line>`. 20 s timeout.
- **Stashes** (left, above PRs): `git stash list` on every refresh.
- **Preview** (main pane, right, full height): the existing
  `DiffView`, unfolded by default, showing the diff of
  `preview_source` — the Status file or Log commit selected **last**
  (`PreviewSource::Status(idx)` / `Log(idx)`). A cursor move in Status
  or Log (or focusing one of them) updates it through the 120 ms
  debounced auto-load; focusing Branches / Stashes / PRs leaves it
  alone. After a refresh it stays on its row (clamped with the cursor)
  and reloads only when that row now names a different file / commit
  (`preview_key`) or Status / Log is focused. With nothing selected yet
  (repo open) or its row gone, it falls back to the focused Status
  cursor, else the Log cursor (the head commit on open), else the first
  Status file. Bodies: `loading <path|sha>...` only while a load is in
  flight (`loading <repo>...` until the first refresh lands); `nothing
  to preview` when the repo has no commits and a clean tree (`cmd::log`
  returns an empty list for an unborn HEAD); a failed load shows git's
  error. `D` still focuses it and every old Diff-pane key (`]`/`[`,
  `s`/`u` hunk staging, `za`/`zM`/`zR`, `gb`) still works there.
- **Pane navigation.** `S B L O Z` / `D` focus a pane directly, as
  before. `j` / `k` (`Down` / `Up`) move the cursor; on a pane's last
  row `j` focuses the pane below on its first row, on its first row `k`
  focuses the pane above on its last row (`layout::next_pane(focus,
  cursor, len, dir, three)`). An empty pane is on its first and last row
  at once, so empty Stashes / PRs are always entered (cursor on the
  placeholder). With no pane beyond (Status top, PRs bottom — or a
  column's end with three columns) the cursor wraps inside the pane as
  before. Order: Status > Branches > Log > Stashes > PRs; with three
  columns `j` / `k` stay in their column (Branches > Log; Status >
  Stashes > PRs). `h` / `l` (`Left` / `Right`): two columns — any left
  pane -> Preview, Preview -> the left pane focused last (`last_left`),
  `h` in the left column stays put; three columns — column 1 <-> column
  2 <-> Preview, landing on the pane whose rows cover the current
  cursor's screen row (`layout::pane_at_row`; `cursor_screen_row` for
  the lists, the diff cursor for the Preview), else the column's top
  pane. The tab records the panes' area at render (`body_area`) so keys
  can rebuild the rects.
  `H` / `T` still open the PR / stash popups (create / approve /
  comment / threads; new / apply / pop / drop).

## Review view (`src/review/`)

A `ReviewUi` overlay, like `BlameUi` / `RebaseUi`, that takes the whole
tab body and captures input. Like every overlay it clears through
`kludge_tab_api::overlay::clear`, so it sits on `[ui]
overlay_background` when one is set (none by default since 4.0.3; the
commit / PR body editor is the one exception:
it is an editor, so `render_body_modal` clears with
`overlay::clear_plain` and sits on the terminal's own background, like
the Editor tab). Opened with a `ReviewTarget`:

| Target | From | Diff |
| ------ | ---- | ---- |
| `Worktree { staged: false }` | `Enter` on an unstaged Status file | index vs work tree (+ untracked files) |
| `Worktree { staged: true }` | `Enter` on a staged-only Status file | HEAD vs index |
| `Commit(sha)` | `Enter` in Log | first parent (empty tree for a root) vs commit |
| `Range { base, head, pr }` | `Enter` in PRs | merge base vs head; the worker resolves both (`cmd::resolve_pr_range`: `headRefOid` if local, else `git fetch -q origin pull/<n>/head`) |
| `Range { base, head, pr: None }` + `ReviewUi::pr_create` | `n` in the PR popup / PRs pane | the PR-to-be: merge base with the base vs HEAD (`GitOp::PrRange`, below); titled `PR from <head> into <base> (N commits)` (`ReviewUi::label`), `p` writes the PR |
| `Stash(n)` | `Enter` in Stashes | `stash@{n}^1` vs `stash@{n}` |
| `Conflicts` | `Enter` / `M` on a `U/U` Status file; a merge / rebase / pull that stops on conflicts | per unmerged file, its ours text vs its theirs text (see "Conflict resolution") |

Left: file list (36 cols): `M  name  +a -d  [x]` — the **file name**
only, never a directory, unless another entry has the same name: then
a dim hint follows it (`render::name_hints`, computed once per listing
into `ReviewUi::list_hints`) naming the nearest directory that tells
the entries apart, minus a prefix the group's directories at that
level share up to a `-` / `_` / `.` (`crates/kludge-core/src/lib.rs`
beside `crates/kludge-tab-git/src/lib.rs` -> `(core)` / `(tab-git)`).
If no single directory is unique, the trailing directories up to the
first that is (`a/x`); a top-level file is `(repo root)`. A name too
long for the row is tail-shortened with `...`, and the hint gets what's
left. Right: every file as a **section** — `[-] full/path  +a -d`
header (`[+]` collapsed), then its rows: `old new marker text`,
unchanged regions folded to `... N unchanged lines`. **The review opens
with every section collapsed except the one the list cursor starts on**
(the first file, or `select_path`: the Status file `Enter` was pressed
on) - `apply_listing`. A jump opens the file it lands on (`expand`):
`Enter` / `l` / `Right` on the list, `]f` / `[f` (`jump_file`), `m`
(`mark_viewed_and_advance`); the file left behind stays as it is. `R`
keeps the fold state by path (`open_review` hands the old review's
`fold_state()` to the new one's `keep_folds` when the target id is the
same) and collapses files new to the list. `queue_visible` skips
collapsed sections (a header needs no diff: the counts are numstat's),
so a collapsed file is diffed when it opens. Tests:
`review::tests::the_review_opens_with_only_the_selected_file_expanded`,
`jumping_to_a_file_expands_it`, `zr_still_expands_all`,
`a_reload_keeps_the_fold_state_by_path`. The header shows
the full path from the repo root; too wide, `render::fit_path` cuts
directories from the left at a `/` behind `...` and keeps the file
name whole. The top row of the diff column is always the header of
the file whose rows are at the top (`sticky_section`) — that sticky
header is the one "which file am I in" mechanism: when the cursor
file's own header has scrolled away, the top row is inside that file,
so it names it. (There is no separate title row.)

Footer: ` unified | <path>` (or `split` / `split (needs 120 cols)`) on
the left, the key hints right-aligned. `<path>` is the full repo-relative
path of the highlighted list entry while the list has focus, of the
cursor's section while the diff has focus; `old -> new` for a rename.
On a narrow row the hint groups (split at two spaces) drop from the
right first; only once none fit is the path elided from the left with
`fit_path` (file name kept whole). A message replaces path and hints;
the `/` prompt replaces the whole row. `render::footer_parts` is the
pure fit.

Modules: `model.rs` (section model, incl. the split layout),
`diff.rs` (listing, fetching, `similar` diff, highlight pass, staging
patches), `render.rs` (unified and split renderers), `viewed.rs` (KV
persistence), `mod.rs` (`ReviewUi`, `ReviewTarget`, keys -> `Cmd`s).

### Section model

- `FileEntry` — one `git diff --raw --numstat -M --no-abbrev` entry
  (status, paths, counts, `Side`s: `Empty` / `Blob(oid)` /
  `Worktree(path)`). One call lists every file, so a 200-file target
  lists in milliseconds; untracked files come from `git ls-files
  --others --exclude-standard`.
- `FileDiff` — `old` / `new` `Text` (an `Arc<str>` + line index), the
  `Run`s (`Equal { old, new, len }` / `Change { old, old_len, new,
  new_len }`) from a line-level `similar` Myers diff over lines *with*
  their `\n` (so a missing final newline is a change), git-style
  `Hunk`s (changes closer than 6 lines share one; 3 lines of context),
  and optional `Highlight`s. `Arc` rather than `Rc` because it is built
  on the worker and crosses the channel.
- `Section` — entry + fold state (collapsed, per-equal-run reveal,
  expand-all) laid out as a few `Seg`ments (`Header`, `Note`, `Lines
  { run, from, len }`, `Fold { run, from, hidden }`). A segment covers
  any number of rows, so a 20k-row added file is two segments.
- `Document` — the sections plus prefix offsets. `Document::rows(start,
  n)` is the **windowed row iterator**: it maps each global row to
  `(section, local)` by binary search and the section's row by binary
  search over its segments, producing only the `n` rows asked for (the
  `built` counter proves it). `render.rs` draws straight from it; no
  `Vec<Line>` for the whole review exists.
- Cursor and scroll are anchored `(section, local row)`, so a file
  above that finishes loading doesn't move them.

Word-level highlighting pairs removed row `k` with added row `k` of the
same change run (`model::is_paired`); each pair is tokenised
(identifier runs, whitespace runs, single punctuation) and diffed with
`similar` (`model::word_changes`), and only the changed tokens get the
bright background. Folds come from the full
texts: `x` on a fold reveals 20 more lines each side, `X` removes the
current file's folds.

### Side-by-side (`t`)

Split is a **layout of the section model**, not a second renderer over
unified rows. `Document::set_split` relayouts every section: a change
run's `Seg::Lines` covers `max(old_len, new_len)` rows instead of
`old_len + new_len`, and `Section::row` yields `RowKind::Pair { run, k,
old, new }` — removal `k` beside addition `k`, the same pairing the
word highlights use, a side past its run's length `None` (blank half).
Equal runs, folds, headers and notes lay out identically in both
modes. So `Document::rows(start, n)` stays the one windowed iterator,
and folds, `x`/`X`, `J`/`K`, `]f`/`[f`, search, `v`, `o`, `y` and
staging all act on the model: a `V` selection over a pair selects both
its sides (`(run, Del, k)` and `(run, Add, k)`), so split and unified
stage the same patch. `Section::local_of(kind)` maps a row from either
layout to its row in the current one, which is how the cursor, the top
row and a `V` anchor survive a toggle (a unified `-`/`+` row goes to
its pair; a pair goes back to its removal, or its addition if it has
none).

- **Where the choice lives.** `ReviewUi::split` is the user's choice;
  `GitTab::review_split` carries it into every review the session
  opens (per session — the tab is per session). The effective layout
  is `split_active()`: chosen **and** the diff column (`diff_width`,
  the pane's outer width, recorded by `render`) is at least
  `SPLIT_MIN_COLS` = 120. `render` calls `sync_layout` after recording
  the width, so a resize below 120 falls back to unified (footer
  `split (needs 120 cols)`) and widening brings split back; the footer
  always leads with `unified` / `split`.
- **Drawing** (`render::split_row_line`): cursor gutter, left half,
  `|`, right half; each half is `num marker text` with its own line
  numbers (`split_widths`). Headers, folds and notes go through the
  unified `row_line` and span the full width.
- **Horizontal scroll.** `ReviewUi::hscroll` shifts both halves
  together; `l` adds `HSCROLL_STEP` (8) up to the longest line in the
  window minus a half's text room (`split_room`, recorded by
  `render`); `h` subtracts, and at 0 focuses the file list as in
  unified. `render::styled_window` cuts the text at display columns
  and puts `<` / `>` at an edge where text is hidden. Unified ignores
  `hscroll`.

### Threading and caches

Everything runs on the tab's worker and comes back as `GitOutcome`s
(`ReviewListed`, `ReviewDiffs`, `ReviewApplied`) merged in `poll`;
`render` only lays out cached rows. Results carry the review `token`
and each section's `generation`, so stale ones are dropped.

- Opening fetches the listing, then diffs the selected file plus one
  before and two after; after that, whatever expanded file is on
  screen once the in-flight batch lands (`ReviewUi::refresh_visible`;
  a collapsed header asks for nothing). A diff still
  pending after 200 ms shows `... diffing` (`tick` asks for that one
  redraw).
- Diffs arrive uncoloured first; a second worker pass highlights each
  side once with `kludge_buffer::syntax::highlight_text` (sides over
  512 KiB stay plain) and the section is swapped in place.
- `review::Caches`: diffs keyed `(old BlobKey, new BlobKey)`, highlights
  keyed by `BlobKey` — `Oid(blob)` for object-store sides, `Work { path,
  mtime_ns, len }` for work-tree files — 64-entry LRUs each. Blobs are
  read in one `git cat-file --batch` per request.
- At most 64 sections keep their texts (`RESIDENT_CAP`); farther ones
  drop them but keep their layout, and reload when scrolled back to.

### Staging

`s` (unstaged review) / `u` (staged review) turn the hunk under the
cursor — or the `V` line selection inside one hunk — into a unified
patch (`diff::hunk_patch`, hand-built so a subset of rows works) and
run `git apply --cached [--reverse]`, then re-list that one file
(`diff::relist`, its index blob changed) and re-diff it. A partial
selection keeps unselected removals as context going forward (and
unselected additions as context in reverse), and interleaves the
selected pairs so `b -> B` lands where `b` was.

Whole files and everything: in a work-tree review (`ReviewTarget::
Worktree`, either side) `s` / `u` in the **file list** stage / unstage
the file under the list cursor (`Cmd::StageFile { paths, unstage }`,
the old path too for a rename) and `+` / `U` stage / unstage everything
from either column (`Cmd::StageAll`; handled in `ReviewUi::handle_key`
ahead of the columns, so an emptied review still answers them). The tab
runs them on the worker with the Status pane's own `gitcmd::stage` /
`unstage` / `stage_all` / `unstage_all` (`run_review_stage`), and
`GitOutcome::ReviewStaged` re-lists the review (`merge_review_staged`:
same file, else the same row - `ReviewUi::select_fallback` - same
column, git's message in the footer) and refreshes Status. Any other
review says `staging works on work-tree reviews only`. Tests:
`review_tab_tests::the_review_stages_whole_files_and_everything`,
`plus_and_u_stage_and_unstage_all_in_the_status_pane`,
`u_unstages_all_before_the_first_commit`; through the shell,
kludge-core `git_status_key_tests`.

### Viewed marks

Per `(repo root, target id, path)`; stored in KV table
`git/review/viewed` as one row per `(repo root, target id)` whose value
is the JSON list of viewed paths (one `get` per open). Target ids:
`worktree:unstaged`, `worktree:staged`, `commit:<sha>`, `pr#<n>`,
`range:<base>..<head>`, `stash@{n}`, `conflicts`. Loaded on the worker; the tab
mirrors them in memory (`viewed_mem`) so a reopen doesn't race the
write it just queued.

### Review keys

| Key | Action |
| --- | ------ |
| `j` / `k` | Row (file list or diff) |
| `h j k l w b e W B E 0 ^ $ { } %` | The diff is a read-only vim viewer (`ReviewUi` implements `ViewLines` over the global rows; `keys: ViewerKeys` for the column / counts / `g` `y` `z`): a column cursor in unified (a reversed cell; `v` shades), counts |
| `J` / `K` | Next / previous hunk (crosses files; skips collapsed ones) |
| `]f` / `[f` | Next / previous file, expanded; the list follows |
| `gg` / `G`, `PgUp` / `PgDn`, `zz` | Top / bottom, page, centre |
| `zc` / `zo` / `za` | Collapse / expand / toggle the current file |
| `zM` / `zR` | Collapse / expand every file |
| `x` / `X` | More context on a fold / no folds in this file |
| `/` / `?`, `n` / `N` | Search the diff forward / back |
| `m` | Mark viewed, jump to the next unviewed file and expand it (`v` / `m` toggle in the list; `v` is the viewer's select in the diff) |
| `o` | Open in the Editor at the new-side line (`TabAction::OpenAt`) |
| `v` / `V`, `y`, `yy`, `Y` | Select chars / rows and yank them (the cursor back at the start); the line; the whole review |
| `s` / `u`, `V` (or `v`) | Stage / unstage the hunk or the selected lines |
| `s` / `u` (list) | Stage / unstage the whole file under the list cursor (`Cmd::StageFile`: `git add` / `git restore --staged`, both paths of a rename) |
| `+` / `U` (list or diff) | Stage all / unstage all (`Cmd::StageAll`, the Status pane's `git add -A` / `restore --staged .`) |
| `d`, `V` then `d` | Discard the hunk / lines from the work tree (unstaged review, `y/N`) |
| `h` (column 0) / `l`, `Enter` | File list / diff; `Enter` or `l` on a file jumps to it and expands it |
| `t` | Unified / side by side (remembered for the session; unified under a 120-col diff pane) |
| `h` / `l` (split) | Scroll both halves sideways; `h` at column 0 goes to the file list |
| `c` (list) | Collapse / expand that file |
| `R` | Re-list and re-diff, keeping each file's fold state by path (a PR review: request changes, below) |
| `c` / `s` (PR review) | New inline comment / suggestion on the cursor row or the `V` selection |
| `d` (PR review) | Drop the draft comment on this row |
| `A` / `R` / `C` (PR review, list or diff) | Submit the review: approve / request changes / comment |
| `p` (review of a PR-to-be, list or diff) | Write the PR (`Cmd::CreatePr`; inert in any other review) |
| `q` / `Esc` | Close (`Esc` first clears a `V` selection) |

No Ctrl / Alt (the handler ignores both); `z`, `]`, `[` report their
pending level through `Tab::which_key`. The review captures every key
but types none, so it answers `Tab::allows_leader` (no `/` search, no
pending chord, no popup over it): the shell's global `<leader>` chords
work there (`review_tab_tests::the_review_lets_the_global_leader_through`).
`<leader> p` is the profile picker in the Git tab as everywhere; bare
`p` still pulls (it used to be `<leader> p` that pulled: the replayed
leader, then `p`). Form toggles / choices flip with `t` / `Left` /
`Right` (`FORM_KEYS`).

The viewer rule's tests (plan test 7): `review::tests::the_review_diff_is_a_vim_viewer`
(`/` and `?` search, `V j y` two rows, `i` inert, `w` / `v e y` a word,
`yy`, `3j`, `gg`, `Y`) and `parity_tests::the_preview_is_a_vim_viewer`
(a fixture repo: `V j y` two diff lines, `i` inert, `/` / `?`, `v e y`,
`2j`, digits and `?` claimed, `h` at column 0 leaves); the glyph guard's
`git:preview-visual` / `git:review-visual`.

### PR review writes (`review/comments.rs`, `ops/pr.rs`)

In a review whose target is `Range { pr: Some(_) }` (`ReviewUi::pr`)
the review's own keys grow four (handled ahead of the viewer, so they
shadow staging's `s`, discard's `d` and re-list's `R`, none of which
applies to a PR):

- `c` / `s` -> `Cmd::Comment { anchor, suggestion }`. `review::row_anchor`
  maps a row to `(side, 1-based line)`: a removal is `LEFT` on its old
  line, everything else (a split pair: its new line if any) `RIGHT`. A
  `V` selection inside one file gives `start` (first anchored row) and
  the last as `line`; `s` collects the new-side texts and refuses a
  `LEFT` end. The tab writes `.git/KLUDGE_PR_<n>_INLINE.md`
  (`comments::comment_template`: `<!--` header lines, a ```suggestion
  fence for `s`) and opens `BodyKind::Inline`.
- On save the comment is a **draft** (`ReviewUi::add_draft`) unless the
  header line was changed to `<!-- send: now`, which posts it alone
  (`ops::pr::comment_argv`: `gh api -X POST
  repos/{owner}/{repo}/pulls/<n>/comments -f body= -f path= -F line= -f
  side= -f commit_id=<head> [-F start_line= -f start_side=]`). Drafts
  live on the review (`drafts`, indexed by `(section, side, line)` in
  `draft_rows` so a row's `has_draft` is a set lookup) and mirror into
  `GitTab::pr_drafts` (per PR number, for the session; never on disk):
  a reopened review gets them back. `render` cuts a draft row to fit `
  [draft]` at its right edge (`with_draft_tag`); the title counts them.
- `A` / `R` / `C` -> `Cmd::Submit(ReviewEvent)`: `.git/KLUDGE_PR_<n>_
  REVIEW.md` in the editor (`BodyKind::ReviewSubmit`). Without drafts:
  `gh pr review <n> --approve|--request-changes|--comment --body-file`
  (`review_argv`); with drafts, the JSON `review_payload` (`commit_id`,
  `event`, `body`, `comments: [{path, line, side, start_line?,
  start_side?, body}]`) goes to `gh api -X POST .../pulls/<n>/reviews
  --input <file>` (`submit_argv`) and a success clears the drafts.
- `:q` vs `:wq`: both close the editor with `Quit { force: false }`, so
  these editors (and the ship ones) record the template and its mtime
  when opened (`Opened`); finalize acts only when the file was written
  (text or mtime moved). `:q` on the template sends nothing.

Every `gh` write is a `GitOp::Gh { program, args, then }` on the
worker (`ops::pr::run_gh`, `spawn_cmd`, 60 s timeout) answering
`GitOutcome::Gh { then, result }`; `GhThen` says where the answer goes
(`Posted`, `ReviewSubmitted`, `ThreadToggled`, `Browser`); an error is
gh's stderr verbatim in the review's message (else the status line).

Threads: `GitOp::PrReviewThreads` also runs `ops::pr::threads_argv`
(`gh api graphql` over `reviewThreads { id isResolved comments(first:
1) { databaseId } }`, `{owner}` / `{repo}` placeholders) and keys the
answer by the first comment's REST id (`parse_thread_states`), so each
`PrThread` gets `thread_id` / `resolved`; a failed GraphQL call leaves
them unknown and `x` says so. `x` in the threads view posts
`resolveReviewThread` / `unresolveReviewThread` (`resolve_argv`) and
re-lists; resolved threads draw dimmed with `[resolved]`. `o` is `gh pr
view <n> --web` on the worker from the PR list, detail, threads and
the PRs pane (the old blocking `status()` call is gone). Tests:
`ops::pr::tests`, `review::comments::tests`, `review::tests::
c_comments_on_the_cursor_line_or_the_selection` /
`s_suggests_with_the_new_side_lines` / `submit_keys_and_dropping_a_draft`,
`review::render::tests::draft_rows_carry_the_marker`, and
`ship_tests::review_writes_go_through_gh` (a fake `gh` on the session's
`PATH` recording argv, the body file and the `--input` JSON).

## Ship pipeline (`src/ship.rs`)

`W` (tab-wide, not the Preview where `W` is a motion; `S` stays "focus
Status"), `TabAction::ShipPipeline` (`!ship --commit|--pr`, the
editor's `<leader> t p`, through `Tab::ship_pipeline`) open a
full-tab view over the modified files or the given ones (made
repo-relative; a file in another repo follows that repo first). Steps
`ship::Step::ALL`: tests -> format -> pre-commit -> stage -> commit ->
push -> PR, each a `Row { state, output }` (`State`: `pending` /
`running` / `ok 1.2s` / `failed` / `skipped`); `ShipThrough::Commit`
skips push and PR. The left pane lists the rows, the right shows the
selected row's output - a read-only vim viewer (`ViewerKeys` over
`Vec<String>`, `l` / `Tab` in, `h` at column 0 or `Esc` out); with the
steps focused it follows the tail.

- `Pipeline` is pure state + keys -> `ship::Cmd` (`Next`, `Answer`,
  `Close`, `Fix`, `Copy`); the tab runs them. `GitTab::ship` (one per
  session) survives `Esc` (`ship_open` false); `W` / the action reopen
  it unless it finished or the repo / files / through differ. Results
  carry the pipeline `token`.
- Commands: `GitOp::ShipCommands` -> `ship::load_commands` on the
  blocking pool: `load_cached_profile`, else `derive_profile` (with
  `Coder::resolve_test_command` as the marker fallback) - not saved, so
  opening the view writes nothing. An empty argv skips the step.
- Running: `GitOp::ShipRun { step, program, args }` ->
  `ship::run_streamed` (`spawn_cmd`, so the child env; stdout and
  stderr line by line as `GitOutcome::ShipOutput`, not counted in
  `in_flight`; `ShipDone` with the whole output or the exit status).
  A failure clears `auto` and blocks `next_step` until `r`.
- Stops: `GitOp::ShipPrepare` -> `ship::prepare` fetches what the stop
  shows - `Stage` (`git status --short` + what `y` stages: `git add -u`
  or `git add -- <files>`), `Push` (branch, `@{u}` or `-u <remote>
  <branch>` with `origin` else the first remote), `Commit` / `Pr`
  (prompts). Stage / push become `Pipeline::stop` (y/N in the status
  row; `n` / `Esc` stops `auto`). Commit opens `BodyKind::ShipCommit`
  on `.git/KLUDGE_SHIP_COMMIT_MSG` and streams the draft
  (`spawn_ship_draft`: `[coder.ship] draft_agent`, else the default
  agent, through `try_primary_agent` - no ollama fallback; none: no
  draft); `:wq` -> `git commit -F` as a `ShipRun`. PR opens
  `BodyKind::ShipPr` on `.git/KLUDGE_SHIP_PR.md`: `pr_create_template`
  as the draft's preamble, `\n\n` + `Pipeline::testing_section` (`##
  Testing`, the command steps' results) as its suffix
  (`body_draft_suffix`); `:wq` -> `ship::parse_pr_text` (drops `#` meta
  lines, keeps `##`) -> `gh pr create --title --body-file --head
  --base` (`ops::pr::create_argv`) as a `ShipRun`, the URL
  (`created_url`) copied at once, as the editor's create (see Copy),
  and kept for `y`.
- Prompts: `ship::commit_prompt` (branch, last 5 subjects, staged diff
  capped at `DIFF_PROMPT_LINES` = 400); the PR step's is `pr_draft`'s
  (below, "Creating a PR") over the merge base of `origin/<base>` (else
  `<base>`) and HEAD - without a base, the last 20 subjects and no diff
  - with `pr_draft::SYSTEM_PROMPT`; `## Testing` stays the suffix. `f`
  posts `TabAction::RunChatCommand("agent Fix the failing ...")` with
  the last 40 output lines (`fix_prompt`).
- Refresh: after a commit or a push, and on leaving (when nothing
  runs) - not between steps that write the index (a refresh's `git
  status` takes `index.lock`).
- Measured (debug build): a step's overhead beyond its process is
  below the noise floor (PROBE `ship_tests::probe_ship_step_overhead`:
  7.8 ms per step vs 7.8 ms for the process alone); the review frame
  with 50 draft markers 6.2 ms vs 6.0 ms without (PROBE
  `review::render::tests::probe_fifty_draft_markers`). Both are
  `#[ignore]`; the gate's `ship_tests::a_step_runs_its_command_once_
  and_no_git` counts instead: one `just test` per step and no `git`
  between steps (a logging `git` first on the session's `PATH`,
  `ops::testutil::counting_git`).

Tests: `ship::tests` (order, stops, the testing section, prompts, argv)
and `ship_tests` over a fixture repo with a Justfile, a local bare
`origin` and fake `just` / `gh` reached through the session's child env
`PATH`, the default config's `echo` agent drafting:
`the_pipeline_runs_stops_and_ships` (a failing test stops, `r` re-runs,
`a` stops at stage / commit / push / PR, `:q` commits nothing, `:wq`
commits the draft, `push -u`, `pr create` argv and `## Testing` in the
body), `through_commit_and_reopening`, `the_pipeline_and_markers_are_
ascii`; the glyph guard's `git:ship-pipeline`.

## Opening on the session's repo

`GitTab::new` calls `apply_cwd_repo`: `git::place_cwd_repo(repos,
ctx.cwd())` walks the session's cwd up with `repo_root_for` (stats
only; a linked worktree's or a submodule's `.git` gitlink file resolves
to that checkout, not the main tree / superproject). A repo already in
`repos` is selected where it is; otherwise it is inserted at index 0.
Either way `cwd_repo` remembers it (the dropdown labels it `(cwd)`,
`repo_label`) and the "no repos" error clears. Outside any repo the
first configured entry stays selected and `last_status_msg` says `not a
git repo: <cwd>; showing <name>`. Picking a repo in the dropdown
(`Enter`) sets `repo_chosen`: `config_changed` and the error-state `r`
rescan re-run `apply_cwd_repo` (the cwd repo stays listed first) but
keep a chosen repo selected; without a choice they return to the cwd's.
The session cwd is fixed at attach, so creation (and those rescans) is
the only time it is read; `follow_root` below is unchanged. Tests:
`follow_root_tests::opens_on_the_cwd_repo_listed_first`,
`outside_a_repo_opens_on_the_first_configured_one`,
`an_explicit_dropdown_choice_is_kept`,
`a_worktree_or_submodule_cwd_resolves_to_that_checkout`.

## Following the previous tab's repo

Switching to the Git tab calls `Tab::follow_root` with the previous
tab's `search_root()` (the Editor's project root, the Files tab's cwd).
`git::repo_root_for` walks up to the nearest `.git` directory or
gitlink file (stats only, no `git` process). If that work tree is in
`repos` it is selected (unless it already is); otherwise it is appended
for this session only — never written to config — and selected. Either
way the "unavailable / no repos" error clears. A path outside any repo
changes nothing. Selection goes through `select_repo`, so the refresh
runs on the usual async `dispatch` path.

## Refreshing when brought forward (`Tab::activated`)

The shell calls `Tab::activated` at the end of every `App::activate`
(after `follow_root`) and when a client reattaches with the tab in front
(`App::tick_attach`, detached -> attached: a reattach or a session
switch landing here). The tab dispatches `GitOp::Refresh` unless one is
already out - `refreshing` counts the refreshes whose branches / status
haven't landed (`Refreshed`, or `RefreshFailed`, the refresh's own
`Error`) - so the first build (its constructor refreshed), a repo switch
from `follow_root` (`select_repo` refreshed) and quick tab flips add
none. The PR pane keeps its throttle (`refresh_side_panes(.., false)`).
An open work-tree or conflicts review (`ReviewTarget::Worktree` /
`Conflicts`) is re-listed like `R` (`reload_review`: the cursor's file
selected again, fold state by path); a commit / range / stash review
can't change and is left. Through 5.17.0 only `r` / `R` refreshed, so a
file saved in the Editor never showed in Status until a new session
built the tab. Tests: `review_tab_tests::activated_refreshes_once_while_one_is_in_flight`
(a counting `git`), `activated_reloads_a_work_tree_review_but_not_a_commit_review`,
kludge-core `git_status_key_tests::coming_back_to_git_shows_a_file_written_meanwhile`.

## Async results

Every `git` / `gh` call runs on the tokio runtime and reports a
`GitOutcome` over the tab's channel. Those outcomes, the streamed LLM
commit-draft chunks and the debounced auto-diff are all merged in
`Tab::poll` (`drain`), which the shell calls every loop iteration and
which returns whether anything changed. `render` never drains: a refresh
or diff that lands while the window is idle still merges and asks for a
redraw, instead of sitting on `Loading...` until the next keypress.

## The session's child env

Every `git` / `gh` the tab runs gets the session's child env
(`SessionCtx::child_env`, the active profile's `env` part). The command
constructors in `git/cmd.rs` - `spawn_cmd` (tokio) and `spawn_std`
(blocking) - apply `current_child_env()`, which reads a task-local set
by `with_child_env(env, fut)` or a thread-local set by
`with_sync_child_env(env, f)`. The tab wraps every `self.rt.spawn` /
`rt.spawn` future in `gitcmd::with_child_env(self.ctx.child_env(), ..)`
and every blocking `gh` / `git` helper call (`pr_*_with_file`,
`commit_with_message`, `detect_default_base`, `gh pr view --web`) in
`with_sync_child_env`; a `spawn_blocking` inside a task captures
`current_child_env()` first (task-locals don't cross into the blocking
pool). New spawns: use `spawn_cmd` / `spawn_std`, never
`Command::new`, outside tests. Test:
`child_env_tests::git_and_gh_commands_get_the_session_child_env`.

## The draft log

`dlog` appends each step of the LLM draft pipeline to
`~/.kludge/draft.log` (7.1: each line stamped by `dlog_line` -
`kludge_log::line`, `ERROR` for a failure - and appended `0600` under the
log writers' lock by `kludge_log::append`; no rotation any more - the
server's retention trim keeps the last hour, errors a day, and deletes
an old `draft.log.1`; test
`dlog_tests::the_draft_log_is_stamped_and_never_rotates`). It is off until
`enable_draft_log()` (kludge-core's `server::startup_services`, the
daemon's and standalone's start): a `#[cfg(test)]` gate covered only
this crate's tests, and kludge-core's wrote the user's file.

## Draft prompts and the role walk (`draft_prompt.rs`, 6.0)

**The prompts are one public module**, `kludge_tab_git::draft_prompt`,
so `kludge slm` (dataset, eval, bench) builds exactly what the tab
sends: `COMMIT_SYSTEM_PROMPT`, `commit_user_prompt(stat, diff, budget)`,
`PR_DESCRIPTION_SYSTEM_PROMPT` (`pr_draft::SYSTEM_PROMPT` re-exports it)
and `pr_description_prompt` (= `pr_draft::build_prompt`),
`PR_COMMENT_SYSTEM_PROMPT` / `pr_comment_user_prompt(number, diff)`,
`PR_APPROVE_SYSTEM_PROMPT`, `truncate_diff_per_file`. The tab's own
builders (`read_staged`, `build_commit_prompts`, `read_pr_diff`,
`build_pr_comment_prompts`) only fetch the text and call these. Golden
tests (`draft_prompt_tests.rs`, files in `src/draft_prompt_golden/`)
were captured from the builders **before** the move:
`commit_user_prompt_matches_the_old_builder` (a one-file change and 20
files of 60 lines, both caps hit), `pr_prompts_match_the_old_builders`
(the description over a fixture input, the comment over a fake `gh pr
diff`, every system prompt). A non-local agent's prompt is byte-identical
to 5.19's.

**Secret files (7.0).** `withhold_secret_files(diff)` cuts every
section whose path (either side) is `kludge_storage::is_secret_path` to
its `diff --git` header and `(secret file - diff withheld)`
(`SECRET_DIFF_WITHHELD`); `commit_user_prompt`, `pr_comment_user_prompt`,
`pr_draft::build_prompt` and `ship::commit_prompt` all run it first, so
no draft prompt carries such a file's hunks (the `--stat` still names
it). A diff without one is borrowed back unchanged (the goldens hold).
Test: `draft_prompt_tests::secret_files_hunks_are_withheld_from_every_draft_prompt`.
`draft.log` is created `0600`.

**Budgets.** `DiffBudget::COPILOT` (50 lines a file, 800 in all, no
collapse) is the prompt every agent but a local one gets.
`DiffBudget::local(n)` (`[router.local] commit_budget`, 400) first runs
`collapse_repeated_hunks`: hunks whose `+` / `-` lines are identical in
two or more files become one hunk under `same change in 30 files: a.py,
b.py, c.py, ... (+27)` at the first one's place (a file left with no hunk
of its own loses its header); different hunks never merge. The
truncation treats a `same change in` line as a section start too.

**Size** (`change_size(diff)`): changed lines (`+` / `-`) of the
diff with secret files withheld (`withhold_secret_files`) and identical
hunks collapsed, lockfiles (`*.lock`, `package-lock.json`, `yarn.lock`,
`pnpm-lock.yaml`, `npm-shrinkwrap.json`: `is_lockfile`), the PR prompt's
lock / generated files (`pr_draft::skipped_reason`: `*.min.js`, `*.map`,
`*.snap`), secret files and binary files left out; files counted the same
way. No file-count limit. `size_bucket(lines, max_change_lines)` ->
`SizeBucket::{Small (<= SMALL_LINES 150), Mid (<= max_change_lines),
Large}` (the PR sets of `kludge slm`).

**Grounding** (`grounding.rs`, re-exported as `draft_prompt::{pr_refs,
pr_grounded}`): `pr_refs(draft)` pulls out a draft's references - a
backticked span with no whitespace (or a backticked call's callee), a
path (a word with `/` whose last part has a `CODE_EXTENSIONS` extension
or that ends in `/`, a bare `name.ext`; `:line` dropped, URLs not), a
code name (a snake_case / CamelCase identifier with `(`, or identifiers
joined by `::` / `.` one of which is snake / Camel); `pr_grounded(draft,
diff, stat)` returns those that are no whole word (`has_whole`) of the
diff or the stat (a qualified name: each of its snake / Camel parts).
Tests: `grounding::tests`.

**The role walk** (`run_body_draft(DraftPrompts, system, holders,
[router.local], rescue endpoint, rescue model, tx, ctx)`): the commit
(`commit`), PR approve / comment and PR-create (`pr_comment`) drafts take
`Config::agents_with_role(role)` - every holder, in config order - and try
each through `try_primary_agent`; the ollama rescue (the first
ollama-kind agent, else localhost + llama3.1:8b) runs only when every
holder produced nothing. A local holder (`is_local_holder`: `kind =
"local"`; in tests also an echo agent with `env.KLUDGE_TEST_AS_LOCAL`)
that another holder follows is passed over when `local_skip_reason(size,
[router.local])` says so - the change over `max_change_lines` (400) - and
the next holder's first notice names it and why, headed by
`DraftPrompts::label`: `pr: copilot (412 lines > 400 local)` / `commit:
...`. The limit never skips the last holder. **The PR guard**
(`[router.local] pr_guard`, with `DraftPrompts::ground` = the diff and
stat: PR create and the review comment, never commits or approvals): a
local holder's draft is collected unseen (`draft_hidden`); with
`pr_grounded` non-empty and a holder after it, the next drafts (`pr:
copilot (local draft named a, b - not in the diff)`); with none, the
local draft is shown after `pr: local's draft names a, b - not in the
diff, check it`. Tests (`draft_prompt_tests::walk`, echo agents):
`max_change_lines_routes_local_then_the_frontier`,
`the_pr_guard_redrafts_an_ungrounded_local_draft_once`,
`the_buckets_and_what_the_size_leaves_out`. A failure says `<name>
failed (<reason>) - trying <next>` (the last one: `- falling back to
ollama`). `DraftPrompts { general, local, size }`: the local holder gets
`local` (the local budget), everyone else `general`; PR drafts carry one
text for both and the diff's size (an approval: no size). The first
status line is `drafting_label` (the first holder, as before). The ship
pipeline's draft (`spawn_ship_draft`, `[coder.ship] draft_agent`) is
unchanged: one agent, no walk.

`draft_once(cfg, system, prompt, ctx) -> Result<String, String>`: one
draft through the tab's own agent path, the text collected (`slm eval`'s
path).

Tests (`draft_prompt_tests.rs`): the two goldens,
`identical_hunks_across_files_collapse_to_one` (30 files, size 2 lines,
the local prompt's regression golden), `different_hunks_never_collapse`,
`lockfiles_and_binaries_are_left_out_of_the_size`,
`the_local_skip_rule_names_its_reason`, and `walk::` over the real path
(a dev-dependency turns on `kludge-agents/bundled-llm`; the `local`
holder runs the tiny fixture GGUF, the rescue is a fake ollama on a
loopback port that records whether it was reached):
`a_failed_first_role_holder_falls_to_the_second` (a local holder with no
model file, then `echo`), `a_large_distinct_change_skips_local_for_copilot`,
`a_large_change_with_only_local_holding_the_role_still_drafts_locally`,
`with_no_role_holder_the_ollama_rescue_still_runs`.

## Navigation

| Key            | Action                                  |
| -------------- | --------------------------------------- |
| `r`            | Open the repo dropdown (Log: reword; Stashes: rename) |
| `R`            | Refresh status / branches / log (Branches: rename) |
| `B` / `S` / `L` / `D` | Focus Branches / Status / Log / Preview |
| `O` / `Z`      | Focus PRs / Stashes                     |
| `h` / `l` (`Left` / `Right`) | Two columns: Preview -> last left pane / left column -> Preview. Three (>= 180 cols): column 1 <-> column 2 <-> Preview, landing level with the cursor row |
| `j` / `k` (`Down` / `Up`) | Move the cursor; past a pane's last / first row, into the pane below / above (within the column when there are three) |
| `Enter` (Status / Log / PRs / Stashes) | Open the review view on that file / commit / PR / stash |

## Preview pane (the old Diff pane)

A custom renderer — not the kludge `Buffer` — so each line gets
explicit colors (green `+`, red `-`, cyan `@@`, magenta
`diff --git`, dim context, yellow `commit <sha>` for `git show`).
Hunks start **unfolded** (it's a preview); `zM` folds them all into a
table of contents — file headers + `@@` lines + per-hunk `+ +N -M`
summaries.

The Preview is a **read-only vim viewer** (the root `CLAUDE.md` rule):
`DiffView` implements `kludge_buffer::viewer::ViewLines` (folded hunk
bodies skipped, a folded header yanks its hunk) and drives
`ViewerKeys` (`DiffView::keys`: a column cursor, counts, the `v` / `V`
selection) through `DiffView::handle_key -> DiffKey`. The tab's keys
below go first unless a count / chord / `/` query is half typed; the
rest is the vocabulary. The cursor is a reversed cell, the line keeps
the `▌` gutter, a selection is shaded; the view scrolls sideways with
the cursor (`hscroll`) instead of cutting long lines. While the Preview
has the focus the tab claims digits (counts) and `?`, and
`captures_input` while a `/` query is typed.

| Key                     | Action                                |
| ----------------------- | ------------------------------------- |
| `h j k l w b e W B E 0 ^ $` | vim motions (counts: `3j`); `j` / `k` skip folded bodies |
| `gg` / `G`, `{ }`, `%`  | Top / bottom, paragraphs, the matching bracket |
| `Home` / `End`, `PgDn` / `PgUp`, `zz` | Top / bottom, a page, centre (the old `Ctrl-d/u/f/b` are gone: no Ctrl) |
| `/` / `?`, `n` / `N`    | Search the diff (smart case, wraps; a hit opens its hunk) |
| `v` / `V`, `y`, `yy`, `Y` | Select chars / lines and copy; the line; the whole diff (`(self.clipboard)`, `last_copied`) |
| `d`                     | Discard the hunk from the work tree (`y/N`) |
| `V` (or `v`) then `d`, `Esc` | Discard just the selected lines; `Esc` drops the selection |
| `o`                     | Open the file in the Editor at the cursor's line |
| `za`                    | Toggle the hunk under the cursor      |
| `zo` / `zc`             | Open / close the hunk under the cursor |
| `zM` / `zR`             | Fold all / unfold all                 |
| `gb`                    | Blame (the viewer's `Chord('g', 'b')`) |
| `ge`                    | Reopen the last git error (the error view, below) |
| `h` at column 0 / `S` / `L` / `O` / `Z` | Leave the diff pane (`B` is the WORD-back motion here now) |

## Pane keys (lazygit parity, v3.23)

`handle_event` asks `handle_pane_key` first: a key that means
something only in the focused pane (`status_key`, `branches_key`,
`log_key`, `stash_pane_key`; the Preview's in its own block) is taken
there, the rest fall through to the tab-wide keys. So a pane key
shadows a tab-wide one **in that pane only**: `R` renames in Branches
(refresh everywhere else), `D` force-deletes in Branches (focus Preview
elsewhere), `r` rewords in Log / renames in Stashes (repo dropdown
elsewhere), `c` checks a commit out in Log (commit elsewhere), `p`
pops in Stashes (pull elsewhere), `M` toggles merges in Log (resolve
elsewhere), `Y` copies the full SHA in Log unless a rebase / merge is
in progress (then it continues, as everywhere), `B` / `Z` are bisect /
the reflog in Log (focus Branches / Stashes elsewhere), `M` lists
submodules in Branches (resolve elsewhere), `c` / `m` check out / merge
a PR in the PRs pane (commit / resolve elsewhere). Each pane's table is
one `const` (`STATUS_KEYS`, `BRANCH_KEYS`, `LOG_KEYS`,
`LOG_BISECT_KEYS`, `STASH_PANE_KEYS`, `PREVIEW_KEYS`, `REBASE_KEYS`,
`STASH_POPUP_KEYS`, `FORM_KEYS`; `views::{REFLOG_KEYS, TAG_KEYS,
WORKTREE_KEYS, SUBMODULE_KEYS, CUSTOM_OUT_KEYS, PR_PANE_KEYS}`) feeding
both `hints()` (the `?` Here section) and `help_sections()`, so they
can't drift; the tests
`parity_tests::every_new_key_is_in_here_and_the_help_modal` and
`views_tests::help_lists_every_new_key` hold every key to both and to
no Ctrl / Alt.

**Operations live in `src/ops/`** - `branch.rs` (listing + writes,
tags), `remote.rs` (push / pull / fetch), `log.rs` (the graph listing),
`commit.rs` (amend, reword, detached checkout, cherry-pick, revert,
reset, the work-tree discard, continue / abort), `stash.rs`,
`reflog.rs`, `worktree.rs` (worktrees + submodules), `bisect.rs`,
`custom.rs` (`[git] commands`), `pr.rs` (gh writes). Each is a pure argv builder (unit-
tested) plus an async runner through `ops::run` / `run_raw`, which use
`cmd::spawn_cmd` (so the session's child env applies). The tab
dispatches them as `GitOp`s (`BranchWrite { args, ok }`, `Integrate`,
`PushWith`, `PullWith`, `SyncBase`, `Continue` / `Abort`, `Fetch`, `AmendCheck`, `Amend`, `RewordLoad`,
`Reword`, `LoadLog`, `DiscardPatch`, `StashPush`, `StashEntry`,
`StashRename`) on the worker and merges the `GitOutcome` in `poll`;
`done_or_conflict` turns an error that says `conflicts` into
`GitOutcome::Conflict`. Prompts and choice popups are one
`kludge_tab_api::Form` at a time (`GitTab::form` with a `FormPurpose`);
confirms are `PendingConfirm::Op { prompt, op }` (`y` dispatches the
op), handled ahead of the review and the popups, so any of them can
ask.

**Safety.** Destructive ops confirm: discard / delete untracked,
branch `-d`, rebase onto, detached checkout, stash drop, a hunk / line
discard (`y/N`); force push and `-D` need the branch name typed into a
form; amending a commit already on its upstream (`ops::commit::
head_is_pushed`: an ancestor of `@{upstream}`, or without one on any
remote branch) asks first (`PendingConfirm::AmendPushed`). A merge /
rebase / pull / base sync / reword that stops on conflicts comes back
as `Conflict`: the tab refreshes and opens the conflicts review on the
first `U/U` file (`open_conflict_after_refresh`); `Y` / `N` continue /
abort whatever is in progress, dispatched by `GitTab::in_progress`
(`GitOp::Continue(what)` / `Abort(what)`, `ops::commit::continue_argv`
/ `abort_argv`: `rebase` / `merge` / `cherry-pick` / `revert`
`--continue` / `--abort`; nothing in progress: the footer says
`nothing in progress`). `ops::commit::in_progress` stats
`rebase-merge` / `rebase-apply` / `MERGE_HEAD` / `CHERRY_PICK_HEAD` /
`REVERT_HEAD` in the git dir every refresh; the header shows `REBASE in
progress - Y continue / N abort`.

## Staging & commit (Status pane)

| Key            | Action                                  |
| -------------- | --------------------------------------- |
| `s` / `u`      | Stage / unstage the file at the cursor; with marks, the marked files (below) |
| `m`            | Mark / unmark the cursor file, then the next row |
| `*`            | Mark every file; pressed with every file marked, clear the marks |
| `Esc`          | Clear the marks (with none, nothing) |
| `+`            | Stage all (`git add -A`) - was `A` before v3.23; the status line says `staged all (N files)`. A terminal that reports Shift+= as `=` with SHIFT gets `+` too (normalised at the top of `handle_event`) |
| `U`            | Unstage all (`git restore --staged .`, falls back to `git reset HEAD`, then - no commit yet - `git rm -r --cached .`) |
| `d`            | Discard (`y/N`). Tracked -> `git restore`; untracked -> delete (the prompt says `delete untracked`). With marks: the marked files, one `y/N` (below) |
| `c`            | Commit - an **inline kludge-editor modal** on `.git/COMMIT_EDITMSG` with an LLM draft. `:wq` / `ZZ` runs `git commit -F`; `:q!` / `ZQ` aborts |
| `W` (any pane but the Preview) | The ship pipeline (below) over the modified files |
| `a`            | Amend HEAD: the editor opens on HEAD's message (a temp file); `:wq` runs `git commit --amend -F` (takes what is staged); `#` lines and an empty message abort |
| `A`            | Amend HEAD keeping its message (`--amend --no-edit`) |
| `y`            | Copy the file's path                    |
| `o`            | Open the file in the Editor (`TabAction::OpenAt`) |

Status pane uses a two-glyph `XY` column (left = staged / index,
right = unstaged / working tree) backed by `FileStatus.xy`. The
title bar shows live counts (`staged N | unstaged M`) so the user
can verify what `git commit` would pick up at a glance.

**Marks (`src/marks.rs`).** `GitTab::marks` is a `BTreeSet` of paths
(per session). `m` / `*` / `Esc` and, while anything is marked, `d` /
`s` / `u` are taken by `marks_key` ahead of the rest of `status_key`;
with no marks those three keys are the cursor file's as before. A
marked row shows `*` in the gutter before `XY` (the first column is 3
wide); the title adds ` | N marked` (the narrow form ` *N`). `d` asks
once - `discard 7 files (2 untracked deleted) ? y/N`, plus `N
conflicted skipped` (`git restore` refuses an unmerged path) and `N
staged-only kept` (nothing in the work tree to discard; `restore`
leaves the index alone, as the single `d`) - then `GitOp::DiscardMany`:
one `git restore -- <tracked>` (`cmd::discard_paths`; chunks of
`PATH_BATCH` = 1000 paths) and the untracked files deleted; a failed
restore deletes nothing. `s` is one `git add -- <paths>`
(`stage_paths`), `u` one `restore --staged` (else `reset -q HEAD`) of
the marked files that have something staged (`unstage_paths`). All
three answer `GitOutcome::MarksDone`: success clears the marks, a
failure keeps them and goes through `note_error`; either way the panes
refresh. A refresh drops marks whose path left the list
(`prune_marks`); `select_repo` clears them. `m`, `*` are in
`views::STATUS_OWN`, so a custom command can't take them. Tests:
`marks_tests` (fixture repo through the keys: 3 of 5 marked with one
untracked, `d` `n` then `d` `y`; `*` / `Esc`; `s` / `u` on the marks;
a refresh and a vanished path), kludge-core
`git_status_key_tests::marks_through_the_shell`, the glyph guard's
`git:status-marked`.

## Branches pane

`ops::branch::list` runs `for-each-ref refs/heads refs/remotes` with
`%(upstream:short)` and `%(upstream:track)`: locals first, then remote
branches (a remote's `HEAD` symref skipped). Rows (`branch_rows`) are
the locals, then a `+ remotes/ (N)` fold header (`- ` when open,
`remotes_open`) and, open, the remotes indented. A local row shows its
ahead / behind (`^1 v2`, `gone`) and `-> <upstream>`.

The pane's title adds HEAD against the **base branch**:
` Branches | vs origin/main: ^2 v5 ` (a zero side left out; nothing
when both are zero). `gitcmd::base_sync` (every refresh, beside
`ahead_behind`, into `GitTab::base_sync`): the base branch is
`symbolic-ref --short refs/remotes/origin/HEAD` minus `origin/`, else
`main`; the ref is `origin/<base>` when `rev-parse --verify` accepts it,
else the local `<base>`; `None` while HEAD is detached or on the base
itself; `rev-list --left-right --count <base_ref>...HEAD` gives (behind,
ahead).

| Key | Action |
| --- | ------ |
| `Enter` | Check out (`y/N` when the tree is dirty). A remote branch checks out as a tracking branch (`checkout --track origin/x`), or its local namesake when one exists. On the fold header: open / close |
| `n` | New branch from the cursor branch (form), checked out (`checkout -b <name> <from>`) |
| `d` | Delete (`branch -d`, `y/N`); refused for the checked-out branch and remote branches |
| `D` | Force delete (`branch -D`): type the branch name to confirm |
| `R` | Rename (form prefilled with the name) |
| `m` | Merge the cursor branch into HEAD (form with a `--no-ff` toggle; `--no-edit`) |
| `b` | Rebase HEAD onto the cursor branch (`y/N`) |
| `f` | `git fetch --all --prune` |
| `u` | Set HEAD's upstream to the cursor branch (`branch --set-upstream-to`) |
| `y` | Copy the branch name |
| `w` | Worktree popup (below) |
| `M` | Submodule popup (below) - not `m`, which merges |

## Push / pull (anywhere but the Stashes pane's `p`)

| Key | Action |
| --- | ------ |
| `P` | Push form, a choice: `push` / `--force-with-lease` (then type the branch name) / `-u <remote> <branch>` - preselected when HEAD has no upstream. The remote is `origin` when it exists, else the first one |
| `p` | Pull form, a choice: `ff-only` (default) / `rebase` / `merge` (`--no-rebase --no-edit`), then - only while `base_sync` is `Some` (HEAD on a branch other than the base) - `merge origin/main` / `rebase onto origin/main` (`PullMode::MergeBase` / `RebaseBase`, labels from `PullMode::label(base_ref)`) |

The base choices run as `GitOp::SyncBase { mode, base_ref }`
(`ops::remote::sync_base`): for an `origin/` ref `git fetch origin
<base>` first (a failure fails the op with git's line), then `git merge
--no-edit <base_ref>` or `git rebase <base_ref>` (`GIT_EDITOR=true`).
Success says git's last line; a stop on conflicts (the output says
`CONFLICT`, or a merge / rebase is left in progress) comes back as
`GitOutcome::Conflict` and opens the conflicts review; anything else is
an error. Tests: `ops::remote::tests::base_sync_choices_build_the_right_argv`,
`conflict_tests::merging_the_base_from_the_pull_form_resolves_in_the_review`,
`rebasing_onto_the_base_opens_the_review_and_n_aborts`.

After any successful write op, the tab refreshes status/branches/log
so the UI reflects the new state. A failure keeps git's whole output
and, when it runs to more than one line, opens the error view (below);
a one-line failure stays on the footer.

## Error view (`src/error_view.rs`)

**Failure text keeps both streams.** `cmd::failure_text(what, status,
stdout, stderr)`: output of two or more non-empty lines (between both
streams) -> `<what> failed (exit N)` (`signal N`), then stdout, then
stderr, each `cmd::clean_output` (ANSI CSI / OSC and other control
characters dropped, a `\r`-redrawn line kept as it ended, trimmed);
one line -> `<what> failed: <line>`; none -> `<what> failed (exit
N)`. `cmd::full_failure` is the multi-line form alone (`None` for one
line) and `ops::failure_or(what, status, out, err, one_line)` keeps a
caller's own one-liner (`push: ...`, `reword <sha>: ...`, `<what>:
...`) for one line. Used by `ops::run` (so amend, reword-HEAD, every
`run` write), `cmd::run_git` (stage / checkout ...), `commit_with_message`
(it dropped stdout; git hands a hook's stdout to its stderr anyway), the
`gh` `--body-file` helpers (`pr_create_with_file`, `pr_review_approve_
with_file`, `pr_comment_with_file`, `pr_review_reply_with_file`), push,
pull, `branch::integrate` (merge / rebase / cherry-pick), the scripted
reword rebase, `continue_op` / `abort_op` and the discard patch.
`ops::run_status` is `run_raw` with the `ExitStatus`. Conflict messages
stay one line, and `done_or_conflict` reads only the first line, so a
hook report saying `check for merge conflicts....Passed` is a failure,
not a conflict.

**When it opens.** `GitTab::note_error(msg)` - the `GitOutcome::Error`
arm of `drain`, `Discarded(Err)`, `finalize_commit`,
`finalize_pr_action` - keeps `last_error` always, sets the footer to the
first line plus ` (N lines - ge)` when there is more, and opens
`error_ui` when the text has more than one line. A preview load (`gh pr
diff`, `stash show`) is not a write: its error is flattened to one line
(`error_view::one_line`) so it never opens the view. The ship pipeline
reports through `ShipDone` into its own output panes and never opens
it. `ge` (`error_chord_key`: a `g` waits for its `e`, any other key goes
on as usual) reopens the last error in Status, Branches, Stashes and
PRs; the Log's `g` stays reset (and bisect's good), so not there; the
Preview's `ge` is its viewer's `Chord('g', 'e')`. Nothing recorded:
`no git error recorded`. `g` is in `views::TAB_WIDE`, so a custom
command can't take it.

**The view.** `ErrorUi { title, lines, keys: ViewerKeys, row, search,
message, .. }`: a popup centred at 80% x 70% of the tab body
(`overlay::clear`, red border), title ` git | <first line> ` (cut with
`...`), body the remaining lines (all of them for a one-line error) in
a read-only vim viewer over `Vec<String>` the way the ship output pane
drives it - `j k gg G PgUp PgDn zz`, motions and counts, `/ ? n N`
(smart case, wrapping), `v V y yy Y` (into `GitTab::clipboard`,
`last_copied`; the footer says `yanked N line(s)`); `Esc` drops a
selection or pending chord, else closes; `q` closes. Footer ` Esc / q
close  y yank  / search ` (the `/` prompt or a note in its place).
`handle_event` routes it right after the body modal (above forms,
confirms, the ship view and the review); `render` draws it last before
the body modal in all three branches (ship, review, panes);
`captures_input`, not `allows_leader`; Here `Here: git error`
(`error_view::KEYS`, also a `?` section). `show_sample_error(text)` is
the glyph guard's way in (`git:error`). Tests:
`git::cmd::failure_tests` (the shapes, `clean_output`, a failing hook
through `commit_with_message`, `run_git`'s order), `ops::failure_tests`
(`run` order, the amend hook, push with no remote),
`error_view_tests` (a commit through `c` / `:wq` with a failing hook:
opens, `j k`, `V j y`, `/`, `Esc`, `ge`, the footer count; an amend
whose report names conflicts is not a conflict; a one-line failure
stays on the footer, `ge` with nothing recorded; push with no remote
opens it).

## Log pane

`ops::log::load` runs `git log --graph --all --decorate=short
--format=%x1f%h%x1f%H%x1f%an%x1f%ad%x1f%D%x1f%s -n<limit>`. git's
graph is ASCII already (`* | / \ _`); a line without the `\x1f`
separator is a connector row (`Commit::is_connector`, empty
`sha_short`) that the cursor skips (`fix_log_cursor`; `log_commit()`
never returns one). Rows show `graph sha (refs) subject`. The title is
` Log <n>[+] <filter> `, `+` while `log_more` (the last load filled
`log_limit`).

**Paging** reloads, it doesn't `--skip`: `G` (or `j` past the last row
while `log_more`) adds `ops::log::PAGE` (200) to `log_limit` and
re-runs with `-n<limit>`, so the graph's lanes stay continuous across
pages. A refresh keeps the loaded limit. `LogPage` results for an old
query / limit are dropped.

| Key | Action |
| --- | ------ |
| `Home` / `G` | Top / bottom (`G` loads 200 more); `g` is reset (below) |
| `C` | Cherry-pick the cursor commit, or the `V` range oldest first (`views::picked_commits`), as `GitOp::Integrate` (`ops::commit::cherry_pick_argv`): conflicts come back as `Conflict` and open the conflicts review |
| `V` / `Esc` | Range anchor at the cursor (`log_anchor`; rows shaded, title `V:N picked`) / clear it |
| `v` | Revert (`GitOp::Revert` -> `ops::commit::revert`: `revert --no-edit`, `-m 1` for a merge; y/N; conflicts as above, `REVERT_HEAD` in `in_progress`) |
| `g` | Reset popup (`FormPurpose::Reset`): soft / mixed (preselected) / hard; hard opens a second form that needs `hard` typed (`ResetHard`) -> `ops::commit::reset_argv` as a `BranchWrite` |
| `t` | Tag form (`FormPurpose::Tag`): name + optional message (annotated with one; `ops::branch::tag_create_argv`) |
| `T` | Tag popup (below) |
| `Z` | The reflog in this pane's place (below) |
| `B` | Bisect (below); while bisecting `g` / `b` / `s` / `R` are good / bad / skip / reset (`LOG_BISECT_KEYS`) |
| `r` | Reword: the editor opens on the commit's message; HEAD -> `commit --amend --only -F` (staged changes stay staged), older -> `rebase -i --autostash <sha>^` (`--root` for a root commit) with a `GIT_SEQUENCE_EDITOR` script that turns the todo's first `pick` into `reword` and a `GIT_EDITOR` script that writes the message - lazygit's way. Merge commits are refused |
| `/` | Search form: `text` = `--grep` (any case), `s/text` = `-S`, `a/name` = `--author`; empty clears |
| `f` | File history form (prefilled with the Status cursor's path): `--follow -- <path>`, no `--graph` / `--all`; empty clears |
| `M` | Show / hide merges (`--no-merges`) |
| `y` / `Y` | Copy the short / full SHA (`Y` continues instead while a rebase / merge is in progress) |
| `c` | Check out the commit detached (`checkout --detach`, `y/N`) |
| `Enter` / `I` | Review the commit / the rebase planner, as before |

## Second lazygit pass (`src/views.rs`, v3.34)

Tab-side state and keys live in `views.rs` (`impl GitTab` in a child
module); the git work is in `ops::{commit, branch, reflog, worktree,
bisect, custom, pr}` - pure argv builders plus runners through
`ops::run` / `spawn_cmd` (the child env applies). New `GitOp`s:
`Revert`, `LoadReflog`, `LoadList(ListKind)`, `PushTag`, `Bisect`,
`Custom`; outcomes `Reflog`, `ListLoaded`, `Bisect`, `BisectActive`,
`CustomDone`; `GhThen::Wrote { msg, prs }` (a gh write that changed the
repo: refresh, and the PR pane when `prs`). A `Done` also reloads an
open reflog and list popup.

- **Reflog** (`ReflogView`, `Z` in Log): `ops::reflog::load` runs
  `reflog show --format=%gd%x1f%h%x1f%H%x1f%gs -n20000` (`%gs` split at
  `: ` into action / subject; an unborn HEAD lists nothing).
  `render_reflog` replaces the Log pane's body and builds only the
  visible rows (`top: Cell`, `built: Cell` for the test). Keys
  (`reflog_key`, ahead of `log_key`): `j k Home G PgUp PgDn`, `Enter`
  review (`ReviewTarget::Commit`), `g` the reset popup on the entry's
  SHA, `y`, `Z` / `Esc` back; the pane switches fall through.
- **Bisect** (`bisect: Option<ops::bisect::State>`): `B` opens a form
  for the good commit (`FormPurpose::BisectStart`) -> `bisect start
  <bad> <good>`; `ops::bisect::run` parses `(roughly N steps)` / `<sha>
  is the first bad commit` and asks `rev-parse --short HEAD`; the
  report sets `bisect` and `bisect_follow` (the next Log page puts the
  cursor on the commit under test, `follow_bisect`). The Log title
  appends `State::header()`: `bisect: testing <sha> (N steps left)` /
  `bisect: <sha> is the first bad commit - R resets`. Every refresh
  stats `BISECT_START` (`ops::bisect::active`) and, only while one runs,
  asks HEAD (`GitOutcome::BisectActive`), so a bisect started outside
  shows up and a reset elsewhere clears it.
- **List popups** (`ListPopup { kind: ListKind, data, cursor, error }`,
  hints in the title like the stash popup): tags (`T` in Log;
  `for-each-ref --sort=-creatordate refs/tags`, annotated ones
  dereferenced; `d` y/N delete, `p` `GitOp::PushTag` to
  `default_remote`, `y`), worktrees (`w` in Branches; `worktree list
  --porcelain`; `a` form branch + path, `-b` when the branch is new,
  path default `../<repo>-<branch>`; `d` y/N remove, refused on the
  main entry; `Enter` -> `follow_repo_of(path)`), submodules (`M` in
  Branches; `submodule status`; `u` `submodule update --init -- <path>`;
  `Enter` on an initialized one -> `follow_repo_of`). `R` reloads, `q`
  / `Esc` closes.
- **PRs pane**: `c` -> `GitOp::Gh` `pr checkout <n>`; `m` -> method
  form (`FormPurpose::PrMerge`, `ops::pr::MergeMethod`) then the number
  typed (`PrMergeConfirm`) -> `pr merge <n> --merge|--squash|--rebase`.
- **Custom commands** (`[git] commands`, `customs`): `load_customs`
  (in `new` and `config_changed`) runs `ops::custom::validate` with
  `views::reserved_keys(needs)` - the shell's keys (`q i ? ! ~ \ `` ` ``
  and digits), the tab-wide keys and the own keys of every pane the
  command is live in (`live_panes`: `{file}` Status, `{branch}`
  Branches, `{sha}` Log; none -> every list pane, never the Preview).
  Rejections (collision, not one printable char, duplicate, empty
  command) are joined into the status line. A key reaches `custom_key`
  after `handle_pane_key` declined it: `custom::expand` fills the
  placeholders from the Log / Branches / Status cursors (shell-quoted;
  a missing one is an error), `confirm` goes through
  `PendingConfirm::Op`, `GitOp::Custom` runs `sh -c` (120 s, both
  streams, `[exit N]` on failure) and `merge_custom` opens `CustomOut`:
  a `Buffer::readonly` popup (the viewer rule; `q` in normal mode or
  `Esc` closes) and refreshes. Here lists the live ones per pane
  (`custom_hints`), `?` all of them (`custom_help`; strings interned
  once, `views::intern`).

Tests: `ops::{reflog, worktree, bisect, custom}::tests`,
`ops::commit::tests::{each_reset_kind, cherry_pick_and_revert}`,
`ops::branch::tests::tags_create_list_delete_push`,
`ops::pr::tests::checkout_and_merge_argv`, and `views_tests` (fixture
repos through the keys: cherry-pick clean / range / conflicting, revert,
reset soft and hard-typed, tags with a local origin, reflog reset,
worktree add / switch / remove, a local submodule through the child env,
PR checkout / merge through a fake `gh`, bisect with the title text,
custom commands with every placeholder and a collision report, the
help tables, the ASCII screens, the windowed 10k reflog;
`probe_reflog_10k_pane_frame` is the ignored measurement).

## Stashes (pane and the `T` popup)

| Key | Action |
| --- | ------ |
| `a` / `p` | Apply / pop the **cursor** stash (`stash apply|pop stash@{n}`) |
| `d` | Drop it (`y/N`) |
| `n` | Stash push form: message, `--keep-index`, `--include-untracked`, `--staged` |
| `r` | Rename: git has none, so `ops::stash::rename` drops the entry and `git stash store`s its commit again with `On <branch>: <message>` - it becomes `stash@{0}`, and the status line says so |

## Discard (Preview and review)

`d` on a hunk in the Preview (an unstaged `diff: <path>` only) or in the
unstaged work-tree review, `V` then `d` for lines: a reverse-mode patch
(its new side is the work tree: unselected additions kept as context,
unselected removals dropped - `DiffView::discard_patch` /
`review::diff::hunk_patch(.., reverse = true)`) piped to `git apply
--reverse` **without** `--cached`, after `y/N`. The index is untouched.
The review re-lists and re-diffs the file (`run_review_discard`), the
Preview reloads (`GitOutcome::Discarded`). Untracked files are
discarded with `d` in Status. `o` in the Preview opens the file at the
cursor's new-side line (`DiffView::current_new_line`).

## Copy

`y` copies the branch name (Branches), the path (Status) or the short
SHA (Log; `Y` the full one) through `GitTab::clipboard` (arboard; tests
swap in a no-op) and says `copied <what>: <text>`; `last_copied` keeps
it.

A created PR's URL is copied by itself: after `gh pr create` succeeds
(the PR editor's `:wq` and the ship pipeline's PR step) `copy_created_pr`
takes the URL - the last line of gh's output that is a whole `https://`
URL (`ops::pr::created_url`; gh's warnings come before it) - puts it on
`GitTab::clipboard` and the status line says `PR #123 created: <url>
(copied)` (`ops::pr::created_message`). A failed copy keeps the URL
shown with `(copy failed: <reason>)` and never makes the create an
error. The clipboard is arboard in the process that owns the session,
which under the daemon is the server on the user's own machine (the
socket is local), so the copy lands on their clipboard; there is no
client-side copy path (no `ClientOp`, no OSC 52). Tests:
`ops::pr::tests::the_url_is_the_last_https_line_of_gh_output`,
`ship_tests::a_created_pr_url_is_copied_and_the_status_says_so`,
`a_failed_copy_keeps_the_url_and_the_create_succeeds`,
`the_ship_pipeline_copies_its_pr_url_too` (a recording clipboard, a
fake `gh` that warns before the URL).

## Interactive rebase

`I` in the Log pane opens the rebase planner. Base = the commit
under the cursor; the planner walks `<base>..HEAD` and lets the user
pick / squash / fixup / drop / edit each commit and add `exec` lines.
`Enter` runs `git rebase --interactive <base>` with
`GIT_SEQUENCE_EDITOR` injecting the planner's todo (`rebase_todo`;
`.git/kludge-rebase-todo`) and `GIT_EDITOR=true` auto-accepting
combined squash messages. An `edit` stops the rebase (the header says
so); amend (`a` / `A`) and `Y` continues.

| Key                    | Action                                |
| ---------------------- | ------------------------------------- |
| `I` (Log)              | Open the planner for the cursor commit as base |
| `j` / `k` (in popup)   | Move row cursor                       |
| `J` / `K`              | Reorder: move current row down / up   |
| `p` / `s` / `f` / `d`  | Set action (pick / squash / fixup / drop); `d` on an exec line removes it |
| `e`                    | Edit: stop after this commit to amend it |
| `x`                    | Add an `exec <command>` line after the row (form) - was "execute" before v3.23 |
| `Enter`                | Execute the rebase                    |
| `q` / `Esc`            | Cancel (no rebase started)            |
| `Y` (any focus)        | Continue what is in progress: `rebase` / `merge` / `cherry-pick` / `revert --continue` (by `in_progress`; nothing: `nothing in progress`) |
| `N` (any focus)        | Abort it (`--abort`)                  |

## Pull requests (via `gh`)

`H` opens a modal PR popup that shells out to the `gh` CLI. Three
sub-modes inside the popup: list (`gh pr list`), detail
(`gh pr view`), and threads (`gh api … /comments`). All actions
live in `lib.rs::handle_pr_key`, the data fetches in
`git/cmd.rs` (`pr_list`, `pr_view`, `pr_review_threads`,
`pr_review_approve_with_file`, `pr_comment_with_file`,
`pr_review_reply_with_file`).

| Key (in popup)        | Action                                            |
| --------------------- | ------------------------------------------------- |
| `j` / `k` (list)      | Select PR                                         |
| `R` (list)            | Re-run `gh pr list`                               |
| `n` (list)            | Create a PR — the review of the branch against its base opens first (popup closed); `p` there writes it (below) |
| `Enter` / `l` (list)  | Detail (`gh pr view`)                             |
| `a` (detail)          | Approve — body via the inline kludge-editor modal, then `gh pr review --approve --body-file` |
| `c` (detail)          | Comment — body via the inline kludge-editor modal, then `gh pr comment --body-file` |
| `t` (detail)          | Threads — open the review-comment sub-view (`gh api … /comments`, plus a GraphQL listing for resolve state) |
| `x` (threads)         | Resolve / unresolve the selected thread (`gh api graphql`); resolved ones are dimmed, `[resolved]` |
| `o` (list / threads)  | `gh pr view --web` (on the worker) |
| `j` / `k` (threads)   | Select thread (left list shows path:position; right pane shows the chain) |
| `r` / `Enter` (threads) | Reply — inline editor; posts via `gh api -X POST … /replies` |
| `o` (detail)          | `gh pr view --web`                                |
| `h` / `Backspace`     | Back (detail → list, threads → detail)            |
| `q` / `Esc`           | Close                                             |

**Creating a PR: the review first, `p` writes it.** `n` in the popup's
list or in the PRs pane (`pr_start_range`) dispatches `GitOp::PrRange`
(footer `PR: preparing <branch>...`); the worker runs
`ops::pr::pr_range` (argv builders beside it, every `git` through
`ops::run`): the head branch (`rev-parse --abbrev-ref HEAD`; `HEAD` ->
`PR: HEAD is detached - check out a branch first`), the base
(`symbolic-ref --short refs/remotes/origin/HEAD` minus `origin/`, else
`main`), a best-effort `fetch -q origin <base>` (`GIT_TERMINAL_PROMPT=0`,
15 s cap, its failure ignored - offline works), `base_ref` =
`origin/<base>` when `rev-parse --verify --quiet` finds it else
`<base>`, `merge-base <base_ref> HEAD`, `rev-parse HEAD`, the commits
(`ops::pr::range_log_argv`: `log --reverse --no-merges --format=%h %s
<mb>..<head_sha>`, oldest first, a merge of the base into the branch
left out; none -> `PR: nothing to create - <head> has no commits over
<base_ref>`) and the `diff --stat` summary line.
`GitOutcome::PrRange(Ok)` closes the popup and opens
`ReviewTarget::Range { base: merge_base, head: head_sha, pr: None }`
with `ReviewUi::pr_create` set (`PrCreate { base_branch, base_ref,
head_branch, merge_base, head_sha, commits }`; `R` keeps it -
`open_review` carries it with the folds when the target id is the same);
the stat line is the review's first message. `p` (`Cmd::CreatePr`) ->
`pr_start_create_from(PrCreate)`: `.git/KLUDGE_PR_CREATE.md` from
`pr_create_review_template` (`# Merging into:`, `# From branch:`, `#
Commits:` and one `#   <sha> <subject>` per commit -
`parse_pr_create_meta` ignores those, the `#` strip drops them), the
body modal (drawn and keyed above the review) and the LLM draft
(`spawn_pr_create_draft`) over **the review's range** (`merge_base..
head_sha`, never recomputed from `origin/<base>`).

**The description's prompt (`src/pr_draft.rs`)** - one builder for this
draft and the ship pipeline's PR step. `pr_draft::gather(repo, base,
head, Some((mb, head)))` runs `range_log_argv` (so the prompt's commits
are the review's list), `git diff --stat=72` and `git -c
core.quotepath=off diff --no-ext-diff <mb>..<head>` through `ops::run`;
`build_prompt` lays out: the ask (`describe what the change does and
why, from the diff`), the stat (40 lines and its summary), `=== DIFF (k
of n files, at most 80 lines each) ===` - each file's section, `index`
lines dropped, cut at `FILE_LINES` = 80 lines (lines at 240 chars),
packed in git's order into `DIFF_BUDGET` = 12 000 chars (less when the
rest is long) - then `=== CHANGED BUT NOT IN THE DIFF ABOVE ===`
naming every file it left out with `(+a -d, why)`: a lock / generated
file (`Cargo.lock`, `package-lock.json`, `yarn.lock`, `pnpm-lock.yaml`,
`poetry.lock`, `uv.lock`, `*.min.js`, `*.map`, `*.snap` -
`skipped_reason`), `binary`, `over the size budget`; last the commit
subjects as `=== COMMIT SUBJECTS (context only, not the outline) ===`
(30, then `... and N more`). The whole prompt stays under `PROMPT_MAX` =
16 000 bytes (the work agent's 8k-token context). The system prompt
`pr_draft::SYSTEM_PROMPT`: title line (<= 72, imperative), blank, a
summary paragraph (what and why), 3-6 `- ` bullets by area in terms of
behaviour from the diff (never the commit messages restated), then the
plain line `Notes for reviewers:` and 2-4 `- ` bullets (risky spots,
what to test, follow-ups); no `#` line anywhere (the create path drops
them), no fences, no preamble. Tests: `pr_draft::tests` (a fixture with
`main` two commits, a branch of three plus a merge of `main`: the real
file's hunks, not `Cargo.lock`'s, the large file named over budget, no
`main`-only commit, no merge subject, the review's commits = the
prompt's; the budget under a 500-commit, 200-file history; the system
prompt text; `PR_DRAFT_DUMP=1` prints the fixture's prompt) and
`ship_tests::a_pr_is_created_from_the_review_of_its_branch` (the echo
agent hands back the new system prompt and the diff). `:q!` returns to the review
(`PR create aborted` in its footer). `:wq` -> `finalize_pr_action` ->
`gh pr create --title --body-file --head --base`; success closes the
review, the URL goes on the clipboard and the footer (`PR #n created:
<url> (copied)`, see Copy) and the PR pane (and an open popup's
list) refreshes; a failure stays on the review with gh's error in its
footer. There is no other way to the create editor (the ship pipeline's
PR step is its own). Tests: `ops::pr::tests::pr_range_argv` /
`the_base_branch_falls_back_to_main`,
`review::tests::p_writes_the_pr_from_the_review_of_one`,
`pr_meta_tests::the_commit_lines_are_not_meta`,
`ship_tests::a_pr_is_created_from_the_review_of_its_branch` (fake `gh`:
nothing over `main`, the review title and files, `:q!`, the template,
`:wq` -> `pr create ... --head feature --base main`, detached HEAD), and
the glyph guard's `git:review-pr-create`.

## Blame view

`gb` in the Preview pane opens a popup showing
`git blame --date=short` for the file under the cursor.
Identifies the file by walking backward from the cursor to the
nearest `diff --git a/… b/…` header. `j` / `k` navigate; `g` / `G`
top / bottom; `q` / `Esc` close.

## Conflict resolution

Conflicts are resolved in the review view: `ReviewTarget::Conflicts`
(`id()` `conflicts`, title `conflicts (N files)` -
`ReviewUi::title_label`). Entry points: `Enter` on a `U/U` Status row
(that file selected), `M` in Status (the cursor's file when conflicted,
else the first; `no conflicted (U/U) files` without one), and any merge
/ rebase / pull / base sync / cherry-pick / revert that stops on
conflicts (`open_conflict_after_refresh`). The old flat resolve popup
(`ResolveUi`) is gone.

**The diff.** The listing is `git diff --name-only --diff-filter=U`;
each file is a `FileEntry` with status `U` whose sides are
`Side::Conflict { path, theirs }` (counts `+theirs -ours` lines from
the blocks: `review::diff::conflict_entry`). The worker reads the
work-tree file and `conflict.rs` parses its `<<<<<<< ours` /
`=======` / `>>>>>>> theirs` blocks (a diff3 `|||||||` base section is
kept apart, in neither side - a resolve never leaves it behind) and
builds two texts: **ours** (every block replaced by its ours lines) and
**theirs** (by its theirs lines), plus each block's line range in
both texts and in the file (`conflict::Info` / `Span`). The section's
diff is the ordinary `similar` diff of ours (old) vs theirs (new), so
the unchanged runs fold, each block is a change run, and `t` shows ours
| theirs side by side. Never cached: the file is read on every diff,
so a resolve or a hand edit shows at once. A note row under the header
names the labels (`ours: HEAD | theirs: origin/main`); a file with no
block left shows only `no conflicts left - s marks it resolved`.

| Key (conflicts review) | Action |
| --- | ------ |
| `r o` / `r t` / `r b` (diff) | Resolve the block(s) of the hunk under the cursor as ours / theirs / both (ours then theirs): a changed row's run, a context row's whole hunk; a block matches when its ours range meets the run's old range (an empty ours side: its theirs range, else its position). On the header, a fold or a note: every block of the file |
| `r o` / `r t` / `r b` (list) | The same for every block of the file |
| `r u` | Undo: `git checkout -m -- <file>` puts the markers back |
| `s` (list or diff) | Mark resolved: `git add -- <file>` when no block is left (checked again on the worker - disk wins), the file leaves the list; with blocks left, `N conflicts left in <file>` |
| `o` | Open in the Editor at the work-tree line (`Info::worktree_line`), for hand edits; `R` reloads after |
| `u` `+` `U` `d` | Refused with a message (no staging here) |

A resolve rewrites the work-tree file (`conflict::resolve`: the
rebuild from `conflict.rs`, nothing staged; a file whose block count
changed since the review saw it is refused - `R` reloads) on the worker
and comes back as `ReviewApplied` with a fresh entry, so that one
section re-diffs in place (fold state kept, the cursor's row restored -
`ReviewUi::restore_cursor`). `s` goes through `run_review_stage` and
re-lists; when the listing comes back empty the review closes and the
footer says `all conflicts resolved - Y continues the <merge | rebase |
cherry-pick | revert>, N aborts`. Tests: `conflict::tests::*` (parse /
rebuild / sides / ranges / diff3 / CRLF / malformed),
`conflict_tests::a_hunk_resolves_only_its_block_and_r_u_restores_the_markers`,
`merging_the_base_from_the_pull_form_resolves_in_the_review`; the glyph
guard's `git:review-conflicts` (and `@160x50` split).

## Pull request creation

The **create** template (`pr_create_review_template`) starts with
editable comment lines, then the draft below a blank line:

```
# Merging into: main      <- the base (`symbolic-ref refs/remotes/origin/HEAD`, else main)
# From branch:  feature/x <- the current branch
# Commits:
#   abc1234 first subject  <- the review's commits, oldest first
```

Edit `# Merging into:` to retarget the PR (e.g. to `develop`); edit
`# From branch:` to PR from a different branch. `parse_pr_create_meta`
extracts them from the raw text *before* `#`-stripping, so they
survive the comment filter that the title / body go through (it still
reads the legacy `# Base:` / `# Head:` spellings).

Approve / comment / create all share `start_commit`'s **inline body
modal** flow — write a template under `.git/` (commit message or PR
body), open it in a kludge `Buffer` popup (no shell-out), and on
`EditOutcome::Quit` either run the corresponding command (`git
commit -F`, `gh pr review --approve --body-file`, `gh pr comment
--body-file`, or `gh pr create --title … --body-file … --head …
--base …`) or delete the file and abort. Lines starting with `<` or
`#` are stripped (the templates use HTML-comment / `#`-comment
headers so they survive a markdown editor).

## Configuration

Configure repos in `~/.kludge/config.toml`:

```toml
[git]
repos = [
  "~/source/rust",          # parent dir — scanned for child repos
  "~/source/rust/myutils",  # repo itself — included directly
  "~/work",                 # any depth (up to 4 levels) of nesting
]
```

Each configured path is treated as **either** a repo itself or a
container whose subtree is walked up to 4 levels deep. A directory
counts as a "real" repo only when **both**:

1. it has a resolvable git directory — `<dir>/.git/` with `HEAD`,
   or `<dir>/.git` is a gitlink file pointing at one (submodule /
   linked-worktree case), or `<dir>` itself is a bare repo
   (`HEAD` + `objects/` at the top), **and**
2. it has at least one commit — `packed-refs` exists, or any file
   under `refs/` (recursive, depth 4).

That second clause drops the `uv init` / `git init` scaffolded-but-
never-committed case — those have a HEAD but no refs and were
cluttering the dropdown when broad roots like `~/source` were
configured. We stop descending into a directory once it's
recognized as a repo, so `~/source` containing
`~/source/rust/myutils/` works. Hidden dirs and
`node_modules`/`target`/`build` are skipped to keep scans cheap.

When the list is empty (or no `.git` directory is found under any
of the configured paths), the tab renders an explicit error
pointing the user back to the config file. After editing the file,
press `r` to rescan without restarting kludge.

All of v1's listed scope (hunk-level staging, stash management,
interactive rebase, conflict resolution UI, blame, PR threads +
replies) is in. Remaining v2 candidates: suggestion blocks
inside replies (`\`\`\`suggestion`); inline per-line comments
keyed off the Diff pane (needs position → GitHub-position
mapping); a diff3 base column in the conflicts review.

## The `?` Here section

`hints` was already per state (each pane, the review view, the PR /
stash / blame / rebase popups, the message editor, the repo
dropdown, a confirm), so `hint_row` is `hints()` and `help_here` titles
it `Here: <state>` (`Here: Status pane`, `Here: Preview pane`, `Here: PR
detail`, ...); the review view's Here is the whole `review::KEYS` list.
The review view's own footer stays.
