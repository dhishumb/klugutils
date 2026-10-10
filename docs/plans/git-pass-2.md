# Git tab, second pass (vs lazygit)

## Goal

The lazygit operations still missing after v3.24 and v3.33:
cherry-pick, revert, reset to a commit, tags, reflog undo, PR checkout,
worktrees, submodules, bisect, custom commands.

## Design

Every op is a `GitOp` on the worker as before; destructive ones confirm
(typed where lazygit types); conflicts land in the existing resolve
popup; every new key in the Here tables and `?`.

- **Log pane**: `C` cherry-pick the commit (range with `V`), `v` revert
  (confirm; `--no-edit`), `g` reset to the commit with a popup
  `soft / mixed / hard` (hard typed), `t` tag the commit (name,
  optional message -> annotated; `T` lists tags with `d` delete and
  `p` push tag), `y` copies SHA (already).
- **Reflog**: `Z` opens the reflog in the Log pane's place (`HEAD@{n}
  action  subject`); `Enter` opens the review, `g` resets to it (same
  popup) - the lazygit "undo" story; `Esc` back.
- **Branches pane**: `w` worktree menu - list worktrees, `a` add (branch
  + path form), `d` remove (confirm), `Enter` switches the tab's repo
  to it; `m` submodule menu - list, `u` update --init, `Enter` opens it
  as the tab's repo.
- **PRs pane**: `Enter` already views; `c` checks out the PR's branch
  (`gh pr checkout <n>`), `m` merges it (`gh pr merge` with a method
  popup: merge / squash / rebase; typed confirm).
- **Bisect**: `B` in Log starts (`git bisect start`, the cursor commit
  as bad, prompt for good), then the pane header shows `bisect:
  testing <sha> (N steps left)`, `g` / `b` mark good / bad, `s` skip,
  `R` reset; the review opens the current commit.
- **Custom commands**: `[git] commands = [{ key = "x", name = "...",
  command = "git ... {sha} {branch} {file}", confirm = true }]` run from
  the pane their placeholders need, output in a popup viewer; the
  which-key sheet lists them under `<leader> x`? no - plain keys only
  within the configured set, validated against built-ins at load
  (collisions reported in the status line and skipped).
- Keep the viewer rule, ASCII, no Ctrl/Alt, no bare Space.

## Files

`crates/kludge-tab-git/src/{lib.rs, git/cmd.rs, ops/{commit,branch,
log}.rs (+ new reflog.rs, worktree.rs, bisect.rs, custom.rs)}`,
`crates/kludge-config` (`[git] commands`), crate guide,
`docs/guides/git.md`, `CHANGELOG.md`.

## Tests that must pass

Fixture repos: cherry-pick (clean and conflicting -> resolve popup),
revert, each reset kind, tag create / list / delete / push to a local
origin, reflog listing and reset from it, worktree add / remove /
switch, submodule list / update (a local submodule), PR checkout and
merge argv through the fake `gh`, bisect start / good / bad / skip /
reset with the header text, a custom command with every placeholder and
a collision report; glyph guards; `cargo test --workspace`; slim build.

## Measurement

Status refresh unchanged (existing probe); the reflog of 10k entries
renders windowed under 1 ms per frame.

## Builder brief

Implement in your worktree on branch `git-pass-2`; one commit at the
end with the trailer `Co-Authored-By: Claude Fable 5.1
<noreply@anthropic.com>`. Read `CLAUDE.md`,
`crates/kludge-tab-git/CLAUDE.md`, `docs/plans/git-parity.md`,
`docs/plans/ship-and-pr-review.md`, this plan. No `cargo fmt --all`, no
`git stash` / `git checkout --` / `git restore` / `git reset` in the
kludge tree (fixture repos are yours); no live binary; no network (fake
`gh`); no Ctrl/Alt; no bare Space; ASCII; `CARGO_PROFILE_DEV_DEBUG=0`.
Other builders work concurrently in every other tab crate and
kludge-core - stay in kludge-tab-git and the `[git]` config struct.
Gates: `cargo test --workspace --no-fail-fast` exits 0, `cargo check
--no-default-features -p kludge-core --tests`. Report: the key table
per pane, test counts, deviations, unverified.
