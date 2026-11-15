# kludge — coding agent layer

Status: shipped in **v1.0.0** (2026-05-15). Phases A–F plus the
Tier-2 polish (multi-hop retrieval, resumable runs, AST-based Rust
lints, step-DAG analysis) and the store swap (LanceDB in v1, SQLite +
sqlite-vec since 4.0) are live. Only a few
nice-to-haves remain.

## Status at a glance

| Slice                                  | Status         | Surface area                                       |
| -------------------------------------- | -------------- | -------------------------------------------------- |
| Phase A — RAG indexing                 | ✅ done (hybrid, 5.0) | `!index` / `!search` / `kludge kg`: symbols, item-shaped chunks, hybrid search (vectors + full text + exact symbol names), `uses` edges - the `kludge-kg` crate, the store's `coder/index/*` and `kg/*` |
| Phase A.5 — vector search              | ✅ done (sqlite-vec, 4.0) | Exact cosine KNN in a `vec0` table (LanceDB's ANN in v1-v3). The `instant-distance` HNSW from the v0 era is gone. |
| Phase B — Rules layer                  | ✅ done        | `rules.toml` (user + project), `!rules`, `!lint`   |
| Phase C — Coder scaffolding            | ✅ done        | `Coder { roles, test cmd resolution }`             |
| Phase D — Decomposer                   | ✅ done        | `!agent <utt>` → planner → plan card → confirm     |
| Phase E v1 — Iteration loop            | ✅ done        | per-step coder + `ApplyState` + native lint        |
| Phase E v2 polish                      | ✅ done        | auto test cmd + retry, reviewer pass, `!skip`      |
| Phase F — Documentation                | ✅ done        | this doc + `guides/coder.md` / `indexing.md` / `rules.md` |
| Store swap                             | ✅ done (v1, 4.0) | Single embedded store backs KV + vector tables (+ full text since 4.0: SQLite) |
| RAG 8/5 — Multi-hop retrieval          | superseded (5.0) | The hybrid search's exact-name lift covers it; `search_multihop` is an alias of `search` and `[coder] multihop_retrieval` is ignored |
| Coder 12/2 — Resumable runs            | ✅ done        | `coder/runs` checkpoints; `!resume [id]`           |
| Coder 12/5 — AST-based lints (Rust)    | ✅ done        | `ast = "rust/unwrap-call"` / `"rust/panic-macro"`; tree-sitter for other langs queued |
| Coder 12/6 — Concurrent step execution | ◐ partial     | DAG analysis + `!plan-deps` shipped; actual concurrent dispatch deferred (needs multi-stream agents) |
| Per-role token-cost footer             | ⏳ deferred    | data already collected in `usage_by_agent`         |
| Inline diff card during apply          | ⏳ deferred    | full-file replacement today                        |
| Auto-watch + reindex on save           | ⏳ deferred    | manual `!index` for now                            |

A real coding-agent loop on top of the chat infrastructure
(see [`docs/AGENTS.md`](AGENTS.md)). The orchestration, retrieval,
rules enforcement, and review live in kludge; code generation stays
delegated to the configured ACP agents (claude / aider / opencode /
copilot / ollama).

## What this layer adds

```
                       ┌─────────────────┐
   user utterance ────▶│   Decomposer    │  planner role
                       │  (uses RAG)     │     ↓
                       └────────┬────────┘   CoderPlan
                                ▼
                       ┌─────────────────┐
                       │   StepLoop      │  for each step:
                       │                 │   - retrieve focused context
                       │                 │   - coder role → diff
                       │                 │   - !apply (existing)
                       │                 │   - run test_command
                       │                 │   - native lint advisory
                       │                 │   - reviewer role advisory
                       └────────┬────────┘
                                ▼
                       ┌─────────────────┐
                       │   Final report  │  steps run · tests pass · annotations
                       └─────────────────┘
```

One chat command (`!agent <utterance>`) drives the whole loop.
Code generation stays delegated; everything else is kludge's job.

## Decisions

| Area              | Choice                                                         |
| ----------------- | -------------------------------------------------------------- |
| Vector store      | **SQLite + sqlite-vec** (since 4.0; LanceDB v1-v3) — one embedded file with exact cosine KNN. Backs both KV-shaped tables and vector-shaped tables behind the `KvStore` / `VectorStore` traits in `kludge-storage`. |
| Rules location    | **Both** `~/.kludge/rules.toml` (user defaults) + `<repo>/.kludge/rules.toml` (per-project, checked in). Project wins on conflict. |
| Agent roles       | **Per-role agent** (`coder.roles.{planner, coder, reviewer}`); each falls back to chat default if unset. |
| Enforcement       | **System prompt + native kludge lint + run tests/checks + reviewer pass.** Tests drive the iteration loop; reviewer + native lint are advisory annotations. The loop stops only when the task finishes; the user re-prompts based on observation. |

### Vector-store history

v0 of the index used `instant-distance` (pure-Rust embedded HNSW)
on top of a sled tree, with brute-force cosine as a fallback. v1
swapped to LanceDB once upstream `lance` built cleanly — LanceDB's
native ANN means the separate HNSW blob is gone, the `Index` API
is unchanged from the caller's perspective, and KV + vector both
share one on-disk store. 4.0 replaced LanceDB with one SQLite file
(sqlite-vec for the vectors, FTS5 for text): the tables are small and
read a row at a time, so an exact KNN is fast enough and the build lost
the arrow / datafusion stack.

### Why not Qdrant

Qdrant is great, but it's a separate server process. For a personal
coding agent on one repo at a time, the operational footprint isn't
worth the feature gain. The embedded store indexes the active repo in seconds
and lives next to the rest of the on-disk state. If we ever want
filtering / snapshots / multi-repo querying, a Qdrant adapter
behind the same `VectorStore` trait is one file.

## Phases

### Phase A — RAG indexing  · DONE (hybrid since 5.0)
- `kludge-kg` (`index.rs`; it lived in `kludge-agents` until 5.0,
  which still re-exports it) walks the repo (gitignore-aware via
  the `ignore` crate), scans each file's symbols, cuts one chunk per
  declaration (windows for what no symbol covers), embeds each through
  the `Embedder` trait (kludge-agents' `KgEmbedder` over the shared
  `EmbeddingClient`), and upserts into the `coder/index/chunks` vector
  table, the `fts_kg_chunks` full-text index, `kg/symbols` / `kg/names`
  / `kg/edges` and `coder/index/meta` (mtime + chunk-id list +
  persisted directory map).
- Search is hybrid: vector and full-text lists fused by reciprocal
  rank, the chunks of a symbol the query names lifted first.
- Chat commands: `!index [path|--all] [--reset]`, `!search <query>`,
  `!tree`; CLI `kludge kg search | symbol | index | roots`.
- See [`guides/indexing.md`](guides/indexing.md).

### Phase A.5 — vector search  · DONE (sqlite-vec since 4.0)
- v0 of this phase rolled `instant-distance` HNSW with brute-force
  cosine fallback into a separate `coder/index/hnsw` sled tree.
- v1 swapped to LanceDB's native cosine ANN (and 4.0 to sqlite-vec's
  exact KNN): no separate blob to
  maintain, the rebuild step is gone, and the `Index::search` /
  `search_multihop` public API is unchanged from the caller's
  perspective.

### Phase B — Rules layer  · DONE
- `src/rules.rs` loads `~/.kludge/rules.toml` (user; or
  `$KLUDGE_RULES_PATH`) + `<repo>/.kludge/rules.toml` (project,
  walked up from cwd). Both optional; missing files are silently
  empty. Project entries are appended after user entries and
  duplicates are dropped (case-sensitive); lints are concatenated
  user-then-project.
- Two surfaces:
  - `Rules::system_prompt()` — flatten the merged free-form sections
    into a `[kludge rules — observe these for every change]` block
    suitable for prepending to a system prompt. Wired in Phase D/E
    when the coder loop actually dispatches.
  - `Rules::lint_file(path, content)` — apply regex-based deny /
    require rules against a single file. Returns `Finding` advisory
    annotations.
- Lints support `name`, `message`, `severity`
  (`info` / `warn` / `block`), `paths` / `exclude` (globs via
  `globset`), `deny` regex, and a `require` + optional `preceding`
  pair for "must have a doc comment above pub fn"-style rules. Bad
  regexes / globs are skipped per-rule with a transcript warning so
  one broken rule doesn't disable the rest.
- Chat commands:
  - `!rules` — list sources, count rules + sections + lints.
  - `!rules reload` — re-read both files.
  - `!lint <path>` — run lints over a single file in the worktree.
  - `!reload` also re-reads rules.
- See [`guides/rules.md`](guides/rules.md).

### Phase C — Coder scaffolding & config  · DONE
- `src/agents/coder/mod.rs` with `Coder { config }` + helpers:
  - `Coder::resolve_role(role)` returns the agent name for a role,
    falling back to the chat default when `[coder.roles].<role>` is
    unset (and reports `fallback: true` so the caller can show it).
  - `Coder::resolve_test_command(repo_root)` honours
    `[coder.test].command` if set, otherwise sniffs the project
    root for the first matching marker
    (`Cargo.toml` → `cargo check`, `package.json` → `npm test`,
    `pyproject.toml` → `pytest`, `go.mod` → `go test ./...`).
  - `find_repo_root(start)` walks up from a path looking for the
    first project marker or `.git/`; falls back to the start path.
- `Coder` lives on `ChatPane`; `!reload` rebuilds it alongside the
  config.
- `!agent <utterance>` is a **placeholder** — emits a structured
  snapshot of the run that *would* happen (utterance, repo root,
  resolved roles, resolved test command, index chunk count, rules
  count). The decomposer + iteration loop wire in with Phase D and E.

### Phase D — Decomposer  · DONE
- `src/agents/coder/decomposer.rs` defines `CoderPlan { summary,
  steps, confidence, author }` and `CoderStep { description, intent,
  target_files, hints }`. `StepIntent` is `edit / create / investigate
  / run / other`.
- `build_prompt(...)` constructs the planner-role user prompt:
  rules block (from `Rules::system_prompt`) → user request →
  detected workspace (repo root, test command, role assignments) →
  retrieved context (top-k cosine snippets, line-clamped) → JSON
  output spec inside `<coder-plan>...</coder-plan>` tags.
- `extract_coder_plan(body, author)` parses the tagged block; falls
  back to `<plan>...</plan>` when the planner deviated.
- `!agent <utterance>` (or `!agent --dry <utterance>` for snapshot
  only):
  - Validates: planner agent set, index has chunks.
  - Retrieves top-k via `Index::search`.
  - Dispatches the planner directly (bypassing routing).
  - Streams tokens like any agent turn.
  - On Done, parses the plan and renders a card; prompt:
    `confirm · y=accept (Phase E executes), n/q=abort`.
  - User can press `y`/`n`/`q`/`Esc`. Phase D ends at confirmation —
    accepting prints the next-up summary; the per-step execution
    loop is Phase E.
- Per-step removal during confirm (`n` on a single step) deferred to
  Phase E when the executor lands.

### Phase E — Iteration loop  · DONE (v1)
- `src/agents/coder/decomposer.rs::build_step_prompt` builds the
  per-step coder prompt: rules block → step header (intent /
  description / target files / hints) → user request → focused
  retrieval (top-`coder.step_top_k` cosine snippets) → kludge `<plan>`
  output spec.
- After the user accepts the decomposition, `chat.rs` walks
  `CoderPlan.steps` sequentially:
  - `start_coder_step()` retrieves focused context, dispatches the
    coder role with the step prompt, transitions to
    `GeneratingStep`.
  - `try_finalize_coder` catches the coder's Done, parses the plan
    via the existing `extract_plan` (so per-step diffs reuse the
    Phase 6 schema with `kind`/`target`/`content`/`command`), and
    hands it to `ApplyState` via a new `start_apply_with_plan`.
  - `finish_apply` calls `advance_coder_after_apply`, which advances
    the run to the next step or finalises it.
- Final summary tallies touched files (every `target` from every
  applied step) and runs the native lint over their on-disk content,
  rendering advisory annotations in the transcript.
- `n` / `q` / `Esc` while ApplyState confirms aborts the whole
  coder run; the chat reports `coder run · aborted during apply`.
- **Loop terminates only when all steps complete** — no auto-abort
  on lint findings, per the brief.
- v2 polish (DONE):
  - Automatic `coder.test.command` run after every step's apply.
  - On non-zero exit, the captured stdout/stderr stream into the
    transcript and the coder is re-prompted with a `build_retry_prompt`
    (rules + step + test output + retry counter). Up to
    `coder.iteration.max_retries_per_step` retries; on exhaustion
    `coder.iteration.fail_open = true` advances, `false` aborts.
  - Reviewer-agent advisory pass after a passing test. Builds a
    `build_review_prompt` with the rules + step + on-disk content of
    every `target` the run has touched (line-clamped). Reviewer notes
    stream into the transcript; advancing is automatic.
  - `!skip <n> [n...]` / `!unskip <n> [n... | all]` while the plan card
    is awaiting confirm. Skipped steps render with `[skipped]` and are
    walked over by `start_coder_step`. While `AwaitingConfirm`, the
    `y/n/q` confirm only intercepts when the input field is empty so
    `!skip` typed and Entered works as expected.

- Still deferred: live diff card during apply (today we render full file
  content); cost surfacing per role; AST-based lints.

### Phase F — Documentation  · DONE
- [`docs/guides/coder.md`](guides/coder.md) — end-user walkthrough
  with a full example transcript (decompose → confirm → per-step
  generate / apply → test (with retry) → reviewer → advance →
  native lint).
- [`docs/guides/rules.md`](guides/rules.md) — schema reference,
  free-form rule sections + machine-checkable lints, severity
  levels, kludge-flavoured example.
- [`docs/guides/indexing.md`](guides/indexing.md) —
  `!index` / `!search` reference, what's walked, tuning, on-disk
  paths, embedding-model setup, perf notes.
- [`docs/USER_GUIDE.md`](USER_GUIDE.md) /
  [`docs/AGENTS.md`](AGENTS.md) /
  [`docs/guides/keybindings.md`](guides/keybindings.md) /
  [`docs/guides/chat.md`](guides/chat.md) all cross-link the coder
  layer and list its commands.
- [`CLAUDE.md`](../CLAUDE.md) gets a pointer for future contributors.

## Reuse explicitly

| Existing                                            | Used by                                      |
| --------------------------------------------------- | -------------------------------------------- |
| `agents::embeddings::EmbeddingClient::embed`        | `index.rs` (same Ollama client / model)      |
| `agents::plan::extract_plan` + `Plan`/`PlanStep`    | decomposer output, step output, `!apply`     |
| `agents::AgentManager::prompt`                      | role-specific calls (planner/coder/reviewer) |
| `chat::ApplyState` + `!apply` machinery             | per-step edit execution                      |
| `tabs::Attachment::{Text, File, Json}`              | retrieved snippets attached to prompts       |
| `tokio::process::Command` (`cmd_sh`/`!apply` runs)  | test command runner                          |
| `config::Config::load_or_default`                   | extended for `[coder]` block (already done)  |

## Data shapes

### `Index` (sqlite-vec since 4.0)

```rust
struct ChunkPayload {
    repo_root: String,
    path: String,
    chunk_idx: u32,
    start_line: u32,
    end_line: u32,
    content: String,
    indexed_at: i64,
}
```

Store tables:
- `coder/index/chunks` (vector) — one row per chunk: id
  (sha256(repo|path|chunk_idx)) + embedding (`f32`s, a `vec0` row) +
  payload JSON (serialized `ChunkPayload`).
- `coder/index/meta` (KV) — single `repo_meta` blob mapping
  `path → (mtime, chunk_ids)` for incremental re-embed, plus the
  `dir_map` blob captured during `!index`.

### `<repo>/.kludge/rules.toml` (project) + `~/.kludge/rules.toml` (user)

```toml
# Free-form text rules — concatenated into the agent's system prompt.
[code.style]
rules = [
  "Use Result<T, E> over panics. .unwrap() is fine in tests only.",
  "Prefer iterators over manual loops where readable.",
]

[code.patterns]
rules = ["Use existing helpers in src/agents/ before adding new ones."]

[code.tests]
rules = ["Every change to src/ adds or updates a test in the same module."]

[agent_use]
rules = [
  "Use claude for design discussion / multi-file refactors.",
  "Use aider for focused single-file edits.",
]

# Machine-checkable rules — fired by the native kludge lint as advisory
# annotations on the generated diff.
[[lints]]
name      = "no-unwrap"
deny      = '\.unwrap\('
paths     = ["src/**/*.rs"]
exclude   = ["**/tests/**", "**/*_test.rs"]
severity  = "warn"
message   = "Don't unwrap in production code; propagate the error."
```

### `CoderPlan` / `CoderStep` (extends existing `Plan`)

```rust
struct CoderPlan {
    summary: String,
    steps: Vec<CoderStep>,
    confidence: f32,
    author: String,
}

struct CoderStep {
    description: String,
    intent: StepIntent,        // Edit / Create / Run / Investigate
    target_files: Vec<PathBuf>,
    hints: Vec<String>,
}
```

Each `CoderStep` produces a regular `Plan { steps: [PlanStep] }` from
the coder agent, so `!apply` works as-is on each generated step.

## Open follow-ups (out of scope today)

- ~~Persisted run history (`coder/runs` table).~~ Shipped — `!runs` / `!run <id>`.
- ~~Resumable runs after restart.~~ Shipped (Phase 12/2). Run state is checkpointed to `coder/runs` after the plan is parsed and again before each step is dispatched (`status = "in_flight"`, full plan + step index + test command). On chat startup any in-flight records are listed in the transcript with a hint to `!resume [id]`. `!resume` defaults to the newest in-flight run, accepts a prefix id, and rebuilds the `CoderRun` then re-dispatches the coder agent at the saved step. Generating/applying/testing/reviewing all snap back to "re-issue this step" — the in-process channels can't survive a restart, so the cleanest restart point is the step boundary.
- Per-role token-cost surfacing in the chat footer.
- ~~AST-based lints (`syn` for Rust; tree-sitter for everything else).~~ Shipped (Phase 12/5) for Rust. `[[lints]]` entries now accept `ast = "rust/unwrap-call"` (or `rust/panic-macro`) instead of `deny` / `require`; the lint engine parses the file with `syn` and walks it with a `syn::visit::Visit` that tracks `#[cfg(test)]` / `#[test]` scope so production-only findings get emitted. Tree-sitter for non-Rust languages is queued — the `AstCheck` enum + dispatch is ready to grow.
- Concurrent step execution where dependencies allow. **Partial (Phase 12/6).** `coder::step_dag::analyze` computes parallelism-eligible groups from `target_files` overlap (greedy, plan-order; `Run` / `Investigate` / target-less steps get their own group as opaque ops). The plan render annotates each step with its group (`[g1]` ...) when any group has > 1 member, and `!plan-deps` dumps the full breakdown. Actual concurrent dispatch is still deferred — the agent layer keeps one session per agent and single-stream backends like ollama would serialise prompts anyway. The grouping is the substrate; once multi-stream agents or a per-step session pool land, the dispatch loop can fan out across each group's steps.
- Multi-language test discovery beyond cargo / npm / pytest / go.
- Recency boost in retrieval (recently edited files weighted higher).
- Auto-watch + reindex on file change (currently manual via `!index`).
- ~~LanceDB swap once upstream is fixed.~~ Shipped in v1; replaced by SQLite + sqlite-vec in 4.0.
