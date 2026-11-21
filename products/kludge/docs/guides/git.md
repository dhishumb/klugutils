# Git tab

A lazygit-style browser for the repos under `[git] repos` in the
`config` document. Bring it forward with `<leader> <leader> g`. Every
key is in [keys.md](keys.md#git); `?` in the tab opens on the keys of
the pane you are in. The tab has two views: the **default view** for
moving around and the full-tab **review view** for reading a change.
Pull requests and merges go through the GitHub CLI, `gh`; the tab
works on git repos only.

## First run: choose your repos

You want the tab to show your projects. Set `[git] repos` in the
`config` document (`kludge config edit`) to a list of paths. The tab
opens on the repo you launched kludge in, walked up to the nearest
`.git`, and lists it first in the dropdown marked `(cwd)`. With no repo
at all it says `no repo`; after editing the config press `r` to scan
again.

## Switch repo

Press `r` to open the repo dropdown, `j` / `k` to pick, `Enter` to
open it. The repo stays picked for the session. Launched outside any
repo, the tab shows the first configured one and the status line says
`not a git repo`. A linked worktree or a submodule counts as its own
repo.

## The layout

The left column stacks Status, Branches, Log, Stashes and PRs, and the
Preview, the main pane, shows the diff under the cursor. From 180
columns the left side is two columns. `j` / `k` move in a pane and
past its edge into the next one; `h` / `l` move between columns and
the Preview. Jump straight to a pane with `S`, `B`, `L`, `D` (Preview),
`O` (PRs) or `Z` (Stashes). `R` refreshes.

## Stage and commit

Goal: commit your changes. In Status, `j` / `k` to a file; `s` stages
it and `u` unstages it. `+` stages everything and `U` unstages
everything. Press `c`: the message editor opens, empty, and the agent's
draft fills it when one answers. Edit it like any vim buffer, then
`:wq` commits; `:q!` aborts. Status shows two letters per file, index
then work tree (`M.` staged, `.M` unstaged), and the title counts
staged, unstaged and untracked files.

## Stage part of a file

Goal: commit only some of a change. In Status, press `Enter` on the
file to open the review. Go to a hunk with `J` / `K` and press `s` to stage it; in a
staged diff `u` unstages it. For single lines, `V`, move to extend the
selection, then `s` (or `u`). The Preview (`D`) does the same, moving between hunks with `]` /
`[`.

## Stage or discard many files with marks

Goal: act on several files at once. In Status press `m` on a file: it
is marked and the cursor steps down. `*` marks every file; `*` again
clears them. With marks set, `s` stages them, `u` unstages them and `d`
discards them in a single y/N. `Esc` clears the marks. Discarding an
untracked file deletes it.

## Discard changes

Goal: throw away work-tree changes. `d` on a Status file asks y/N and
restores it (an untracked file is deleted). To keep the rest of a
file, open its Preview or review, put the cursor on a hunk and press
`d`; after `V` it discards just the selected lines. Each asks y/N and
leaves the index alone. `y` confirms; `n` or `Esc` cancels.

## Amend or reword

Goal: fix the last commit. In Status, `a` opens the editor on HEAD's
message and `:wq` runs `git commit --amend` with what is staged. `A`
amends keeping the message (`--no-edit`). Amending a commit already on its upstream asks first, because
you will need a force push. To fix an older message, press `r` in Log
on that commit; the editor opens and the rebase runs for you.

## Push

Goal: send your commits. Press `P` from any list pane. The popup offers
a plain push, `--force-with-lease` (you type the branch name to
confirm) or `-u origin <branch>`, which is chosen for you when the
branch has no upstream. `Tab` moves between fields and `Enter` runs it.
After a rewrite such as an amend or rebase, use force-with-lease. A
rejected push opens its full output; see
[When a command fails](#when-a-command-fails).

## Pull and sync with the base branch

Goal: get others' work. Press `p`. The popup offers ff-only, rebase or
merge. On any branch but the base it also offers **merge origin/main**
and **rebase onto origin/main**, which fetch the base first and bring
it into your feature branch. A pull that stops on conflicts opens the
conflicts review on the first file; see
[Resolve a merge conflict](#resolve-a-merge-conflict).

## Create, switch, merge and delete branches

In Branches, `Enter` checks a branch out (a remote one becomes a
tracking branch). `n` makes a new branch from the cursor branch and
checks it out. `m` merges the cursor branch into HEAD (the prompt has a
`--no-ff` toggle) and `b` rebases HEAD onto it. `d` deletes it after
y/N; `D` force-deletes after you type its name; `R` renames. `f`
fetches every remote. The title shows how far you are from the base.

## Branch housekeeping

In Branches, `u` makes the cursor branch HEAD's upstream and `y`
copies its name. The `+ remotes/` row opens and closes with `Enter`.
Each branch shows `^ahead v behind` against its upstream. `P` and `p`
push and pull from this pane too, and `c` commits what is staged.

## Review a commit, PR or stash

Goal: read a change in full. Press `Enter` on a Status file, a Log
commit, a PR or a stash; the review view replaces the tab. The left
column lists files with `+added -deleted` and `[x]` when viewed; the
right is one scrolling diff, with only the current file expanded.
`h` / `l` switch sides, `Enter` jumps to a file, `q` or `Esc` closes.
Press `m` on a file to mark it viewed and move to the next unviewed
one; marks are remembered per review.

## Move through a review

In the diff, `j` / `k` move a row, `J` / `K` a hunk, `]f` / `[f` a
file. `zc`, `zo` and `za` collapse, expand or toggle the current file;
`zM` collapses every file and `zR` expands them. On a `... unchanged
lines` row `x` shows 20 more, and `X` unfolds the whole file. `/`
searches, then `n` / `N`. `o` opens the file in the Editor at this
line. `t` switches between unified and side by side.

## Copy from a diff

The diff and Preview are read-only vim viewers. `v` selects
characters and `V` lines, then `y` copies; `yy` copies the line and
`Y` the whole diff or review. `gg` and `G` (or `Home` and `End`) go to
the top and bottom, `PgUp` / `PgDn` page, `zz` centres the row. `Esc`
drops a selection before it closes anything.

## Resolve a merge conflict

Goal: finish a merge, rebase or pull that stopped. The conflicts review
opens by itself on the first file; from Status `M` opens it again.
Each file shows ours against theirs, one hunk per conflict. `J` / `K`
go to the next conflict. Press `r o`, `r t` or `r b` to take ours,
theirs or both for the hunk (from the file list, the whole file). `r u`
puts the markers back. When a file has none left, `s` marks it
resolved (`git add`).

## Continue or abort after conflicts

When the last file is resolved the review closes and the status line
says so. Back in a pane press `Y` to continue the merge, rebase,
cherry-pick or revert, or `N` to abort it; the header says which one is
in progress. `Y` and `N` work from the list panes, not from the
Preview or inside the review. In Log, `Y` copies the full SHA unless
something is in progress.

## Squash, fixup and reorder with interactive rebase

Goal: tidy your commits before a PR. In Log put the cursor on the
commit just before yours (the base) and press `I`. The planner lists
the commits after it. `s` squashes a row into the one above and `f`
fixups it, discarding its message; `d` drops, `p` keeps; each steps
down. `J` / `K` reorder. `Enter` runs `git rebase -i`; `q` or `Esc`
cancels and starts nothing.

## Stop to edit during a rebase

In the planner, `e` marks a commit to stop after, so you can amend it,
and `x` adds an `exec <command>` line after the row (a failure stops
the rebase). After a stop, go to a list pane and press `Y` to continue
or `N` to abort; the planner itself does not take them. Conflicts
during the rebase open the conflicts review as in
[Resolve a merge conflict](#resolve-a-merge-conflict).

## Cherry-pick, revert, reset and tag

In Log, `C` cherry-picks the commit onto HEAD. For a range press `V`
on the first, move, then `C`; `Esc` clears the range. `v` reverts after
y/N. `g` resets HEAD to the commit: soft, mixed or hard, where hard
asks you to type `hard`. `c` checks it out, detached, after y/N. `t`
tags it: a name, and a message for an annotated tag.

## Search and filter the log

The Log is `git log --graph --all`, 200 commits at a time; `G` loads
200 more. `/` searches: plain text matches messages, `s/text` matches
changes (`-S`) and `a/name` authors; an empty search clears it. `f`
shows one file's history across renames; an empty path clears it. `M`
shows or hides merge commits. `y` copies the short SHA, `Y` the full
one.

## Undo with the reflog

Goal: recover from a bad reset, rebase or amend. In Log press `Z` to
list where HEAD has been, newest first. `j` to the entry before the
mistake, then `g` resets to it with the soft / mixed / hard popup.
`Enter` reviews the commit first; `y` copies its SHA. `Z` or `Esc`
returns to the log. `Home`, `G`, `PgUp` and `PgDn` move through a long
list.

## Find a bad commit with bisect

Goal: find which commit broke something. In Log put the cursor on a
bad commit and press `B`, which starts `git bisect`; a prompt asks for a good one (a SHA, tag or
ref). The Log title shows the commit under test. After trying it, `g`
marks it good, `b` bad and `s` skips it. When git names the first bad
commit the title says so; `R` ends the bisect at any time and returns
you to where you started.

## Blame

Goal: see who last changed a line. Focus the Preview (`D`) on a file's
diff and press `gb`. The blame popup
lists every line with its commit. `j` / `k` move, `g` / `G` jump to
the first and last line, `PgUp` / `PgDn` move ten, and `q` or `Esc`
closes.

## Stash your work

Goal: set work aside. In Stashes press `n`: a form takes a message and
toggles for `--keep-index`, `--include-untracked` and `--staged`; `y` /
`n` set a toggle and `Enter` runs it. `--keep-index` leaves staged
files in place, `--include-untracked` takes new files, `--staged`
stashes only what is staged. The `T` popup from any pane does the same.

## Stashes

In Stashes, `a` applies the stash under the cursor and keeps it; `p`
pops it; `d` drops it after y/N. `Enter` reviews it against its base
commit. `r` renames: git cannot rename a stash, so kludge drops it and
stores the same commit again with the new message, so it comes back
as `stash@{0}`. `T` opens the same keys as a popup over any pane.

## Tags

In Log, `T` opens the tag list, newest first. `d` deletes a tag
locally after y/N, `p` pushes it to the remote (origin, else the first
one), `y` copies its name and `R` reloads. `q` or `Esc` closes. Make a
tag with `t` on a Log commit.

## Worktrees

Goal: work on a second branch without switching. In Branches press `w`
for the worktree list; `*` marks the main one. `a` adds one: a branch,
created when it doesn't exist, and a path (empty means
`../<repo>-<branch>`). `Enter` makes the tab's repo that worktree. `d`
removes one after y/N, never the main one. `R` reloads and `q` closes.

## Submodules

In Branches press `M` for the submodule list with each state (`ok`,
`not initialized`, `other commit`). `u` runs `git submodule update
--init` on the one under the cursor; `Enter` opens it as the tab's
repo; `R` reloads and `q` or `Esc` closes.

## Review a PR

Goal: read and answer a pull request. In the PRs pane, `Enter` opens
the review of the merge base against the PR head, fetching it when it
isn't local. On a line press `c` for a comment; after `V` it covers
the selected lines. `s` writes a suggestion and `d` drops a draft
comment on the line. Drafts show `[draft]` until you submit with `A`, `R` or `C`.

## Submit a PR review

Press `A` to approve, `R` to request changes or `C` to comment; the
editor takes the review summary and `:wq` sends it with every draft as
one review. To post a single comment right away, change the editor's
`<!-- send: draft` line to `<!-- send: now` before `:wq`. `:q` sends
nothing. In a PR review `R` requests changes, not refresh.

## Create a PR

Goal: open a pull request from your branch. In the PRs pane press `n`:
the review of your branch against its base opens, titled with the
commit count. Read it, then press `p`. The editor opens with `# Merging
into:` and `# From branch:` lines (edit them to retarget) and the
agent's title and body below. `:wq` runs `gh pr create`, copies the PR
URL and lists the PR; `:q!` goes back.

## Check out, merge and open a PR

In the PRs pane, `c` checks out the PR's branch (`gh pr checkout`).
`m` merges it: choose merge, squash or rebase, then type the PR number
to confirm. `o` opens it in the browser. `R` refreshes the list. The
pane shows each check as `pass`, `fail` or `pend`; without `gh` it says
`gh not found`.

## The PR popup and its threads

`H` from any list pane opens the PR popup. `j` / `k` choose, `Enter` or
`l` shows the body and comments, `n` creates a PR and `o` opens it in
the browser. In the detail, `a` approves, `c` comments, `t` lists the
review threads and `D` shows the full diff in the Preview. In threads,
`r` replies, `x` resolves or unresolves. `Esc` steps back; `q` closes.

## Ship: tests to PR in one flow

Goal: finish a change. Press `W` from a list pane. The steps are tests,
format, pre-commit, stage, commit, push and PR. `Enter` runs the next
step and `a` runs them all; every step that writes stops first and
asks `y` or `n`. `j` / `k` pick a step and `l` shows its output. `r`
re-runs a failed step, `f` hands it to the agent, `s` skips, `y` copies
the PR URL and `Esc` leaves; `W` reopens it.

## Custom commands

`[git] commands` in the config binds plain keys to shell commands:

```toml
[[git.commands]]
key = "x"
name = "show stat"
command = "git show --stat {sha}"
confirm = false
```

`{sha}`, `{branch}` and `{file}` come from the Log, Branches and Status
cursors; a command works in the panes its placeholders name, else in
every list pane. Output opens in a read-only viewer (`q` or `Esc`
closes). `confirm = true` asks y/N first. A key already built in is
skipped, and the status line says so.

## When a command fails

A failed commit, push, pull, merge, rebase, amend or PR write keeps
everything git printed. More than one line opens in a popup, for
example a hook's report or a rejected push. It is a read-only viewer:
`j` / `k`, `/` to search, `v` then `y` to copy; `Esc` or `q` closes.
The status line shows `(4 lines - ge)`: press `ge` in a pane to reopen
the last error. In Log `g` is reset, so use another pane.
