# Coding-agent loop (`!agent`)

Status: **live as of v1.0.0** (Phases A–E plus Tier-2 polish:
multi-hop retrieval, resumable runs, AST-based Rust lints, step-DAG
analysis). See [`docs/CODER.md`](../CODER.md) for the engineering
status table.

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
| `!index [path] [--reset]`        | live     | Walk + embed + persist into the store; exact cosine search (sqlite-vec). See [indexing.md](indexing.md). |
| `!search <query>`                | live     | Top-k snippets via the index.                           |
| `!rules` / `!rules reload`       | live     | List / reload merged rules. See [rules.md](rules.md).   |
| `!lint <path>`                   | live     | Run native lints over one file.                         |
| `!agent --dry <utt>`             | live     | Print the resolved snapshot (roles / test cmd / counts) without dispatching the planner. |
| `!agent <utterance>`             | live     | End-to-end loop: decompose → confirm → per-step generate → `!apply`-style confirm → test → retry-on-fail → reviewer → advance. |
| `!skip <n> [n...]`               | live     | While a plan is awaiting confirm, mark steps as skipped. |
| `!unskip <n> [n... \| all]`      | live     | Un-mark previously skipped steps.                       |
| `!tree`                          | live     | Print the directory map captured by the last `!index` (also injected into every planner prompt). |
| `!runs` / `!run <id>`            | live     | List persisted coder runs (newest first) / dump one. Records survive restart. |
| `!resume [id]`                   | live     | Pick up an in-flight coder run after a restart (defaults to the newest record with `status = "in_flight"`). |
| `!plan-deps`                     | live     | Dump the current plan's parallelism-eligible step groups (target-file overlap analysis). |
| `!ship <path…>` / `!ship --modified` / `!ship --staged` / `!ship --since <ref>` / `!ship --last <N>` | live | Specialised test+format pass over one or more files. Either pass explicit paths or one git-range flag — flag forms resolve via `git diff --name-only` / `git log --name-only`, dedupe to existing files, cap at 20. Resolves a per-repo `ProjectProfile` (heuristic-first; LLM-derived fallback is the seam for opt-in), hands the coder loop a structured utterance naming the test / format / pre-commit commands. Editor `<leader> t s` chord wires the single-file variant. |
| `!ship --commit [<path…> \| --modified]` / `!ship --pr [...]` | live | Hand the files (none: every modified tracked file) to the Git tab's **ship pipeline** instead: tests -> format -> pre-commit -> stage -> commit (-> push -> PR with `--pr`), stopping before every write. Posts `TabAction::ShipPipeline` from the view - no git under the chat lock. The other range flags are refused with these. Editor `<leader> t p` / the Git tab's `W` open the same pipeline. |

## `!ship` (test + format workflow)

`!ship` runs a specialised test+format pass over one or more
files. The Editor tab binds the single-file form to `<leader> t s`
so the routine "I'm done coding, generate tests + format" pass is
one chord. For batches, type the command directly in chat:

```
!ship src/a.rs src/b.rs              # explicit paths
!ship --modified                      # working-tree changes
!ship --staged                        # staged for the next commit
!ship --since main                    # everything new on this branch
!ship --last 3                        # files touched in the last 3 commits
```

Batch invocations dedupe to existing files under a single repo
root (mixing repos errors out), cap at 20 entries (warn + truncate
beyond), and run as one coder-loop with one structured utterance.
The planner naturally per-file-decomposes via multi-hop
retrieval. Token cost is one planner call regardless of the batch
size — fits the cheap-model envelope.

**ProjectProfile** (`crates/kludge-agents/src/coder/profile.rs`)
captures the repo's actual commands:

```
ProjectProfile {
  test:       ResolvedCommand { argv, origin },   // required
  format:     Option<ResolvedCommand>,
  pre_commit: Option<ResolvedCommand>,
  watched_files: BTreeMap<PathBuf, u64>,          // for cache invalidation
}
```

**Derivation priority** (first hit wins):

1. **Cache** — `coder/project_profiles` KV table, keyed by sha256
   of the repo root. Returned when every `watched_files` mtime
   still matches. Invalidated whenever `!index` finishes for the
   same root, so reopening kludge + reindexing always picks up
   fresh tooling.
2. **`[coder.ship]` overrides** — `test` / `format` / `pre_commit`
   in config. An explicit empty Vec disables the step entirely.
3. **Heuristic scan** — parses `Justfile` / `justfile` /
   `Makefile` recipes and `package.json` scripts for the keyword
   set `fmt | format | test | tests | precommit | pre-commit |
   pre_commit`. Presence of `.pre-commit-config.yaml` implies
   `pre-commit run --all-files`. Deterministic, no LLM.
4. **LLM-derived fallback** (opt-in, default off via
   `[coder.ship] llm_derive_profile = false`). Reserved seam —
   v1 of Phase 2 wires the config / storage path; the chat layer
   will own LLM dispatch in a follow-up.
5. **Marker fallback** — `FORMATTER_TABLE` parallel to
   `MARKER_TABLE`: Cargo.toml → cargo fmt, package.json → npx
   prettier --write ., pyproject.toml → ruff format ., go.mod →
   gofmt -w .

**Config** — minimum surface needed for the work / home split
called out below:

```toml
[coder.ship]
# Per-command overrides (any subset). Skip detection by setting an
# empty Vec for a slot.
test       = ["cargo", "nextest", "run"]
format     = []                            # explicit skip
pre_commit = ["just", "precommit"]

# Latency / cost knobs.
mode = "fast"                # "fast" (default) | "balanced" | "thorough"
llm_derive_profile = false   # opt-in seam (no LLM in v1 of Phase 2)
llm_derive_timeout_ms = 8000

# Planner prompt override (advanced).
# prompt_template = "..."

# The agent that drafts the Git tab pipeline's commit message and PR
# text (default: the default agent; none configured: write your own).
# draft_agent = "claude"
```

### `!ship --commit` / `--pr` (the Git tab pipeline)

With `--commit` or `--pr`, `!ship` doesn't start an agent pass: it
opens the Git tab's ship pipeline over the files (explicit paths, or
`--modified` / nothing for every modified tracked file) and runs it.
The pipeline runs the same `ProjectProfile` commands (read from the
cache, else derived - it writes no cache row itself), with the
session's profile env, as visible rows: `tests` -> `format` ->
`pre-commit` -> `stage` -> `commit`, and with `--pr` -> `push` -> `PR`.
A failed `tests` stops it; every write stops for you first (stage and
push y/N, the commit and PR editors on the agent's draft - `[coder.ship]
draft_agent`, else the default agent). See the Git guide's "Ship
pipeline" section for the keys. The editor's `<leader> t p` and the Git
tab's `W` open the same pipeline (all the way to the PR) without
running it; `<leader> t s` keeps its meaning (one file, the agent
writes tests and formats).

**Work / home agent split** is fully expressible via the existing
`[coder.roles]` block (`spawn_commit_draft`'s
`agent_with_role` pattern). Example configs:

```toml
# at work — cost-sensitive
[coder.roles]
planner  = "copilot-cheap"
coder    = "copilot-cheap"
reviewer = "copilot-cheap"

[coder.ship]
mode = "fast"
llm_derive_profile = false
```

```toml
# at home — quality-first
[coder.roles]
planner  = "ollama"
coder    = "claude"
reviewer = "ollama"

[coder.ship]
mode = "thorough"
llm_derive_profile = true   # (LLM dispatch lands in a follow-up)
```

## v2 polish details

- **Multi-hop retrieval** (`[coder] multihop_retrieval`, default
  `true`). After the first vector search, kludge mines declared
  symbols (`fn` / `struct` / `enum` / `trait` / `type` / `impl` /
  `def` / `class` / `function` names plus CamelCase types,
  filtering generic noise like `Vec` / `Option` / `Result`),
  re-embeds `<query> <symbol …>` (cap 6 symbols), and merges the
  two result sets by `(path, line range)`. Catches the call sites
  of types the original utterance didn't name explicitly. Set
  the flag to `false` to fall back to single-hop.
- **Resumable runs.** State is checkpointed to `coder/runs` after
  the plan is parsed (`status = "in_flight"`, `current_phase =
  "awaiting_confirm"`) and again before each step's coder-agent
  dispatch (`current_phase = "generating_step"`). On chat startup
  any in-flight records surface in the transcript with a hint to
  `!resume [id]`. `!resume` rebuilds the `CoderRun` and re-issues
  the prompt at the saved step. Generating / applying / testing /
  reviewing all snap back to "re-issue this step" — the step
  boundary is the cleanest restart point.
- **AST-based Rust lints.** `[[lints]] ast = "rust/unwrap-call"`
  or `"rust/panic-macro"` swaps the per-line regex check for a
  `syn::visit::Visit` walk that tracks `#[cfg(test)]` / `#[test]`
  scope. Production-only findings only. See
  [`rules.md`](rules.md) for the full schema. Tree-sitter for
  non-Rust languages is queued — the dispatch is structured to
  grow.
- **Step-DAG analysis.** `coder::step_dag::analyze` walks the
  plan in order and greedily groups consecutive steps with
  disjoint `target_files`. The plan render annotates each step
  with its group (`[g1]`, `[g2]`...) when any group has more than
  one member; `!plan-deps` dumps the full breakdown. Actual
  concurrent dispatch is deferred — single-stream backends like
  ollama would serialise prompts anyway — but the grouping is the
  substrate for future multi-stream agents.

## Configuration (the `config` document)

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

the `rules` config document (your defaults across every project) and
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
plan > wire a !todos chat command | 4 step(s) | 4 runnable | conf 0.82
   1. [edit] src/chat.rs — add cmd_todos handler
   2. [edit] src/chat.rs — wire "todos" into run_command match
   3. [edit] src/chat.rs — !todos line in cmd_help
   4. [run]  cargo check
  confirm · y=accept · n/q=abort

# (skip step 4 if you want to run cargo check yourself):
> !skip 4
skipped: 4
plan > ... | 4 step(s) | 3 runnable | conf 0.82
   1. [edit] …
   …
   · [skipped] 4. [run] cargo check

> y
coder run · accepted · executing 3 step(s)

step 1/4 · [edit] add cmd_todos handler
… coder streams …
step plan · 1 action(s) · launching apply
apply > 1 step(s) from aider
 [1] [edit] src/chat.rs — add cmd_todos handler
 ... unified diff ...
   → confirm: y=run · n=skip · a=yolo · q=abort
> y
  · wrote 4128 bytes → src/chat.rs
apply complete > 1 ok | 0 skipped | 0 failed
test · running: $ cargo check
test | ok exit 0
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
