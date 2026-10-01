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
`kludge_tab_api::overlay::clear`, so it sits on the opaque `[ui]
overlay_background`. Opened with a `ReviewTarget`:

| Target | From | Diff |
| ------ | ---- | ---- |
| `Worktree { staged: false }` | `Enter` on an unstaged Status file | index vs work tree (+ untracked files) |
| `Worktree { staged: true }` | `Enter` on a staged-only Status file | HEAD vs index |
| `Commit(sha)` | `Enter` in Log | first parent (empty tree for a root) vs commit |
| `Range { base, head, pr }` | `Enter` in PRs | merge base vs head; the worker resolves both (`cmd::resolve_pr_range`: `headRefOid` if local, else `git fetch -q origin pull/<n>/head`) |
| `Stash(n)` | `Enter` in Stashes | `stash@{n}^1` vs `stash@{n}` |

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
unchanged regions folded to `... N unchanged lines`. The header shows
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
  before and two after; after that, whatever is on screen once the
  in-flight batch lands (`ReviewUi::refresh_visible`). A diff still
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

### Viewed marks

Per `(repo root, target id, path)`; stored in KV table
`git/review/viewed` as one row per `(repo root, target id)` whose value
is the JSON list of viewed paths (one `get` per open). Target ids:
`worktree:unstaged`, `worktree:staged`, `commit:<sha>`, `pr#<n>`,
`range:<base>..<head>`, `stash@{n}`. Loaded on the worker; the tab
mirrors them in memory (`viewed_mem`) so a reopen doesn't race the
write it just queued.

### Review keys

| Key | Action |
| --- | ------ |
| `j` / `k` | Row (file list or diff) |
| `J` / `K` | Next / previous hunk (crosses files) |
| `]f` / `[f` | Next / previous file; the list follows |
| `g` / `G`, `PgUp` / `PgDn` | Top / bottom, page |
| `zc` / `zo` / `za` | Collapse / expand / toggle the current file |
| `zM` / `zR` | Collapse / expand every file |
| `x` / `X` | More context on a fold / no folds in this file |
| `/`, `n` / `N` | Search the diff |
| `v` | Mark viewed, jump to the next unviewed file (toggles in the list) |
| `o` | Open in the Editor at the new-side line (`TabAction::OpenAt`) |
| `y` | Yank the line |
| `s` / `u`, `V` | Stage / unstage the hunk or the selected lines |
| `h` / `l`, `Enter` | File list / diff; `Enter` or `l` on a file jumps to it |
| `t` | Unified / side by side (remembered for the session; unified under a 120-col diff pane) |
| `h` / `l` (split) | Scroll both halves sideways; `h` at column 0 goes to the file list |
| `c` (list) | Collapse / expand that file |
| `R` | Re-list and re-diff |
| `q` / `Esc` | Close (`Esc` first clears a `V` selection) |

No Ctrl / Alt (the handler ignores both); `z`, `]`, `[` report their
pending level through `Tab::which_key`.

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

## Navigation

| Key            | Action                                  |
| -------------- | --------------------------------------- |
| `r`            | Open the repo dropdown                  |
| `R`            | Refresh status / branches / log         |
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

| Key                     | Action                                |
| ----------------------- | ------------------------------------- |
| `j` / `k` / `↓` / `↑`   | Move cursor (skips folded bodies)     |
| `gg` / `G`              | Top / bottom                          |
| `Home` / `End`          | Top / bottom                          |
| `Ctrl-d` / `Ctrl-u`     | Half-page down / up                   |
| `Ctrl-f` / `Ctrl-b`, `PgDn` / `PgUp` | Full page down / up      |
| `za`                    | Toggle the hunk under the cursor      |
| `zo` / `zc`             | Open / close the hunk under the cursor |
| `zM` / `zR`             | Fold all / unfold all                 |
| `B` / `S` / `L`         | Leave the diff pane (focus Branches/Status/Log) |

## Staging & commit

| Key            | Action                                  |
| -------------- | --------------------------------------- |
| `s` (Status)   | Stage the file at the cursor (`git add`) |
| `u` (Status)   | Unstage (`git restore --staged`, falls back to `git reset HEAD`) |
| `A` (Status)   | Stage all (`git add -A`)                |
| `U` (Status)   | Unstage all (`git restore --staged .`, falls back to `git reset HEAD`) |
| `d` (Status)   | Discard (`y/N` confirm). Tracked → `git restore`; untracked → `rm`. |
| `c`            | Commit — opens an **inline kludge-editor modal** on `.git/COMMIT_EDITMSG` (vim modes, no shell-out). `:wq` / `ZZ` runs `git commit -F`; `:q!` / `ZQ` aborts. Empty (post-comment-strip) message aborts. |

Status pane uses a two-glyph `XY` column (left = staged / index,
right = unstaged / working tree) backed by `FileStatus.xy`. The
title bar shows live counts (`staged N | unstaged M`) so the user
can verify what `git commit` would pick up at a glance.

## Branches & remote

| Key            | Action                                  |
| -------------- | --------------------------------------- |
| `Enter` (Branches) | Check out the selected branch. `y/N` confirm if the working tree has uncommitted changes. |
| `P`            | Push (`git push`)                       |
| `p`            | Pull (`git pull --ff-only`)             |

After any successful write op, the tab refreshes status/branches/log
so the UI reflects the new state. Failures land in the footer
status line.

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
| `n` (list)            | Create a PR — inline editor for Base/Head/title/body, then `gh pr create` |
| `Enter` / `l` (list)  | Detail (`gh pr view`)                             |
| `a` (detail)          | Approve — body via the inline kludge-editor modal, then `gh pr review --approve --body-file` |
| `c` (detail)          | Comment — body via the inline kludge-editor modal, then `gh pr comment --body-file` |
| `t` (detail)          | Threads — open the review-comment sub-view (`gh api … /comments`) |
| `j` / `k` (threads)   | Select thread (left list shows path:position; right pane shows the chain) |
| `r` / `Enter` (threads) | Reply — inline editor; posts via `gh api -X POST … /replies` |
| `o` (detail)          | `gh pr view --web`                                |
| `h` / `Backspace`     | Back (detail → list, threads → detail)            |
| `q` / `Esc`           | Close                                             |

## Interactive rebase

`I` in the Log pane opens the rebase planner. Base = the commit
under the cursor; the planner walks `<base>..HEAD` and lets the user
pick / squash / fixup / drop each commit. Execute runs
`git rebase --interactive <base>` with `GIT_SEQUENCE_EDITOR`
injecting the planner's todo file (`.git/kludge-rebase-todo`) and
`GIT_EDITOR=true` auto-accepting combined squash messages.

| Key                    | Action                                |
| ---------------------- | ------------------------------------- |
| `I` (Log)              | Open the planner for the cursor commit as base |
| `j` / `k` (in popup)   | Move row cursor                       |
| `J` / `K`              | Reorder: move current row down / up   |
| `p` / `s` / `f` / `d`  | Set action (pick / squash / fixup / drop) |
| `x` / `Enter`          | Execute the rebase                    |
| `q` / `Esc`            | Cancel (no rebase started)            |
| `Y` (any focus)        | `git rebase --continue` after `M` resolves |
| `N` (any focus)        | `git rebase --abort`                  |

## Blame view

`gb` in the Preview pane opens a popup showing
`git blame --date=short` for the file under the cursor.
Identifies the file by walking backward from the cursor to the
nearest `diff --git a/… b/…` header. `j` / `k` navigate; `g` / `G`
top / bottom; `q` / `Esc` close.

## Conflict resolution

`M` in the Status pane on a `U/U` row opens the resolve popup.
Parses the file's `<<<<<<<` / `=======` / `>>>>>>>` markers into a
linear list of hunks; each hunk gets a per-row choice
(`o` = ours, `t` = theirs, `b` = both — ours then theirs). On `w` /
`Enter` we rebuild the file from the choices, write it back, and
`git add` it (clearing the merge entry). Diff3-style base blocks
aren't yet split out — they appear inside `theirs` as raw lines.
Pair with `Y` (rebase continue) when resolving mid-rebase.

The **create** template starts with two editable comment lines:

```
# Base: main            ← detected via `git symbolic-ref refs/remotes/origin/HEAD`
# Head: feature/x       ← current branch
#
# … title and body below …
```

Edit `# Base:` to retarget the PR (e.g. to `develop`); edit
`# Head:` to PR from a different branch. `parse_pr_create_meta`
extracts them from the raw text *before* `#`-stripping, so they
survive the comment filter that the title / body go through.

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
mapping); diff3-style base section in the resolve popup.

## The `?` Here section

`hints` was already per state (each pane, the review view, the PR /
stash / blame / resolve / rebase popups, the message editor, the repo
dropdown, a confirm), so `hint_row` is `hints()` and `help_here` titles
it `Here: <state>` (`Here: Status pane`, `Here: Preview pane`, `Here: PR
detail`, ...); the review view's Here is the whole `review::KEYS` list.
The review view's own footer stays.
