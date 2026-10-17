# kludge-agents — chat router + ACP/ollama + the embedder

ACP / ollama / echo / copilot / aider router + `EmbeddingClient` (and
`KgEmbedder`, its face for the code index) + the coder layer. The
coder `Index` (RAG over local repos) lives in `kludge-kg` since 5.0 and
is re-exported here.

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
- **The index moved to `kludge-kg` in 5.0** (`index.rs`, `walk.rs`, `git
  mv`, history kept), with the symbol scanner, item-shaped chunks,
  hybrid search and `uses` edges - see `crates/kludge-kg/CLAUDE.md`.
  This crate re-exports it under the old paths (`pub use
  kludge_kg::index; pub use kludge_kg::index::Index; pub use
  kludge_kg::walk;`), so `kludge_agents::index::{Index, Hit,
  INDEX_TABLES, canonical_root, ...}` and `kludge_agents::walk::Excludes`
  still resolve.
- **The embedder boundary.** `kludge-kg` cannot depend on this crate, so
  it takes an `Arc<dyn kludge_kg::Embedder>` (`embed` /
  `embed_if_resident` / `is_resident` / `unavailable_reason`, blocking).
  `embeddings::KgEmbedder { client: Arc<EmbeddingClient>, rt: Handle }`
  implements it by `block_on` through the runtime handle
  (`KgEmbedder::shared(client, rt)` is what `Index::new` takes);
  callers that want `EmbeddingClient` methods (`is_loading`, the help
  modal's corpus) take the client from `Services`, not from
  `Index::embedder()`.
- **Multi-hop retrieval is gone.** `search_multihop` is an alias of
  `search` (the hybrid search's exact-name lift covers what the
  symbol-mining second hop did); `[coder] multihop_retrieval` is parsed
  and ignored. The `!agent` call sites still call `search_multihop`.
- The decomposer's retrieved-context headers (`coder/decomposer.rs`,
  `hit_header`) read `--- path :: start-end  kind qualname (score s)
  ---`, the symbol only when the chunk has one.
- `EmbeddingClient::unavailable_reason()` - the disabled backend's
  message or the lazy model's failed load (`LazyModel::failure`), for
  "embeddings unavailable: ..." lines.

## ChatContext

Tabs may surface a `ChatContext` (in `kludge-tab-api`) summarizing
their current state; chat queries about "this URL" / "this entry"
get the relevant payload as an `Attachment`.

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

## RAG for chat turns (shipped)

`kludge-core::chat::rag_attachment` (in `prepare_turn`, on a worker):
the neighbourhood of a `help`-role turn (`[chat] rag_top_k` (3) hybrid
hits, recency-blended on top of the fused rank, plus the notes, the
definitions and the hubs around them), packed cheapest-first to `[chat]
rag_budget_tokens` (2000, chars / 3.5) as one attachment (K3). The
coder prompts take the same pack: `PromptInputs::context` /
`StepPromptInputs::context` (`[coder] plan_budget_tokens` /
`step_budget_tokens`) replace the per-hit snippets when non-empty.
`AgentManager::prompt_framed` appends a one-send framing to the agent's
system prompt (`!design`, `!why --explain`). See
`docs/guides/indexing.md`.
