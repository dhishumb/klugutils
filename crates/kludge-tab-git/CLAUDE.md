# kludge-tab-git — Git tab (lazygit-flavored)

A lazygit-style browser for any repo configured under `[git]
repos`. The header shows the active repo and current branch; three
columns stack Branches + Log on the left, Status in the middle, and
a Diff pane on the right (a colored `DiffView` with vim-style hunk
folding).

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

## Navigation

| Key            | Action                                  |
| -------------- | --------------------------------------- |
| `r`            | Open the repo dropdown                  |
| `R`            | Refresh status / branches / log         |
| `B` / `S` / `L` / `D` | Focus Branches / Status / Log / Diff |
| `j` / `k`      | Move cursor in the focused pane         |
| `Enter` (Status) | Show diff in the Diff pane (auto-focuses it) |
| `Enter` (Log)  | Run `git show` for the selected commit (auto-focuses Diff) |

## Diff pane (colored, foldable)

A custom renderer — not the kludge `Buffer` — so each line gets
explicit colors (green `+`, red `-`, cyan `@@`, magenta
`diff --git`, dim context, yellow `commit <sha>` for `git show`).
Hunks default to **all folded**: the pane reads like a table of
contents — file headers + `@@` lines + per-hunk `▸ +N -M`
summaries — and the user expands what's interesting.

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

`gb` in the Diff pane opens a popup showing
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
