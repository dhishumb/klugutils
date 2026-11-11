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
(`lib.rs::AgentFactory`). Built-ins (`echo`, `acp`, `ollama`, and
`local` under `bundled-llm`) expose `EchoFactory` / `AcpFactory` /
`OllamaFactory` / `LocalFactory` and are pre-installed by
`AgentRegistry::with_builtins()`. The app shell builds the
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

## The `local` kind: an in-process LLM (`local.rs`, feature `bundled-llm`)

`kind = "local"` agents run a small llama-family chat model inside the
process through `vendor/aalpaca-lite` (GGUF, Metal on macOS, the
portable CPU path elsewhere; see its `VENDORED.md`). Default-on;
`--no-default-features` drops it (the machinery below still compiles,
`status_line()` says `llm: not in this build`, no factory registers).

- **One model per process, process-wide.** `spawn_session` rebuilds the
  registry each call (the Git tab's one-shot drafts), so the model can't
  live in a factory: `local::global()` holds one `LocalLlm` and the
  `[router.local]` settings (`local::configure(LocalSettings { config,
  models_dir })`, called by kludge-core's `Services::with_embed`,
  `ChatPane::sync_config` on a reload and the `slm` verbs - a settings
  swap, never a load). `LocalFactory::spawn` -> `spawn_on(llm,
  settings, cfg, rt)`.
- **Which GGUF** (`LocalSettings::key_for`): the agent's own `model` (a
  `.gguf` path, or a directory name under `<models>/llm/`) when set, else
  `[router.local]`'s `path` / `<models>/llm/<model>/model.gguf` (`models`
  = the bundled embedder's `resolved_model_dir`). The default model's name
  (`kludge_config::LOCAL_MODEL`, from the config or the agent's own
  `model`) resolves through `kludge_config::resolve_named_model`: while its
  file is missing, the newest installed `LOCAL_PREVIOUS` model. A session
  resolves the key per turn, so a model installed meanwhile is the next
  turn's. The `ModelKey` (path,
  `ctx`, `threads`, `compute`) of a turn differing from the resident
  one's means a reload (the old model dropped first).
- **The LazyModel shape for a generator.** Nothing at start: no model, no
  thread. `submit(Turn)` starts the `kludge-llm` worker on the first turn;
  every turn from every session queues there and runs in order; the
  worker loads on the turn that needs it, generates, and streams
  `TurnEvent::{Token, Notice, Done}` over the turn's own tokio channel -
  never on the caller's thread, never under the chat lock. While a turn
  runs the model is out of the slot (`Slot::Resident { model: None }`:
  status still reads resident; idle unload can't drop it).
- **Idle unload**: after each turn and every `IDLE_POLL` (30 s) the
  worker calls `unload_if_idle(clock())` (the clock injected, tests pass
  their own instants); past `[router.local] idle_unload_minutes` (15; 0 =
  keep) the model drops and the worker thread ends, so an idle server
  holds neither. (The CPU path's K/V cache is mapped, not malloc'd -
  `vendor/aalpaca-lite` `kv_cache.rs` - so an unload hands it back: macOS's
  malloc would otherwise keep up to 1.9 GB of it charged to the process.) `submit` starts a new worker when the old one has handed
  the queue back (under the queue's lock, so no turn is lost).
- **No model file**: one `Notice(NO_MODEL)` = `local: no model (kludge
  fetch-models --llm)` and `Done(None)`; the session forwards it as an
  `AgentEvent::Error` + `Done`, which the Git tab's role walk treats as
  "produced nothing" and moves on. A failed load stays failed for that key
  (another key retries).
- `kludge server status`: `local::status_line()` - `llm: <model> resident
  (metal), 2.4 GB` / `llm: not loaded` / `llm: loading` / `llm: failed:
  <why>`; `status_line_for(state, settings)` appends ` (llama3.2-3b-v3 not
  installed: kludge fetch-models --llm)` while a previous default stands
  in (`LocalSettings::stand_in_for`).
- Turns are greedy (`temperature = 0`), `max_tokens` from `[router.local]`;
  the system prompt and the user message (`local::user_message`: the
  context block, a blank line, the question - the chat's size check and
  `slm dataset --set chat` build it with the same function) go in as the
  chat template's system / user messages (think off).
- **The exact check** (6.3): the `Generator` for `aalpaca_lite::Model`
  encodes the prompt once with the model's tokenizer and refuses it whole
  when `tokens > window - max_tokens` (`check_fits`: `prompt is N tokens,
  over the M that fit (ctx W - max_tokens K)`), then generates from those
  ids (`generate_ids`) - one `Notice` and `Done(None)`, never a cut
  prompt. The chat sends such a turn to `[router] fallback`.
- **The repeat guard** (6.3, every local turn, chat and Git drafts):
  `RepeatGuard` watches the streamed pieces; per period `p` in
  `REPEAT_MIN..=REPEAT_MAX` (8..=48) it counts the trailing pieces equal
  to the piece `p` back and holds them back while they match (released
  when the match breaks), so when the last `p` pieces repeat back to back
  for the third time the turn stops at the end of the first copy: one
  `Notice(REPEAT_STOPPED)` (`local: stopped a repeat`, forwarded as an
  `AgentEvent::System`, not an error) and `Done`. The vendored sampler
  has no repetition penalty and stays untouched.
- **The second look** (help design 7, `docs/plans/help-second-look.md`):
  `spawn_on` finds a turn's help excerpts by the attachment label
  (`is_help_excerpts`: `HELP_EXCERPTS_LABEL` = `kludge reference`, the
  label kludge-core's `help_corpus` packs under). With
  `[[agents]] second_look > 0` (`kludge_config::SECOND_LOOK_SECTIONS`, 3)
  and that attachment, the first generation goes through a
  `RefusalHold`: pieces are held while the text so far is a prefix of
  `REFUSAL_PREFIX` (`NOT_COVERED` up to "cover that"; `NOT_COVERED` lives
  here, kludge-core's `slm dataset --set chat` re-exports it) and
  released the moment it diverges. A finished, clean (no notice, not
  cancelled) reply that `is_refusal` is not shown: the turn is generated
  again once - same system prompt, context, question, params and cancel
  flag - with the excerpt body replaced by the mode's intro plus the
  best `second_look` sections (`excerpt_sections` splits at `--- <section>
  (<source>) ---` headers, best first as packed; `best_sections` counts a
  section's consecutive parts once). That answer is buffered, then shown
  unless it is the refusal again, failed / was cancelled, or
  (`second_look_guard`, `SECOND_LOOK_GUARD` true) `keys_grounded` finds a
  backticked span that is no whole key (`has_key` over `loose` text) of
  the narrowed sections or the system prompt - then the first refusal is
  shown. One `Done` carries both generations' usage summed. No
  `AgentEvent::System` line; one server-log line per second look. No
  excerpts or `second_look = 0`: `stream_turn`, the old path event for
  event. `has_key` / `keys_grounded` / `backticks` / `loose` are the one
  matcher `kludge slm recall`'s `keys` and the chat dataset's miss test
  use (kludge-core re-exports them).
  `second_look_mode` (`kludge_config::SecondLookMode`, default `Force`)
  picks the intro (`SecondLook::intro`): `Ask` -> `SECOND_LOOK_INTRO`
  (still allows "the excerpts don't cover it"), `Insist` / `Force` ->
  `SECOND_LOOK_INSIST_INTRO` (no way out). `Force` also sets the second
  generation's `GenParams::ban_first_of = REFUSAL_PREFIX`
  (`SecondLook::params`, via `Generation::submit_with`) and forces the
  guard on. The worker (`run_turn`) resolves `ban_first_of` into
  `GenParams::ban_first` with the loaded model's
  `Generator::first_token_ids` (default: none) - for `aalpaca_lite::Model`
  the token after the assistant turn's opening as its template renders
  it (`render([user "x"])` encoded, then the same with the text appended;
  the encoding of the text alone if the opening's ids are not a prefix):
  791 (`The`) for Llama 3.2's tokenizer - and hands it to the vendored
  `GenOpts::ban_first` (KLUDGE-PATCH: logits -inf at step 0 only).
  **The defaults are measured** (2026-11-05, `llama3.2-3b-v3`, bundled
  BGE-small, blind Opus rating, share of 2s and 3s; off / insist 2 /
  force 2 / force 3): kludge chat (40) 68 / 75 / 75 / 80%, other tools
  (36) 61 / 67 / 67 / 69%, absent-eval (20) 90% in every column; `ask`
  refused again on every second look. Hence force, 3 sections, guard
  on; the bars were 80% chat (met) and 80% tools (not met). Tests that
  exercise ask / insist set the mode (and `second_look = 2`) explicitly
  (`ask_two`); `the_defaults_force_three_sections_guarded` pins the
  defaults.
- `kludge_agents::aalpaca_lite` re-exports the vendored crate (feature
  `bundled-llm`) for callers that drive a model directly (`kludge slm
  bench`).

Tests (`local::tests`, a fake `Generator` behind an injected loader and
clock, no model file read): `a_repeat_stops_the_turn` (a phrase forever:
one copy shown, one notice; a list sharing a prefix never cut),
`the_overflow_check_names_its_numbers`,
`the_local_overflow_is_a_notice_not_a_truncation` (the tiny fixture GGUF,
`ctx` 256), `loads_on_first_turn_not_at_start`,
`idle_unload_is_driven_by_an_injected_clock`,
`two_queued_turns_run_in_order` (a gate holds the first),
`the_default_model_loads_nothing_without_a_local_turn` (`[router.local]`
names the published model by default: the settings alone load nothing),
`a_missing_model_file_is_one_notice_and_no_panic` (also through a
session), `generation_never_runs_on_the_caller_thread`,
`an_agents_own_model_overrides_the_config`,
`the_status_line_names_the_state`,
`the_previous_default_stands_in_until_the_default_is_installed`; the second look over a `Scripted`
generator (replies from a script, four characters a piece, every prompt
recorded): `a_refusal_is_held_and_asked_again_with_fewer_excerpts`,
`an_answer_streams_without_a_second_look`, `a_second_refusal_stands`,
`a_refusal_without_excerpts_never_looks_again`,
`the_guard_keeps_the_refusal_for_an_ungrounded_key` (and keeps a prose
answer, a key of the system prompt), `second_look_zero_streams_as_before`,
`the_refusal_prefix_and_the_key_matcher`, the modes
(`insist_asks_without_a_way_out`,
`force_bans_the_refusals_first_token_on_the_second_generation_only` - the
fake records each call's `ban_first` -, `each_mode_shapes_the_second_prompt`,
`the_model_names_the_refusals_first_token` on the tiny fixture GGUF,
`the_defaults_force_three_sections_guarded`);
aalpaca-lite's `ban_first_masks_only_the_first_sampled_token`; kludge-core's
`help_corpus::tests::the_local_split_gives_the_packed_excerpts_back_in_order`
packs real turns and checks the split. The real model path is covered by
kludge-tab-git's role-walk tests on the tiny fixture GGUF.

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
- An HTTP embed's error is `embeddings::error_chain` (7.6.1): reqwest's
  line plus every `source` (`error sending request for url (..):
  operation timed out`) - the top line alone hid a timeout. Tests
  `the_error_chain_names_every_source`, `a_failed_send_carries_its_cause`
  (a loopback listener that closes every connection).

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
chat lock). A failed load stays `Failed` for `RETRY_FAILED_AFTER` (60 s,
the model's injected `Clock`), then the next explicit use (`embed`,
`begin_load`) loads again - an ORT hiccup needs no restart (test
`a_failed_load_retries_on_use_after_a_minute`).

## One client per process, swappable (6.7)

`EmbeddingClient` keeps its backend behind a lock (`Slot { cfg,
top_network, backend, dim, revalidate_at }`); every method clones the
backend out and drops the lock before any wait. So every holder of the
`Arc` - tabs, the chat, `KgEmbedder` (the index), the help corpus -
reaches the current backend:

- `reconfigure(&cfg)`: a `[router.embeddings]` that differs (its JSON)
  builds a new backend in place and bumps `generation()` (kludge-core's
  `Services::sync_embedder`, from `reload_config` and every session's
  `sync_config`). The old model drops when its in-flight embeds finish.
- A bundled backend disabled for **missing files** looks again on use,
  at most every `REVALIDATE_EVERY` (30 s, the injected `Clock`:
  `new_with_clock`), so `kludge fetch-models` needs no restart; found ->
  a lazy model (not loaded), `generation()` bumped.
- `identity()` -> `kludge_storage::vec_meta::ActiveIdentity { backend,
  model, dim }`: the dimension from the bundled model's `config.json`
  (`hidden_size`, `bundled::model_dim`) or the fake's, else learned from
  the first embed of this generation; a disabled client names its
  configured backend. `written(dim)` is the `VecIdentity` a writer
  records (`vec/meta`); `state_text()` is `kludge server status`'s word.
  `model_id()` = `<backend>:<model>` from the identity (the help
  corpus's cache key; `HelpSlot::model_id` follows a swap through
  `Embedder::name`).
- `EmbeddingsRouter` keys its agent vectors by the client's
  generation, so a swapped model never scores against old vectors.
- Tests: `embeddings::tests::{identity_names_backend_model_and_dimension,
  reconfigure_swaps_in_place,
  a_disabled_bundled_client_finds_the_files_after_they_appear}`;
  `with_fake_model_named(model, dims)` for the re-embed tests.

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

## How a `help`-role agent gets the key reference (6.3)

`AgentConfig::help_mode()` (`kludge-config`): `full` - `prompt_framed`
puts the whole `help_text` (`set_help_text`) before the agent's own
system prompt, byte-identical to 6.2 (golden:
`prompt_tests::copilot_prompt_is_unchanged`, `src/golden/`) - or
`retrieved` (a `local` agent's default) - the compact fixed text
(`set_help_compact`, kludge-core's `help_corpus::compact_system_prompt`)
in its place; the turn's excerpts arrive as an attachment built by the
chat. `prompt_tests::a_retrieved_agent_gets_the_compact_prompt`.
`EmbeddingClient::model_id()` (`<backend>:<model>`) keys the help
corpus's cached vectors; `EmbeddingsRouter::prompt_vector(text)` hands
back the vector the last `route` made, so the turn's retrieval reuses it.
