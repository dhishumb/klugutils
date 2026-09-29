# Git tab

A lazygit-style browser for the repos under `[git] repos` in
`~/.kludge/config.toml` (or whichever repo the tab you came from is
in). Two views: the **default view** for moving around, and the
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
| `t` | Unified / side by side (remembered for the session) |
| `h` / `l` | File list / diff; in split, scroll both halves sideways (`h` at the left edge goes to the list) |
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
