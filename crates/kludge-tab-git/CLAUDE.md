# kludge-tab-git — Git tab (lazygit-flavored)

A lazygit-style browser for any repo configured under `[git]
repos`. The header shows the active repo and current branch; three
columns stack Branches + Log on the left, Status in the middle, and
a Diff pane on the right (a colored `DiffView` with vim-style hunk
folding).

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
title bar shows live counts (`staged N · unstaged M`) so the user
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

`H` opens a modal PR popup that shells out to the `gh` CLI. Two
modes inside the popup: list (`gh pr list`) and detail
(`gh pr view`). All actions live in `lib.rs::handle_pr_key` and
the data fetches in `git/cmd.rs` (`pr_list`, `pr_view`,
`pr_review_approve_with_file`, `pr_comment_with_file`).

| Key (in popup)        | Action                                            |
| --------------------- | ------------------------------------------------- |
| `j` / `k` (list)      | Select PR                                         |
| `R` (list)            | Re-run `gh pr list`                               |
| `n` (list)            | Create a PR — inline editor for Base/Head/title/body, then `gh pr create` |
| `Enter` / `l` (list)  | Detail (`gh pr view`)                             |
| `a` (detail)          | Approve — body via the inline kludge-editor modal, then `gh pr review --approve --body-file` |
| `c` (detail)          | Comment — body via the inline kludge-editor modal, then `gh pr comment --body-file` |
| `o` (detail)          | `gh pr view --web`                                |
| `h` / `Backspace`     | Back to list                                      |
| `q` / `Esc`           | Close                                             |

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

Each configured path is treated as **either** a repo itself (if
`<path>/.git` exists, it's included) **or** a container whose
subtree is walked up to 4 levels deep looking for `.git`. We stop
descending into a directory once a `.git` is found there, so
`~/source` containing `~/source/rust/myutils/` works. Hidden dirs
and `node_modules`/`target`/`build` are skipped to keep scans cheap.

When the list is empty (or no `.git` directory is found under any
of the configured paths), the tab renders an explicit error
pointing the user back to the config file. After editing the file,
press `r` to rescan without restarting kludge.

Out of v1 scope: hunk-level staging, interactive rebase, conflict
resolution UI, stash management. `gh` PR list/view/approve/comment
landed; richer PR review (per-file comments, suggestions,
threading) is queued for v2.
