# Git parity pass (vs lazygit)

## Goal

Make the Git tab enough for a lazygit user's whole day: rewriting the
last commit, branch and remote operations, a real log, and the stash /
discard / copy conveniences.

## Design

Every operation is a new `GitOp` variant run on the worker and merged
in `poll` (the existing pattern, `src/git/cmd.rs`); every destructive
one confirms in the existing y/N style; every result refreshes the
panes it touched. Keys below are for the pane named; all plain keys or
leader chords (no Ctrl / Alt), listed in the Here tables and `?`.

- **Commit**: `a` in Status = amend (opens the commit editor prefilled
  with HEAD's message; `--amend`; refuses when HEAD is pushed to its
  upstream unless confirmed), `A` = amend without editing the message
  (`--amend --no-edit`), `r` in Log = reword HEAD or, for an older
  commit, runs `rebase -i` with that commit's line set to `reword`
  and the new message supplied through `GIT_SEQUENCE_EDITOR` /
  `GIT_EDITOR` scripts (lazygit does the same). Rebase planner gains
  `e` (edit) and `x` (exec, prompts for the command).
- **Branches** (Branches pane): `n` new branch from the cursor ref
  (prompt), `d` delete (`-d`; `D` forces `-D`, both confirm, refuse the
  checked-out branch), `R` rename, `m` merge the cursor branch into
  HEAD (`--no-ff` toggle in the prompt), `b` rebase HEAD onto the
  cursor branch, `Enter` checkout (remote branches listed under a
  `remotes/` fold and checked out as tracking branches), `f` fetch
  (`--all --prune`), `u` set upstream of HEAD to the cursor branch.
- **Push / pull**: `P` push with a popup: plain / `--force-with-lease`
  / `-u origin <branch>` (preselected when HEAD has no upstream); `p`
  pull with a popup: ff-only / rebase / merge. Ahead/behind counts in
  the Branches rows (`for-each-ref --format %(upstream:track)`).
- **Log**: `--graph --all --decorate` rendered in ASCII (`git log
  --graph` output is ASCII already), paginated by 200 on `G` / scroll
  end, merges included (`M` toggles `--no-merges`), `/` searches
  (`--grep`, `-S` with `s/` prefix, author with `a/`), `f` filters by a
  path (prompt; file history = path filter + `--follow`), `Enter` opens
  the review as today, `y` copies the SHA (`Y` the full SHA), `c`
  checkout the commit (detached, confirm), `o` in a review opens the
  file at the line (already there; also from Status and Preview).
- **Stash**: pop / apply / drop act on the cursor stash, not `@{0}`;
  push popup: message, `--keep-index`, `--include-untracked`, staged
  only (`--staged`); `r` rename (drop + push with the new message is
  how git does it; do it that way and say so).
- **Discard** a hunk (`d` in Preview / review on a hunk: `git apply -R`
  to the worktree, confirm) and lines (`V` selection + `d`), untracked
  file (`d` = delete, confirm).
- **Copy**: `y` on a branch copies its name, on a file its path, on a
  commit its SHA; status line says what was copied.
- **Safety**: force push and `-D` ask with the branch name typed;
  amend of a pushed commit warns; every rebase/merge conflict lands in
  the existing conflict popup with `Y` continue / `N` abort.

## Files

`crates/kludge-tab-git/src/{lib.rs,git/cmd.rs,git/repo.rs,layout.rs,
review/*}` (+ new `src/ops/{branch,remote,log}.rs` if `cmd.rs` grows
past reason), `crates/kludge-tab-git/CLAUDE.md`, `docs/guides/git.md`,
`docs/guides/keybindings.md`, `CHANGELOG.md`.

## Tests that must pass

Fixture repos built in a temp dir with `git` (the crate already does
this):
1. Amend with and without message edit; reword HEAD and an older
   commit (sequence-editor path); planner `e` / `x`.
2. Branch new / delete / force delete refused on HEAD / rename / merge
   (ff and `--no-ff`) / rebase onto / checkout of a remote branch
   creates a tracking branch / set upstream; fetch prunes a deleted
   remote branch (two local repos as origin + clone).
3. Push popup variants build the right argv (`--force-with-lease`,
   `-u origin x`); pull variants likewise; ahead/behind renders.
4. Log: graph lines are ASCII-only (glyph guard screen), pagination
   loads the next 200, `--grep` / `-S` / author search, path filter +
   `--follow` through a rename, merges toggle, `y` copies the SHA.
5. Stash pop/apply/drop on the second stash; push with each flag;
   rename keeps the content.
6. Discard hunk and lines leave the index untouched and the worktree
   changed; untracked delete confirms.
7. Every new key is in the Here tables and the `?` modal; glyph guards;
   `cargo test --workspace`; slim build.

## Measurement

Status refresh time on the kludge repo unchanged (the existing probe);
`--graph --all` on a 10k-commit repo paginated so the first page
renders under 300 ms.

## Builder brief

Implement the Design in full, in your worktree, on branch
`git-parity`; commit once at the end (trailer `Co-Authored-By: Claude
Fable 5.1 <noreply@anthropic.com>`). Read `CLAUDE.md`,
`crates/kludge-tab-git/CLAUDE.md`, `docs/plans/git-review-view.md`,
this plan. Do not run `cargo fmt --all`, `git stash`, `git checkout
--`, `git restore`, `git reset` in the kludge tree (fixture repos in
temp dirs are yours to do anything with). No live binary. No network.
Report: each design item done / partial / dropped with reason, the new
key table per pane, test counts, the measurement numbers, deviations,
unverified.
