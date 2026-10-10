# kludge-agents — chat router + ACP/ollama/coder index

ACP / ollama / echo / copilot / aider router + `EmbeddingClient` +
the coder `Index` (RAG over local repo).

## Routing

`router.rs::route()` evaluates `[routes]` from `~/.kludge/config.toml`
in BTreeMap (lexicographic) order. The first matching rule whose
agent list contains any *configured* agent wins. Rules use
`contains:<token>` / `tab:<kind>` / `ext:<ext>` predicates,
comma-separated for AND. Falls back to `role_tiebreak` (keyword →
role match → ordered by weight), then `default_agent()` (returns
`router.fallback` or the first agent in the list).

User can override per-message with `!<agent-name>` (e.g. `!aider`).
Optional model token: `!claude opus "..."` resolves the alias
through `AgentConfig::resolve_model`, or `!claude @claude-opus-4-7 "..."`
takes an explicit model id. The one-shot override is consumed by
the next `submit_prompt`; the cached session is respawned when the
model changes (per-(agent, model) caching).

## Pluggable agent kinds — AgentFactory

Agent kinds register through the `AgentFactory` trait
(`lib.rs::AgentFactory`). Built-ins (`echo`, `acp`, `ollama`) expose
`EchoFactory` / `AcpFactory` / `OllamaFactory` and are pre-installed
by `AgentRegistry::with_builtins()`. The app shell builds the
registry, conditionally registers addon factories behind cargo
features, and hands an `Arc<AgentRegistry>` to
`AgentManager::with_registry`. New addon kinds:

1. New crate `crates/kludge-agent-<name>/` with a `Cargo.toml` depending
   on `kludge-agents` (default-features = false) and `kludge-config`.
2. `pub struct <Name>Factory;` + `impl AgentFactory for <Name>Factory`.
3. Add as `optional = true` dep + feature flag on `kludge-core` (mirror
   `agent-azure` in `crates/kludge-core/Cargo.toml`).
4. Register inside `crates/kludge-core/src/chat.rs` behind
   `#[cfg(feature = "agent-<name>")]`.

The legacy free function `kludge_agents::spawn_session` still works —
it dispatches through `AgentRegistry::with_builtins()`, so the Git
tab's one-shot commit-drafter path stays correct without plumbing a
registry through. Addon kinds are not reachable from `spawn_session`;
they must go through the manager.

## Model catalog + cost policy

`AgentConfig` carries an optional `models: Vec<ModelEntry>` (id,
multiplier, tier, aliases, confirm) plus `default_model` /
`fallback_model` and an `AgentPolicy` (max_multiplier, prefer_free,
warn_above, daily_budget_units). When `models[]` is empty the agent
falls back to using the legacy `model` field literally. Resolution
helpers: `AgentConfig::resolve_model(alias_or_id)` and
`AgentConfig::effective_default_model()`.

Top-level `[policy.roles.<role>]` overrides bind a role to a specific
(agent, model) pair; takes precedence over per-agent defaults.

Chat enforces the multiplier cap before dispatch — sends past
`max_multiplier` are refused with a hint about the explicit-id
override; nothing prompts (yet — confirm-flow + hint-bar are a
separate v1.5 work item).

## Coder index (`!agent`)

`!agent` is a separate layer on top of the chat: RAG over the local
repo, decompose-then-iterate workflow, project + user rules,
advisory review. Orchestration lives in kludge; code generation
stays delegated to the configured ACP agents.

- Plan: `docs/CODER.md`
- User guides: `docs/guides/{coder,indexing,rules}.md`
- Status: Phase A (RAG indexing) is shipping. Phases B–F queued.
- Vector store: sqlite-vec (a `vec0` table, exact cosine KNN; 4.0
  replaced LanceDB). `Index` no longer maintains its own HNSW —
  `search()` delegates to `VectorStore::search` (cosine distance) on
  the `coder/index/chunks` table; `search_where` widens to
  `MAX_FILTERED_FETCH` (4000, under vec0's 4096 cap). Chunks are
  stored as vector rows: id (sha256-derived) + embedding (`f32`s) +
  payload JSON (path / line range / snippet / repo_root / indexed_at).
- **Roots.** `repo_root` is stored canonical (`index::canonical_root`:
  symlinks resolved — `/var` → `/private/var` — `.` / `..` / trailing
  slashes gone; a missing path normalised lexically), and every
  comparison is by path components (`is_under`, `root_covers`), never
  string equality. Each root keeps its own meta row
  (`repo_meta:<root>` in `coder/index/meta`) and the list of indexed
  roots (`roots`), so `index_repo(B)` never sweeps root A's chunks — the
  pre-fix shared `repo_meta` row did exactly that and is now read once,
  only by the root `dir_map` says it belonged to. Runs for one root are
  serialised (`root_locks`); `covering_root(root)` answers "is anything
  indexed here?" for the search modal's `no index` state.
- **`index_repo_with_progress(root, &|IndexProgress { done, total }|)`**
  walks first (so there is a denominator), then reports after every
  file — the search modal's `i` drives its footer with it. An embed
  failure mid-run stores the meta gathered so far, so the next run
  resumes.
- **`search_where(query, want, fetch, accept)`**: one embed, then the
  vector search widens ×4 per round (to `MAX_FILTERED_FETCH` = 4000)
  until `want` hits pass `accept` or the table runs out — the root /
  include-filter / exclusion filter of Semantic and Ask.
- **Exclusions** (`walk.rs`, `Excludes`): `[search] exclude` patterns
  (`Index::set_search_exclude`, set by kludge-core at startup and on
  reload) plus the root's `.kludge/search-ignore`, gitignore syntax,
  compiled into one `Gitignore` at the walk root and applied in the
  index walk's `filter_entry`. A newly excluded file's chunks are swept
  as stale on the next run. The search modal's Files / Text walkers use
  the same type.
- `EmbeddingClient::unavailable_reason()` — the disabled backend's
  message or the lazy model's failed load (`LazyModel::failure`), for
  "embeddings unavailable: ..." lines.

## ChatContext

Tabs may surface a `ChatContext` (in `kludge-tab-api`) summarizing
their current state; chat queries about "this URL" / "this entry"
get the relevant payload as an `Attachment`.

## Multi-hop retrieval (`Index::search_multihop`)

`!agent` retrieval calls go through `search_multihop` (when
`[coder] multihop_retrieval = true`, default) instead of plain
`search`. Flow:

1. First-hop vector search on the original query.
2. Mine declared symbols (`fn` / `struct` / `enum` / `trait` /
   `type` / `impl` / `def` / `class` / `function` names plus
   CamelCase type identifiers) from the top hits, filtering out
   generic noise (`Vec`, `Option`, `Result`, `String`, …).
3. Re-embed `<original query> <symbol …>` (cap 6 symbols) and run
   a second search.
4. Merge: dedupe by (path, line range), keep the better score on
   collisions, re-rank, truncate to `2 × top_k`.

Falls back to first-hop result if extraction yields no symbols or
the second hop errors. Plain `Index::search` is unchanged — only
the two `!agent` callsites in `chat.rs` opt in (decomposer kickoff
+ per-step retrieval). Other consumers (`!search`, RAG-augmented
help in `pick_targets`, the DB tab) continue to use single-hop.

## Lazy in-process model (`embeddings/lazy.rs`)

`BundledBackend::build` only validates the model files; nothing loads
until the first `embed()`. `LazyModel` holds a poison-safe
`Mutex<Slot>` — `Unloaded` / `Loading` / `Resident(Arc<dyn LocalModel>)`
/ `Failed` — plus a `Notify`, `last_used` and a load counter. The first
embed starts the load on a `kludge-embed-load` std thread; concurrent
callers wait on the `Notify`; every embed runs on `spawn_blocking` and
bumps `last_used`. `spawn_idle_reaper(rt, 30 s)` drops the model once
`last_used` is older than `idle_unload_minutes` (5; `0` keeps it).
`begin_load()` never blocks and `embed_if_resident()` never loads — use
those from anything that must not wait (help modal, code under the
chat lock). A failed load stays `Failed` until the server restarts.

Threads: fastembed 4 hardcodes `with_intra_threads(available_parallelism())`,
so the cap is `ort::init().with_global_thread_pool(intra = threads,
inter = 1)` committed once before the first session (`threads = 4`;
ort ignores per-session threads when the global pool exists). The
model's `par_chunks` gets a one-thread rayon pool so it can't start the
global rayon pool (one thread per core, forever). The ORT pool threads
persist across an unload — the environment is a process singleton.
Tests use `EmbeddingClient::with_fake_model(delay, idle)`.

RAG for a chat turn is `rag_attachment` inside `prepare_turn` (chat.rs),
off the chat lock; it is no longer part of `pick_targets`.

## Phase 5b — RAG-augmented ollama prompts (queued)

Goal: when an ollama-routed prompt arrives, query
`Index::search(prompt, top_k)` for the top-K nearest chunks in
`coder/index/chunks` and inject them into the system prompt as
additional grounded context. Makes ollama answers about the
kludge codebase actually code-aware instead of generic.

Investigation start: `ollama.rs` (agent impl), `index.rs`
(search API), and the call site in `kludge-core::chat::pick_targets`
→ agent dispatch.
