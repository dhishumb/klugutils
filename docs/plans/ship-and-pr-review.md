# Test-and-ship pipeline, PR review (approve / request changes / inline comments)

## Goal

Make "I'm done coding" one flow: run the repo's tests, format and
pre-commit, draft the commit message and PR text from the diff with
the agent, commit, push, open the PR - with a stop at every step that
writes. And finish the PR review view: request changes, new inline
comments (and suggestion blocks), not just approve and reply.

## Design

### Ship pipeline (Git tab, `S`; chat `!ship --commit|--pr`; editor `<leader> t s`)
- A **pipeline view** in the Git tab (`ship.rs`): steps `tests` ->
  `format` -> `pre-commit` -> `stage` -> `commit` -> `push` -> `PR`,
  each a row with state (`pending` / `running` / `ok 12s` / `failed` /
  `skipped`), the step's output in the right pane (the read-only
  viewer), `Enter` runs the next step, `a` runs all with the stops
  below, `r` re-runs the failed step, `Esc` leaves (the pipeline keeps
  its state for the session).
- Commands come from `ProjectProfile` (`kludge-agents`'
  `coder/profile.rs`: cache -> `[coder.ship]` -> Justfile / Makefile /
  package.json heuristics -> markers), run through `ctx.child_env()`
  on a worker with streamed output; a failed `tests` stops the
  pipeline (the output pane shows the failure; `<leader> t s` in the
  editor already hands the file to the agent to fix - the pipeline's
  `f` does the same with the failing output as context).
- **Stops** (each a y/N with the content shown first): `stage` shows
  the `git status` list and stages `--modified` (or the files the ship
  was started on); `commit` shows the agent's drafted message
  (`[coder.ship] draft_agent`, else the default agent; prompt = the
  staged diff capped at 400 lines + the branch name + the last 5
  commit subjects for style; the existing streamed-draft code in the
  Git tab's commit editor is reused) in the commit editor - edit, `:wq`
  commits, `:q` aborts; `push` shows the remote and branch (`-u` on a
  new branch); `PR` shows the drafted title + body (prompt = the
  commits on the branch + the diff summary; body gets a `## Testing`
  section listing the pipeline's results) in the PR editor, `:wq`
  creates it with `gh pr create` and shows the URL; `y` copies it.
  No agent configured: the editors open empty, nothing else changes.
- `!ship` gains `--commit` (through the commit stop) and `--pr`
  (through PR); without them it is today's test+format pass. The Git
  tab's `S` starts the pipeline over `--modified`; the editor's
  `<leader> t s` keeps its meaning (single file, agent fixes) and
  `<leader> t S` starts the pipeline.
- Rules: no output under the chat lock; every git / gh / test process
  on a worker with the child env; per-session pipeline state; ASCII;
  the viewer rule for the output pane.

### PR review completion (Git tab review view)
- `R` = request changes (body in the editor; `gh pr review --request-changes
  --body-file`), `A` approve (as today), `C` comment-only review
  (`--comment`).
- **New inline comment** on the diff line under the cursor (`c` in the
  review diff; `V` selection -> a multi-line comment with `start_line`):
  `gh api repos/{owner}/{repo}/pulls/<n>/comments -f body= -f path= -F
  line= -f side=RIGHT|LEFT -f commit_id=<head sha>`; a comment typed as
  a **suggestion** (`s` instead of `c`, prefilled with the selected
  lines in a ```suggestion fence) posts the same way. Pending comments
  can be batched: `c` adds to a draft review (`gh api .../pulls/<n>/reviews`
  with `comments: [...]` and `event` from `A` / `R` / `C` at submit),
  drawn as `[draft]` markers in the gutter until submitted; `d` on a
  draft removes it.
- Threads: `x` resolves / unresolves the thread under the cursor
  (GraphQL `resolveReviewThread` via `gh api graphql`), the thread list
  shows resolved ones dimmed; `o` opens the PR in the browser (`gh pr
  view --web`).
- All gh calls on workers, errors verbatim in the status line; nothing
  cached to disk.

## Files

`crates/kludge-tab-git/src/{ship.rs (new), lib.rs, git/cmd.rs,
review/{mod,render,...}.rs}`, `crates/kludge-core/src/chat.rs`
(`!ship --commit --pr` -> `TabAction::ShipPipeline`),
`crates/kludge-tab-api/src/lib.rs` (`TabAction::ShipPipeline { files,
through }`), `crates/kludge-agents/src/coder/profile.rs` (if a command
needs exposing), `crates/kludge-tab-editor/src/lib.rs` (only the
`<leader> t S` chord posting the action - keep this edit to the chord
table; another builder works in that crate), crate guides,
`docs/guides/{git,coder}.md`, `CHANGELOG.md`.

## Tests that must pass

1. Pipeline over a fixture repo with a Justfile: steps run in order
   with the child env, a failing test stops it and `r` re-runs, `a`
   stops at stage / commit / push / PR; the commit stop opens the
   editor with the fake agent's draft; `:q` aborts and nothing is
   committed; `:wq` commits with that message; push to a local
   `origin` with `-u` on a new branch; `gh` is a fake script recording
   argv for `pr create` and the body contains `## Testing`.
2. `!ship --commit` / `--pr` post the action; without flags behaviour
   unchanged (existing tests).
3. Review: `R` / `C` build the right `gh pr review` argv; `c` on a
   line and on a selection posts the right `gh api` fields (path,
   line, start_line, side, commit_id); `s` prefills the suggestion
   fence; draft batching submits one review with the comments and
   the event; `x` posts the GraphQL mutation; resolved threads dimmed;
   `o` runs `gh pr view --web`.
4. Glyph guards for the pipeline and the draft markers; no Ctrl/Alt;
   no bare Space; `cargo test --workspace`; slim build.

## Measurement

Pipeline overhead per step under 5 ms beyond the process itself
(spawn through the existing worker); the review view's frame time
unchanged with 50 draft markers.

## Builder brief

Implement in your worktree on branch `ship-and-pr-review`; one commit
at the end with the trailer `Co-Authored-By: Claude Fable 5.1
<noreply@anthropic.com>`. Read `CLAUDE.md`,
`crates/kludge-tab-git/CLAUDE.md`, `crates/kludge-core/CLAUDE.md`
(chat, `!ship`), `docs/guides/coder.md` (`!ship`, `ProjectProfile`),
`docs/plans/git-parity.md`, this plan. No `cargo fmt --all`, no `git
stash` / `git checkout --` / `git restore` / `git reset` in the kludge
tree (fixture repos are yours); no live binary; no network (a fake `gh`
on PATH); no Ctrl/Alt; no bare Space; ASCII. Another builder works
concurrently in kludge-tab-editor / kludge-buffer / kludge-lsp - touch
the editor only for the `<leader> t S` chord line. Gates: `cargo test
--workspace --no-fail-fast` exits 0, `cargo check --no-default-features
-p kludge-core --tests`. Report: the pipeline render, the stop
sequence, the gh argv per review action, test counts, deviations,
unverified.
