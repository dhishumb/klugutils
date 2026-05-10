# Coding-agent loop (`!agent`)

Status: **live**. Phases A–E + v2 polish are shipping. The LanceDB
swap is the only major deferred item; see
[`docs/CODER.md`](../CODER.md) for the full status table.

## What it does

Given a free-form utterance ("rename `Foo` to `Bar` everywhere",
"add a `!todos` chat command that lists every TODO comment in
`src/`"), kludge:

1. Retrieves relevant code from the local index. The planner also
   sees the **directory map** captured by the last `!index` (under a
   `[repo layout — captured by !index]` section in its prompt) so it
   can reason about file organization in addition to top-k chunks.
2. Asks the **planner** agent to break the request into ordered, small
   steps; you confirm or trim with `!skip`.
3. For each step, retrieves a focused set of context, asks the
   **coder** agent to produce a diff, applies it via the existing
   `!apply` flow, then runs your project's test/check command.
4. On test failure: feeds the failure back to the coder and retries
   the step (up to `coder.iteration.max_retries_per_step`).
5. On success: runs the **reviewer** agent + the native lint over the
   touched files. Findings are advisory — you re-prompt if you want
   them addressed.
6. The loop ends when every non-skipped step has run.

You retain control: every diff prompts before applying (unless you
pass `--yolo`); `q`/`Esc` aborts mid-run; `!cancel` interrupts the
agent currently streaming.

## What's wired today (Phases A · A.5 · B · C · D · E + v2 polish)

| Command                          | Status   | Effect                                                  |
| -------------------------------- | -------- | ------------------------------------------------------- |
| `!index [path] [--reset]`        | live     | Walk + embed + persist. HNSW search inside. See [indexing.md](indexing.md). |
| `!search <query>`                | live     | Top-k snippets via the index.                           |
| `!rules` / `!rules reload`       | live     | List / reload merged rules. See [rules.md](rules.md).   |
| `!lint <path>`                   | live     | Run native lints over one file.                         |
| `!agent --dry <utt>`             | live     | Print the resolved snapshot (roles / test cmd / counts) without dispatching the planner. |
| `!agent <utterance>`             | live     | End-to-end loop: decompose → confirm → per-step generate → `!apply`-style confirm → test → retry-on-fail → reviewer → advance. |
| `!skip <n> [n...]`               | live     | While a plan is awaiting confirm, mark steps as skipped. |
| `!unskip <n> [n... \| all]`      | live     | Un-mark previously skipped steps.                       |
| `!tree`                          | live     | Print the directory map captured by the last `!index` (also injected into every planner prompt). |

## Configuration (`~/.kludge/config.toml`)

The `[coder]` block is already in place — all knobs documented in the
default file.

```toml
[coder]
enabled    = true
auto_index = true       # !agent kicks off !index if no index yet
top_k      = 8          # retrieval count for the decomposer
step_top_k = 4          # focused retrieval per step

[coder.roles]
# Each role falls back to the chat default if unset.
# planner  = "claude"
# coder    = "aider"
# reviewer = "claude"

[coder.test]
# Auto-detected from project markers when empty.
command    = []
timeout_ms = 120000

[coder.iteration]
max_steps_total      = 12
max_retries_per_step = 3
fail_open            = true
```

See [`config.md`](config.md) for the full schema.

## The rules layer

`~/.kludge/rules.toml` (your defaults across every project) and
`<repo>/.kludge/rules.toml` (project-specific, checked in). Project
overrides user. Two flavours:

- **Free-form rules** — concatenated into the agent's system prompt
  before generation. Use these for style guidance ("no unwrap in
  production code", "every public fn gets a doc comment", "use
  existing helpers in `src/agents/`").
- **Machine-checkable lints** — regex-based deny / require rules fired
  by the native kludge lint as advisory annotations on the generated
  diff and on `!lint <path>`.

See [`rules.md`](rules.md) for the full schema and
[`docs/CODER.md`](../CODER.md) for where it slots into the loop.

## End-to-end loop

```
> !agent add a !todos command that lists every TODO comment in src/

agent run · decomposing
  utterance · add a !todos command that lists every TODO comment in src/
  retrieval · 6 hit(s):
    0.81  src/chat.rs:1180-1260
    …
claude: <streaming response>
plan ▸ wire a !todos chat command · 4 step(s) · 4 runnable · conf 0.82
   1. [edit] src/chat.rs — add cmd_todos handler
   2. [edit] src/chat.rs — wire "todos" into run_command match
   3. [edit] src/chat.rs — !todos line in cmd_help
   4. [run]  cargo check
  confirm · y=accept · n/q=abort

# (skip step 4 if you want to run cargo check yourself):
> !skip 4
skipped: 4
plan ▸ … · 4 step(s) · 3 runnable · conf 0.82
   1. [edit] …
   …
   · [skipped] 4. [run] cargo check

> y
coder run · accepted · executing 3 step(s)

step 1/4 · [edit] add cmd_todos handler
… coder streams …
step plan · 1 action(s) · launching apply
apply ▸ 1 step(s) from aider
 [1] [edit] src/chat.rs — add cmd_todos handler
 ... unified diff ...
   → confirm: y=run · n=skip · a=yolo · q=abort
> y
  · wrote 4128 bytes → src/chat.rs
apply complete ▸ 1 ok · 0 skipped · 0 failed
test · running: $ cargo check
test · ✓ exit 0
reviewer · claude
claude: - [info] src/chat.rs:1320 — consider sorting lints by path before printing
reviewer · advisory only · advancing

step 2/4 · [edit] …
…
step 4/4 · skipped (user)
coder run · complete · 3 step(s) · 1 file(s) touched
native lint · no findings
  test cmd was: cargo check (Cargo.toml)
```

When a `cargo check` (or whatever your test command is) fails, the
loop captures stdout / stderr, prints them, and re-prompts the coder
with the failure attached. Up to `coder.iteration.max_retries_per_step`
retries; on exhaustion `coder.iteration.fail_open = true` keeps going
to the next step (logged), `false` aborts the run.

See [`docs/CODER.md`](../CODER.md) for the implementation plan and
[`docs/AGENTS.md`](../AGENTS.md) for the underlying chat /
multi-agent foundation.

## FAQ

**Why not a single agent that does everything?**
Different agents have different strengths. claude with a long context
and patient reasoning makes a good planner / reviewer; aider's
file-oriented surgical edits make a good coder; a fast local ollama
model is great for boilerplate. Per-role configuration lets you mix
and match without changing your workflow.

**Does the agent commit for me?**
No. kludge writes files; commits stay your decision. We want every
change to land through your normal review/commit flow.

**What runs my tests?**
`coder.test.command` (configurable, auto-detected from project
markers). The same `tokio::process::Command` runner that powers `!sh`
and the existing `!apply` Run step.

**Can I see what got sent to the agent?**
Every retrieval, every prompt, every diff is rendered in the
transcript. The system prompt (rules) is currently hidden but will
get a `!debug system` toggle in a later phase.
