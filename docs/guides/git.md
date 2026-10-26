# Git tab

A lazygit-style browser for the repos under `[git] repos` in the
`config` document (or whichever repo the tab you came from is
in). It opens on the repo you launched kludge in: the session's
directory is walked up to the nearest `.git` (a linked worktree or a
submodule counts as its own checkout), and that repo is selected -
listed first in the `r` dropdown, marked `(cwd)`, when `[git] repos`
doesn't name it. Launched outside any repo, the tab shows the first
configured entry and the status line says `not a git repo: <dir>;
showing <name>`. A repo you pick from the dropdown stays picked for the
session. Two views: the **default view** for moving around, and the
full-tab **review view** for reading a change.

## Default view

```
+ Status  staged 1 | unstaged 1 | untracked 0 -+ + diff: src/lib.rs ---------------------------+
| M. staged      README.md                     | |  diff --git a/src/lib.rs b/src/lib.rs        |
| .M unstaged    src/lib.rs                    | |  @@ -10,6 +10,7 @@                           |
+----------------------------------------------+ |   fn main() {                                |
+ Branches ------------------------------------+ |  +    run();                                 |
| * main                                       | |                                              |
|   feature/x                                  | |                                              |
+----------------------------------------------+ |                                              |
+ Log -----------------------------------------+ |                                              |
| a1b2c3d fix the flake                        | |                                              |
| d4e5f6a add the review view                  | |                                              |
|                                              | |                                              |
+----------------------------------------------+ |                                              |
+ Stashes 1 -----------------------------------+ |                                              |
| stash@{0} on main: WIP                       | |                                              |
+----------------------------------------------+ |                                              |
+ PRs 2 ---------------------------------------+ |                                              |
| #41 pass Add review view @ann                | |                                              |
| #40 fail Fix flake      @bob                 | |                                              |
+----------------------------------------------+ +----------------------------------------------+
```

lazygit's shape: a left column of stacked panes and the Preview as the
main pane. The column is `max(34, 38%)` of the tab wide (at most 60).
Each pane is as tall as its rows plus its border — Status up to 35% of
the column, Branches up to 25%, Stashes up to 6 rows, PRs up to 8 — and
Log takes the rest. On a short terminal the unfocused panes shrink
first (to a title and one row), so the pane you're in keeps its size.

From 180 columns the view has three columns: **Branches / Log**
(30% of the width, Branches up to 30% of the height, Log the rest),
then **Status / Stashes / PRs** (22%; Status up to 40% of the height
and never under 4 rows, Stashes up to 25%, PRs the rest — rows PRs
don't need go back to Status, then Stashes), then the Preview. `j` /
`k` stay in their column (Branches > Log; Status > Stashes > PRs) and
`h` / `l` move column to column, landing on the pane level with the
cursor.

- **Status** — `XY` columns (index / work tree). The title carries
  `staged N | unstaged M | untracked K`, and `ahead A behind B` when the
  branch has an upstream (a narrow pane shows `S1 U2 ?1 ^A vB`).
- **PRs** — open PRs from `gh pr list` with their check status
  (`pass` / `fail` / `pend` / `-`). Refreshed with the tab, at most once
  a minute; `R` forces it. Without `gh` the pane says `gh not found`.
- **Stashes** — `git stash list`.
- **Preview** — the first screenful of the diff under the Status / Log
  cursor, updated as you move. `D` focuses it; `]` / `[`, `s` / `u`
  (hunk staging), `za` / `zM` / `zR` and `gb` (blame) work there as
  before.

| Key | Action |
| --- | ------ |
| `B` / `S` / `L` / `D` / `O` / `Z` | Focus Branches / Status / Log / Preview / PRs / Stashes |
| `h` / `l` | Preview -> the left pane you were last in / left column -> Preview (three columns: column to column) |
| `j` / `k` | Move the cursor |
| `Enter` | Review what's under the cursor (Status file, Log commit, PR, stash); on a branch, check it out |
| `s` / `u` / `d`, `+` / `U` | Stage / unstage / discard the file; stage all (the status line says `staged all (N files)`) / unstage all |
| `c` | Commit (inline editor, LLM draft) |
| `P` / `p` | Push / pull popup |
| `H` / `T` | PR popup (create / approve / comment / threads) / stash popup |
| `I`, `Y` / `N` | Interactive rebase; continue / abort the rebase, merge, cherry-pick or revert in progress |
| `M` | Resolve conflicts (the conflicts review; `Enter` on a `U/U` file too) |
| `r` / `R` | Repo dropdown / refresh |

Some keys mean something else in one pane - `?` lists the focused
pane's keys first. The sections below are per pane.

### Commits (Status and Log)

- `a` in Status amends HEAD: the editor opens on its message, `:wq`
  runs `git commit --amend` with what is staged. `A` amends keeping the
  message (`--no-edit`). Amending a commit that is already on its
  upstream asks first - you'd need a force push.
- `r` in Log rewords the commit under the cursor: the editor opens on
  its message. HEAD is amended (staged changes stay staged); an older
  commit goes through `git rebase -i` with that commit marked `reword`,
  the way lazygit does it (a dirty tree is autostashed). Merge commits
  can't be reworded.
- The rebase planner (`I`) adds `e` (stop after a commit to amend it;
  `Y` continues) and `x` (an `exec <command>` line after the row);
  `Enter` runs it.

### Branches

The pane lists local branches with `^ahead v behind` against their
upstream and `-> origin/x`, then a `+ remotes/ (N)` row: `Enter` opens
the remote branches. Its title says how far your branch is from the
base branch (what `origin/HEAD` points at, else `main`):
`Branches | vs origin/main: ^2 v5` - two commits of yours not on main,
five on main you don't have yet.

| Key | Action |
| --- | ------ |
| `Enter` | Check out; a remote branch becomes a local branch tracking it |
| `n` | New branch from the cursor branch (checked out) |
| `d` / `D` | Delete (`-d`, y/N) / force delete (`-D`, type the branch name) |
| `R` | Rename |
| `m` | Merge into HEAD (a `--no-ff` toggle in the prompt) |
| `b` | Rebase HEAD onto it |
| `f` | `git fetch --all --prune` |
| `u` | Make it HEAD's upstream |
| `y` | Copy the name |
| `w` | Worktrees (below) |
| `M` | Submodules (below) |

`P` asks how to push: plain, `--force-with-lease` (you type the branch
name to confirm) or `-u origin <branch>` (picked for you when the
branch has no upstream). `p` asks how to pull: ff-only, rebase or
merge - and, on any branch but the base, **`merge origin/main`** (bring
main into your branch) or **`rebase onto origin/main`** (replay your
commits on top of it). Both fetch `origin/main` first. A merge, rebase
or pull that stops on conflicts opens the conflicts review (below) on
the first conflicted file; `Y` continues, `N` aborts, and the header
says `REBASE in progress` / `MERGE in progress` until it's done.

### Log

The Log is `git log --graph --all`: every branch, merges included, the
graph drawn in plain ASCII. It loads 200 commits; `G` (or moving past
the last row) loads 200 more.

| Key | Action |
| --- | ------ |
| `/` | Search: `text` searches messages, `s/text` the changes (`-S`), `a/name` authors; empty clears |
| `f` | One file's history, across renames |
| `M` | Show / hide merge commits |
| `y` / `Y` | Copy the short / full SHA |
| `c` | Check the commit out (detached HEAD, y/N) |
| `r` | Reword |
| `C` | Cherry-pick the commit onto HEAD (or the `V` range, oldest first) |
| `V` | Start a range at the cursor; move, then `C` picks it (`V` / `Esc` clears) |
| `v` | Revert the commit (`--no-edit`, y/N; a merge reverts against its first parent) |
| `g` | Reset HEAD to the commit: soft / mixed / hard (hard: type `hard`) |
| `t` | Tag the commit: a name, and a message for an annotated tag |
| `T` | The tag list: `d` delete (y/N), `p` push to the remote, `y` copy |
| `Z` | The reflog in the Log's place (below) |
| `B` | Bisect (below) |
| `Home` / `G` | Top / bottom (`g` is reset, lazygit's key) |

A cherry-pick or revert that stops on conflicts opens the conflicts
review like a merge does; `Y` continues, `N` aborts (`CHERRY-PICK in progress`
/ `REVERT in progress` in the header).

### Reflog: undo

`Z` in the Log pane lists HEAD's reflog in the Log's place, newest
first: `HEAD@{n}  sha  action  subject` (`commit`, `checkout`, `reset`,
`rebase (finish)`, ...). `Enter` reviews the commit HEAD was at; `g`
resets to it with the same soft / mixed / hard popup - after a bad
reset, rebase or amend, `Z`, `j` to the entry before it, `g` is the
undo. `y` copies the SHA, `Home` / `G` / `PgUp` / `PgDn` move, `Z` or
`Esc` goes back to the log. Only the rows on screen are drawn, so a
10k-entry reflog scrolls like a short one.

### Bisect

`B` on a Log commit starts `git bisect` with that commit as bad and
asks for a good one (a SHA, tag or ref). The Log title then says
`bisect: testing <sha> (N steps left)` and the cursor sits on the commit
under test after every step: `Enter` reviews it, `g` / `b` mark it good
/ bad, `s` skips it. When git names the culprit the title says
`bisect: <sha> is the first bad commit - R resets`; `R` (`git bisect
reset`) ends it any time. A bisect started outside kludge shows up the
same way.

### Worktrees and submodules

`w` in Branches lists the worktrees (`*` marks the main one): `Enter`
makes the tab's repo that worktree, `a` adds one (a branch - created
when it doesn't exist - and a path, by default `../<repo>-<branch>`),
`d` removes one (y/N; never the main one). `M` lists the submodules
with their state (`ok`, `not initialized`, `other commit`): `u` runs
`git submodule update --init` on the one under the cursor, `Enter` opens
it as the tab's repo. `R` reloads either list, `q` / `Esc` closes.

### PRs pane

Besides `Enter` (review) and `o` (browser): `c` checks the PR's branch
out (`gh pr checkout <n>`); `m` merges it - pick merge / squash /
rebase, then type the PR number to confirm (`gh pr merge <n>
--merge|--squash|--rebase`); `n` creates a PR from the current branch
(see [Creating a PR](#creating-a-pr)).

### Custom commands

`[git] commands` in the config binds plain keys to shell commands:

```toml
[[git.commands]]
key = "x"
name = "show stat"
command = "git show --stat {sha}"
confirm = false
```

`{sha}`, `{branch}` and `{file}` are the commit under the Log cursor,
the branch under the Branches cursor and the file under the Status
cursor (shell-quoted). A command works in the panes its placeholders
name - `{sha}` in Log, `{branch}` in Branches, `{file}` in Status - and
in every list pane when it names none. It runs with `sh -c` in the repo
(the session's profile env applied); its output opens in a read-only
vim viewer (`q` / `Esc` closes), and the tab refreshes after.
`confirm = true` asks y/N with the expanded command first. A key that
is a built-in where the command would work (or taken by an earlier
command, or not one plain character) is skipped, and the status line
says which. `?` lists the live ones under the pane's keys and every one
under "custom commands".

### Stashes

In the Stashes pane (and the `T` popup) every key acts on the stash
under the cursor: `a` apply, `p` pop, `d` drop (y/N), `n` stash push
(message, `--keep-index`, `--include-untracked`, `--staged`), `r`
rename. git can't rename a stash, so `r` drops it and stores the same
commit again with the new message - it comes back as `stash@{0}`.

### Discarding parts of a file

In the Preview of an unstaged file, `d` discards the hunk under the
cursor from the work tree; `V` selects lines first, so `V` ... `d`
discards just those. The same keys work in the unstaged review. Both
ask y/N and leave the index alone. `d` on an untracked file in Status
deletes it (it asks first). `o` in the Preview or Status opens the file
in the Editor.

### When something fails

A failed commit, push, pull, merge, rebase, amend or PR write keeps
everything git (or `gh`) printed - stdout and stderr, colours removed.
When that is more than one line - a pre-commit hook that reformatted
files and failed the commit, a rejected push - it opens in a popup
over the tab, titled ` git | git commit failed (exit 1) `, with the
hook's whole report below. It is read-only text with the usual viewer
keys: `j` / `k`, `gg` / `G`, `PgUp` / `PgDn`, `/` / `?` and `n` / `N`
to search, `v` / `V` then `y` to copy, `yy` the line, `Y` everything.
`Esc` (or `q`) closes it.

The status line then reads `git commit failed (exit 1) (4 lines - ge)`:
`ge` opens the last error again from any pane but the Log (where `g`
is reset). A one-line failure stays on the status line alone; `ge`
still shows it. With nothing failed yet, `ge` says `no git error
recorded`. The ship pipeline (`W`) keeps showing a failed step in its
own output pane instead.

## Review view

`Enter` replaces the tab with the change you picked:

| From | Shows |
| ---- | ----- |
| an unstaged Status file | index vs work tree, untracked files included |
| a staged-only Status file | HEAD vs index |
| a Log commit | the commit against its first parent |
| a PR | the merge base against the PR head (`git fetch origin pull/<n>/head` if the head isn't local) |
| `n` in the PRs pane or the PR popup | the PR you are about to create: your branch against its base (see [Creating a PR](#creating-a-pr)) |
| a stash | the stash against its base commit |
| a `U/U` Status file (or `M`) | the conflicts review (below) |

The left column lists the files by name: the status letter, the file
name, `+added -deleted` and `[x]` viewed / `[ ]` not. When two files
share a name, each gets a dim hint naming the nearest directory that
tells them apart (`lib.rs  (core)` / `lib.rs  (tab-git)` for
`crates/kludge-core/src/lib.rs` and `crates/kludge-tab-git/src/lib.rs`
— a prefix both directories share is dropped). The full path from the
repo root is the file's section header on the right, pinned at the
top while you're in that file; too wide for the column, the
directories are cut from the left (`.../src/review/render.rs`) and the
file name is kept whole. The right column is one scrolling document with a section
per file. It opens with **only the file you are on expanded** (the
first one, or the Status file you pressed `Enter` on); every other file
is its `[+] path  +a -d` header until you go to it - `Enter` / `l` on
the list, `]f` / `[f`, `m` - which opens it. A file you leave stays as
it is (`zc` closes it, `zM` all of them, `zR` opens every file). `R`
keeps each file's state; a file new to the list starts collapsed.

```
>[-] src/app.rs  +12 -3
          ... 14 unchanged lines
  15  15   fn render(&self) {
  16     -     let w = 10;
      16 +     let w = 12;
  17  17       draw(w);
```

Only the changed words of a paired `-` / `+` line are brightened; the
text keeps its syntax colour. The current file's header stays pinned at
the top while you scroll through it.

`t` switches to side by side: the old side on the left, the new side on
the right, each with its own line numbers. A removed line sits next to
the added line it pairs with (the same pairing the word highlights
use); when one side of a change is longer, the other shows blank:

```
>[-] src/app.rs  +12 -3
          ... 14 unchanged lines
  15   fn render(&self) {        |  15   fn render(&self) {
  16 -     let w = 10;           |  16 +     let w = 12;
  17 -     let h = 4;            |
  18       draw(w);              |  17       draw(w);
```

Headers, folds and notes span both halves. In split, `h` / `l` scroll
both halves sideways together (`<` / `>` mark text cut at an edge;
`h` at the left edge goes to the file list). Split needs a diff pane at
least 120 columns wide; narrower, the review shows unified and the
footer says `split (needs 120 cols)` until you widen the terminal. The
choice lasts for the session, and everything else — folds, staging,
viewed marks, search — works the same either way.

| Key | Action |
| --- | ------ |
| `j` / `k` | Next / previous row |
| `J` / `K` | Next / previous hunk (crosses into the next expanded file; collapsed ones are skipped) |
| `]f` / `[f` | Next / previous file, expanded (the file list follows) |
| `g` / `G`, `PgUp` / `PgDn` | Top / bottom, page |
| `zc` / `zo` / `za` | Collapse / expand / toggle this file |
| `zM` / `zR` | Collapse / expand every file |
| `x` | On a `... unchanged lines` row: 20 more lines above and below |
| `X` | Unfold everything in this file |
| `/`, `n` / `N` | Search; next / previous match |
| `m` | Mark the file viewed and jump to the next unviewed one, expanded |
| `o` | Open the file in the Editor at this line |
| `y` | Yank the line |
| `s` / `u` | Stage the hunk (unstaged review) / unstage it (staged review) |
| `V`, then `s` / `u` | Stage / unstage only the selected lines |
| `s` / `u` (file list) | Stage / unstage the whole file under the cursor (a review of the work tree) |
| `+` / `U` | Stage all / unstage all, from the list or the diff (a review of the work tree); the review re-lists and Status refreshes |
| `d`, `V` then `d` | Discard the hunk / the selected lines from the work tree (unstaged review; y/N; the index is untouched) |
| `t` | Unified / side by side (remembered for the session) |
| `h` / `l` | File list / diff; in split, scroll both halves sideways (`h` at the left edge goes to the list) |
| `j` / `k`, `Enter`, `m`, `c` (file list) | Move, jump to the file (expanding it), toggle viewed, collapse |
| `R` | Re-list and re-diff (each file keeps its collapsed / expanded state) |
| `p` | In the review of a PR you are creating (`n`): write it |
| `q` / `Esc` | Close |

Viewed marks are saved per repo and review (the PR number, the commit,
the stash, staged / unstaged), so a PR you come back to tomorrow shows
what's left.

Large reviews stay fast: one `git diff --numstat` call lists every
file, and only the expanded files on screen (plus the one you opened
and its neighbours) are diffed; a collapsed file is diffed when it
opens. A diff that takes longer than 200 ms shows
`... diffing` until it lands.

### Resolving conflicts

When a merge, rebase, pull, cherry-pick or revert stops on conflicts,
the review opens on the conflicted files (`conflicts (N files)`; `M` or
`Enter` on a `U/U` file in Status gets you back to it). Each file shows
**your side (ours) against theirs**: the file with every conflict block
replaced by its ours lines, diffed against the same file with the
theirs lines, so the agreed parts fold away and every conflict is one
hunk - and `t` puts ours and theirs side by side. The line under the
file's header names the sides (`ours: HEAD | theirs: origin/main`).

| Key | Action |
| --- | ------ |
| `r o` / `r t` / `r b` | Take ours / theirs / both (ours first) for the hunk under the cursor; from the file list (or on a header) for the whole file. The file is rewritten without its markers; nothing is staged yet |
| `r u` | Undo: put the file's conflict markers back |
| `s` | Mark the file resolved (`git add`) once no conflict is left in it - it leaves the list. With some left, it says how many |
| `o` | Open the file in the Editor at that line, to edit by hand (`R` reloads after) |

When the last file is marked resolved the review closes and the status
line says `all conflicts resolved - Y continues the merge, N aborts`.

### Reviewing a PR

In a review opened from a PR (`Enter` in the PRs pane) a few keys
write to GitHub through `gh` (on a worker; an error shows verbatim):

| Key | Action |
| --- | ------ |
| `c` | New inline comment on the line under the cursor; after `V`, on the selected lines (`start_line` .. `line`). A removed line comments on the old side (`LEFT`) |
| `s` | A suggestion: the editor opens with the selected new-side lines in a ```` ```suggestion ```` fence |
| `d` | Drop the draft comment on this line |
| `A` / `R` / `C` | Submit the review: approve / request changes / comment. The editor takes the review's summary |

A comment is a **draft** until you submit: it shows as `[draft]` at the
right edge of its row, the title counts them, and they stay with the PR
for the session (close the review and come back, they are still there).
`A` / `R` / `C` sends the summary and every draft as **one** review
(`gh api repos/{owner}/{repo}/pulls/<n>/reviews --input`). Without
drafts it is `gh pr review <n> --approve|--request-changes|--comment
--body-file`. To post one comment on its own right away, change the
editor's `<!-- send: draft` line to `<!-- send: now` before `:wq`
(`gh api .../pulls/<n>/comments -f body= -f path= -F line= -f side=
-f commit_id=<head>`). `:q` (nothing saved) or an empty text sends
nothing. In a PR review `R` is request changes, not re-list.

In the PR popup (`H`), the threads view (`t` in a PR's detail) gains
`x`: resolve or unresolve the selected thread (`gh api graphql`
`resolveReviewThread` / `unresolveReviewThread`); resolved threads are
dimmed and tagged `[resolved]`. `o` opens the PR in the browser (`gh pr
view --web`) from the list, the detail, the threads and the PRs pane.

### Creating a PR

`n` in the PRs pane (or in the PR popup's list, `H`) shows you what
the PR will contain before you write it: kludge finds the base branch
(the remote's default, else `main`), fetches it if it can (offline is
fine), and opens the review of your branch against it, titled `PR from
feature/x into main (3 commits)`, with the `git diff --stat` summary on
the footer. Read it like any review - `]f`, `J`, `o`, `t`.

`p` in that review writes the PR: the title / body editor opens with

```
# Merging into: main
# From branch:  feature/x
# Commits:
#   abc1234 first subject
#   def5678 second subject
```

and the drafting agent fills in a title and body below. The first line
under the `#` lines is the title, the rest the body; the `#` lines are
not sent (edit `# Merging into:` / `# From branch:` to retarget). `:wq`
runs `gh pr create`: the review closes, the PR's URL is on the status
line and the PRs pane lists it. `:q!` goes back to the review, nothing
created. A branch with no commits over its base, or a detached HEAD,
says so instead of opening a review.

## Ship pipeline

"I'm done coding" as one flow: `W` anywhere in the Git tab (but the
Preview, where it is a motion), `!ship --commit` / `!ship --pr` in chat,
or `<leader> t p` in the editor.

```
 ship: kludge   modified files through the PR   test: just test (heuristic:Justfile) | ...
+ steps ----------------------+ + tests (just test) -------------------------------------+
|> tests       ok 12s         | | running 412 tests                                     |
|  format      ok 0.8s        | | test result: ok. 412 passed                           |
|  pre-commit  skipped        | |                                                       |
|  stage       pending        | |                                                       |
|  commit      pending        | |                                                       |
|  push        pending        | |                                                       |
|  PR          pending        | |                                                       |
+-----------------------------+ +-------------------------------------------------------+
 Enter next step  a run all  r re-run failed  f fix  s skip  j/k step  l output  Esc leave
```

The commands are the repo's `ProjectProfile` (see the coder guide:
`[coder.ship]` overrides, Justfile / Makefile / package.json recipes,
markers); a step without one is skipped. They run with the session's
profile env and stream into the right pane, a read-only vim viewer
(`l` / `Tab` into it, `h` at column 0 back).

| Key | Action |
| --- | ------ |
| `Enter` | Run the next step |
| `a` | Run all, stopping at every write and on a failure |
| `r` | Re-run the failed step |
| `f` | Hand the failed step's output to the agent (`!agent`) |
| `s` | Skip the next step |
| `j` / `k` | Select a step (its output on the right) |
| `y` | Copy the PR URL |
| `Esc` / `q` | Leave; the pipeline keeps its state and `W` reopens it |

A failed `tests` stops the pipeline. Every step that writes stops first:

- **stage** shows `git status --short` and what `y` stages - every
  modified tracked file (`git add -u`), or the files `!ship` named;
  `n` / `Esc` stops there (Enter asks again, `s` skips it).
- **commit** opens the commit editor on the agent's draft (prompt: the
  staged diff capped at 400 lines, the branch, the last 5 subjects for
  style; `[coder.ship] draft_agent`, else the default agent). `:wq`
  commits, `:q` aborts and nothing is committed.
- **push** shows the remote and branch, `-u` on a branch without an
  upstream; `y` pushes.
- **PR** opens the PR editor: `# Merging into:` / `# From branch:`
  (edit them to retarget), the drafted title and body (prompt: the
  branch's commits and `git diff --stat`), and a `## Testing` section
  listing the pipeline's results. `:wq` runs `gh pr create`; the URL
  shows and `y` copies it.

No agent configured: the editors open empty and you write the text.
`!ship --commit` runs through the commit (push and PR are skipped);
`--pr` and `W` go all the way.
