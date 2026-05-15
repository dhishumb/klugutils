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

## Coder index (`!agent`)

`!agent` is a separate layer on top of the chat: RAG over the local
repo, decompose-then-iterate workflow, project + user rules,
advisory review. Orchestration lives in kludge; code generation
stays delegated to the configured ACP agents.

- Plan: `docs/CODER.md`
- User guides: `docs/guides/{coder,indexing,rules}.md`
- Status: Phase A (RAG indexing) is shipping. Phases B–F queued.
- Vector store: LanceDB native ANN. `Index` no longer maintains its
  own HNSW — `search()` delegates to `VectorStore::search`
  (cosine distance) on the `coder/index/chunks` table. Chunks are
  stored as vector rows: id (sha256-derived) + embedding
  (FixedSizeList) + payload_json (path / line range / snippet /
  repo_root / indexed_at).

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

## Phase 5b — RAG-augmented ollama prompts (queued)

Goal: when an ollama-routed prompt arrives, query
`Index::search(prompt, top_k)` for the top-K nearest chunks in
`coder/index/chunks` and inject them into the system prompt as
additional grounded context. Makes ollama answers about the
kludge codebase actually code-aware instead of generic.

Investigation start: `ollama.rs` (agent impl), `index.rs`
(search API), and the call site in `kludge-core::chat::pick_targets`
→ agent dispatch.
