# Git tab

A lazygit-style browser for the repos under `[git] repos` in
`~/.kludge/config.toml` (or whichever repo the tab you came from is
in). Two views: the **default view** for moving around, and the
full-tab **review view** for reading a change.

## Default view

```
+ Branches ------++ Status  staged 1 | unstaged 2 | untracked 1 ++ PRs 2 -------------------------+
| * main         || M. staged     README.md                      || #41 pass Add review view @ann   |
|   feature/x    || .M unstaged   src/lib.rs                     || #40 fail Fix flake      @bob    |
+----------------+|                                              |+---------------------------------+
+ Log -----------+|                                              |+ Stashes 1 ----------------------+
| a1b2c3d fix .. ||                                              || stash@{0} on main: WIP          |
| d4e5f6a add .. ||                                              |+---------------------------------+
|                ||                                              |+ diff: src/lib.rs ---------------+
|                ||                                              || diff --git a/src/lib.rs ...     |
+----------------++----------------------------------------------++---------------------------------+
```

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
| `h` / `l` | Move between columns |
| `j` / `k` | Move the cursor |
| `Enter` | Review what's under the cursor (Status file, Log commit, PR, stash); on a branch, check it out |
| `s` / `u` / `d`, `A` / `U` | Stage / unstage / discard the file; all files |
| `c` | Commit (inline editor, LLM draft) |
| `P` / `p` | Push / pull |
| `H` / `T` | PR popup (create / approve / comment / threads) / stash popup |
| `I`, `Y` / `N` | Interactive rebase; continue / abort |
| `M` | Resolve a conflicted file |
| `r` / `R` | Repo dropdown / refresh |

## Review view

`Enter` replaces the tab with the change you picked:

| From | Shows |
| ---- | ----- |
| an unstaged Status file | index vs work tree, untracked files included |
| a staged-only Status file | HEAD vs index |
| a Log commit | the commit against its first parent |
| a PR | the merge base against the PR head (`git fetch origin pull/<n>/head` if the head isn't local) |
| a stash | the stash against its base commit |

The left column lists the files: `[x]` viewed / `[ ]` not, the status
letter, the path (shortened from the left with `...`) and `+added
-deleted`. The right column is one scrolling document with a section
per file:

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

| Key | Action |
| --- | ------ |
| `j` / `k` | Next / previous row |
| `J` / `K` | Next / previous hunk (crosses into the next file) |
| `]f` / `[f` | Next / previous file (the file list follows) |
| `g` / `G`, `PgUp` / `PgDn` | Top / bottom, page |
| `zc` / `zo` / `za` | Collapse / expand / toggle this file |
| `zM` / `zR` | Collapse / expand every file |
| `x` | On a `... unchanged lines` row: 20 more lines above and below |
| `X` | Unfold everything in this file |
| `/`, `n` / `N` | Search; next / previous match |
| `v` | Mark the file viewed and jump to the next unviewed one |
| `o` | Open the file in the Editor at this line |
| `y` | Yank the line |
| `s` / `u` | Stage the hunk (unstaged review) / unstage it (staged review) |
| `V`, then `s` / `u` | Stage / unstage only the selected lines |
| `h` / `l` | File list / diff |
| `j` / `k`, `Enter`, `v`, `c` (file list) | Move, jump to the file, toggle viewed, collapse |
| `R` | Re-list and re-diff |
| `q` / `Esc` | Close |

Viewed marks are saved per repo and review (the PR number, the commit,
the stash, staged / unstaged), so a PR you come back to tomorrow shows
what's left.

Large reviews stay fast: one `git diff --numstat` call lists every
file, and only the files on screen (plus the one you opened and its
neighbours) are diffed. A diff that takes longer than 200 ms shows
`... diffing` until it lands.
