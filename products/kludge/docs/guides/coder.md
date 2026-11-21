# Coding-agent loop (`!agent`)

Give the chat a task in plain words and kludge plans it, edits files a
step at a time, runs your tests and has a reviewer look over the result.
Every `!` command is in [keys.md](keys.md#chat-commands-); the confirm
keys are in [keys.md](keys.md#chat---answering-a-confirm).

## What it does

You type `!agent rename Foo to Bar everywhere`. kludge:

1. Retrieves the relevant code from the index, plus the target repo's
   layout (its package, entry points, top-level entries).
2. Asks the **planner** agent for ordered, small steps and shows a plan
   card.
3. Waits for you: `y` runs it, `n` or `q` aborts. `!skip 3` drops step 3
   first.
4. For each step, asks the **coder** agent for a diff, shows it as
   `!apply` does, and writes it when you answer `y`.
5. Runs your test command. On failure it feeds the output back to the
   coder and retries the step.
6. Runs the **reviewer** agent and the native lints over the touched
   files. Findings are advisory; nothing is undone.

`!cancel` interrupts the agent that is streaming. Run `!agent --dry
<task>` first to see the roles, test command and retrieval counts with no
agent call.

## Set it up

You want the loop to use the right agents. Name them in the config and
save:

```toml
[coder.roles]
planner  = "claude"
coder    = "aider"
reviewer = "claude"

[coder.test]
command    = []          # empty: detected from the project
timeout_ms = 120000
```

A role you leave out uses the chat's default agent. With `command` empty
the test command comes from project markers: `Cargo.toml` runs `cargo
check`, `package.json` `npm test`, `pyproject.toml` `pytest`, `go.mod`
`go test ./...`. The loop needs an index of the repo first: see
[indexing.md](indexing.md).

## Run a task

1. In the chat, type `!agent add a command that lists every TODO in src/`.
2. Read the plan card and press `y` (or `!skip 4` first, then `y`).
3. For each step a diff appears. `y` writes it, `n` skips it, `a` takes
   the rest without asking, `q` stops.
4. Watch `test | ok` or the failure and its retry.
5. At the end you see the files touched and any lint findings.

`!apply` is the same confirm for a plan an agent gave in a normal answer.

## Limit how far it goes

Under `[coder.iteration]`: `max_steps_total` (12) caps the steps,
`max_retries_per_step` (3) the retries on a failing test, and `fail_open`
(true) carries on past a step that ran out of retries; `false` stops the
run. `[coder] plan_budget_tokens` (2500) and `step_budget_tokens` (1500)
cap the retrieved context each prompt carries; `top_k` and `step_top_k`
cap the hits.

## Resume after a restart

A run is saved when its plan is parsed and before each step. After a
restart the chat lists unfinished runs. `!runs` lists every saved run,
`!run <id>` shows one in full and `!resume [id]` continues the newest (or
the one you name) from the step it stopped at.

## Test and ship a file

You finished a change and want tests and formatting. In the Editor,
`<leader> t s` hands the buffer's file to the loop. In the chat:

```
!ship src/a.rs src/b.rs     # explicit paths
!ship --modified            # working-tree changes
!ship --staged              # staged for the next commit
!ship --since main          # everything new on this branch
!ship --last 3              # files in the last 3 commits
```

Paths or one git range, at most 20 existing files, one repo. kludge finds
the repo's test, format and pre-commit commands (your overrides, then the
`Justfile` / `Makefile` / `package.json` recipes, then a table by project
type) and runs one planned pass.

## Ship through the Git tab

You want tests, format, stage, commit and a PR in one flow. `!ship
--commit` (or `--pr` to also push and open the PR) opens the Git tab's
ship pipeline over the files: tests, format, pre-commit, stage, commit.
A failed test stops it, and every write waits for your `y`. The commit
and PR text are drafted by `[coder.ship] draft_agent`, else the default
agent. The Editor's `<leader> t p` opens the same pipeline. See the
[Git guide](git.md).

```toml
[coder.ship]
test       = ["cargo", "nextest", "run"]   # override detection
format     = []                            # empty: skip the step
pre_commit = ["just", "precommit"]
draft_agent = "claude"
```

`mode`, `llm_derive_profile`, `llm_derive_timeout_ms` and
`prompt_template` are accepted but do nothing.

## Work and home setups

Roles let one config serve two machines: cheap agents at work, stronger
ones at home. Keep the two as config overlays (`[profile] active`, see
[config.md](config.md#profile)) that set `[coder.roles]` differently.

## Rules the agent follows

Free-form rules go into the agent's prompt and `[[lints]]` check the
generated code. They come from the `rules` document and
`<repo>/.kludge/rules.toml`. See [rules.md](rules.md).

## FAQ

**Does the agent commit for me?** Not by itself. The loop writes files
after your `y`. `!ship --commit` / `--pr` hand them to the Git tab's
pipeline, which asks before every write.

**What runs my tests?** `[coder.test] command`, else the one detected
from the project.

**Why use different agents per role?** A long-context agent plans and
reviews well, an edit-focused one writes clean diffs, and a small local
model is enough for boilerplate.

**Can I see what was sent?** Every retrieval, prompt and diff appears in
the transcript. The rules' system prompt does not.
