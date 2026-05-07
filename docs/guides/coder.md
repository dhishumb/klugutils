# Coding-agent loop (`!agent`)

Status: **partial**. Phase A (RAG indexing) is live; phases B–E are
queued. See [`docs/CODER.md`](../CODER.md) for the full plan and where
each piece lives.

This guide describes the **target experience**. Sections marked
*(coming)* will fill in as the corresponding phase lands.

## What it does

Given a free-form utterance ("rename `Foo` to `Bar` everywhere",
"add a `!todos` chat command that lists every TODO comment in
`src/`"), kludge:

1. Retrieves relevant code from the local index (Phase A — DONE).
2. Asks the **planner** agent to break the request into ordered, small
   steps. *(Phase D)*
3. For each step, retrieves a focused set of context, asks the
   **coder** agent to produce a diff, applies it via the existing
   `!apply` flow, then runs your project's test/check command.
4. On test failure: feeds the failure back to the coder and retries
   the step (up to `coder.iteration.max_retries_per_step`).
5. On success: runs the **reviewer** agent + the native lint over the
   diff. Their findings are advisory annotations — you re-prompt if
   you want them addressed.
6. The loop ends when every step in the decomposed plan has run.

You retain control: every diff prompts before applying (unless you
pass `--yolo`); `q`/`Esc` aborts mid-run; `!cancel` interrupts the
agent currently streaming.

## What's wired today (Phases A · A.5 · B · C · D)

| Command                          | Status   | Effect                                                  |
| -------------------------------- | -------- | ------------------------------------------------------- |
| `!index [path] [--reset]`        | live     | Walk + embed + persist. HNSW search inside. See [indexing.md](indexing.md). |
| `!search <query>`                | live     | Top-k snippets via the index.                           |
| `!rules` / `!rules reload`       | live     | List / reload merged rules. See [rules.md](rules.md).   |
| `!lint <path>`                   | live     | Run native lints over one file.                         |
| `!agent --dry <utt>`             | live     | Print the resolved snapshot (roles / test cmd / counts) without dispatching the planner. |
| `!agent <utterance>`             | live     | Decompose via the planner role; render the plan card; `y/n/q` to confirm. **Per-step execution arrives with Phase E** — accepting today just prints the next-up summary and clears the run. |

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

## The rules layer *(coming, Phase B)*

`~/.kludge/rules.toml` (your defaults across every project) and
`<repo>/.kludge/rules.toml` (project-specific, checked in). Project
overrides user. Two flavours:

- **Free-form rules** — concatenated into the agent's system prompt
  before generation. Use these for style guidance ("no unwrap in
  production code", "every public fn gets a doc comment", "use
  existing helpers in `src/agents/`").
- **Machine-checkable lints** — regex-based deny / require rules fired
  by the native kludge lint as advisory annotations on the generated
  diff.

See [`rules.md`](rules.md) (stub) and [`docs/CODER.md`](../CODER.md)
for the schema.

## End-to-end loop (target shape)

```
> !agent add a !todos command that lists every TODO comment in src/

router  ▸ claude (decomposer)
plan    ▸ 4 steps · ~200 LOC · conf 0.78 · json
   1. [edit] src/chat.rs — add cmd_todos handler
   2. [edit] src/chat.rs — wire "todos" into run_command match
   3. [edit] src/chat.rs — !todos line in cmd_help
   4. [run]  cargo check
   confirm? y/n/a/q

(per step)
   retrieve: 4 hits from src/chat.rs
   coder ▸ aider streams diff …
   apply ✓ wrote 2.1 KB
   $ cargo check
     ✓ exit 0
   reviewer ▸ claude: 2 advisory notes
   native-lint: 0 findings
…
apply complete ▸ 4/4 steps ok · cargo check passing · 2 reviewer notes
```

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
