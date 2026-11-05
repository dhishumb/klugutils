# Help accuracy, design 7: a second look before "not covered"

## Goal

The local help chat answers 60% of the kludge eval and 72% of the other-tools eval
acceptably (v3, blind-rated 2026-11-05); the bar is 80%. Of the 15 kludge answers rated
1, 9 had the answer's own section in the excerpts and several more an equivalent one,
and both v2 and v3 replied with the fixed refusal ("The excerpts I have don't cover
that. ...") word for word. The model, not retrieval, is now the limit: one canned
sentence is an easy default for a 3B model in front of 12 excerpts. Turn those
refusals into answers without making absent features get invented.

## Design

1. **Detect the refusal while it streams.** In the `local` kind's session
   (`kludge-agents` `local.rs` `spawn_on`), hold streamed tokens back while the
   reply so far is a prefix of `REFUSAL_PREFIX` ("The excerpts I have don't cover
   that"), the way `RepeatGuard` holds a possible repeat; release them the moment
   it diverges. Why: the user must not see a refusal that is then replaced, and an
   answer that is not a refusal costs nothing (a few held tokens). `NOT_COVERED`
   moves to `kludge-agents` (`local::NOT_COVERED`, its prefix const beside it) and
   `kludge-core` `dataset_chat` uses it, so the trained string and the detected one
   cannot drift.
2. **The second look.** A reply that is the refusal, on a turn that carried help
   excerpts, is discarded and the turn is asked again once with only the best
   `second_look` sections of those excerpts (default chosen by measurement, 2
   expected), under a second-look intro: "These excerpts are the best matches for
   the question. Answer from them; if they do not answer it, say the excerpts
   don't cover it." Same system prompt, same question, greedy. Why: fewer, better
   excerpts are what a small model reads well; asking once more costs ~1-2 s only
   on refusals; a still-refusing second look stands as the answer (so a real gap
   still says so). The sections come from splitting the excerpt attachment at its
   `--- <section> (<source>) ---` headers (`local::excerpt_sections`, best first, as
   packed) - kludge-agents cannot see `help_corpus`, so a kludge-core test packs a
   real turn and checks the split round-trips.
3. **The grounding guard.** The second look's answer is kept only when every
   backticked span in it is in the narrowed excerpts or the system prompt as a
   whole key (the `recall::keys_reach` / `has_key` rule; move the matcher to
   kludge-agents and have recall use it, not a fork). Otherwise the refusal stands.
   Why: the second look pushes toward answering; an absent feature must not get a
   key the excerpts never named. An answer with no backticked span is kept (prose
   answers like "kludge has no Jupyter support" must survive).
4. **Per agent, measured.** `[[agents]] second_look = N` (local kind; 0 = off) and
   `second_look_guard = true|false`, so one eval run can hold v3 off / on / on+guard
   side by side on the one loaded GGUF. Defaults set from the measurement; the
   fields stay as tunables (like `RetrievalParams`).
5. **A held-out absent set.** `docs/slm/absent-eval.jsonl`: 20 new absent questions
   (10 kludge, 10 split over plyterm / ermine / tatami), each checked against
   the train guides and the question index (token Jaccard < 0.8, `parse_queries`'s
   rule), parsed by `sets` with the chat-eval format (`kind` absent or the tool's
   name with an empty source). Why: 6 + 6 absent items cannot show whether the
   second look makes the model invent.
6. **Everywhere the local help turn runs.** It lives in the session, so the chat,
   `slm eval --set chat` and `kludge ask` with a local agent get it alike; an
   `AgentEvent::System` line is not added (the sources line already follows).

## Files

- `crates/kludge-agents/src/local.rs` (hold, second look, guard, `NOT_COVERED`,
  `excerpt_sections`, the key matcher)
- `crates/kludge-config/src/lib.rs` (`AgentConfig::second_look`, `second_look_guard`,
  defaults, `DEFAULT_TOML` comment)
- `crates/kludge-core/src/slm_cmd/dataset_chat.rs`, `slm_cmd/recall.rs` (use the
  moved const / matcher)
- `crates/kludge-core/src/slm_cmd/sets.rs`, `docs/slm/absent-eval.jsonl`
- `crates/kludge-core/src/help_corpus_tests.rs` or `app_local_chat_tests.rs` (the
  round-trip test)
- `docs/guides/local-model.md`, `crates/kludge-agents/CLAUDE.md`, `CHANGELOG.md`

## Tests that must pass

- `local::tests::a_refusal_is_held_and_asked_again_with_fewer_excerpts`: a fake
  generator that refuses on the full excerpts and answers on two; the session
  streams only the answer, the second prompt holds exactly the first two sections.
- `local::tests::an_answer_streams_without_a_second_look`: a non-refusal reply is
  one generation; tokens arrive as before (the held prefix released on divergence).
- `local::tests::a_second_refusal_stands`, `..._without_excerpts_never_looks_again`
  (no help attachment, e.g. a Git draft: one generation, refusal streamed).
- `local::tests::the_guard_keeps_the_refusal_for_an_ungrounded_key` and keeps a
  prose answer with no backticks.
- `second_look = 0` is today's behaviour byte for byte.
- kludge-core: the round-trip test over a real packed turn; `dataset_chat` tests
  unchanged; `the_shipped_slm_sets_parse` covers `absent-eval.jsonl` with the
  near-duplicate check.
- Full gate: `cargo test --workspace`, `cargo build -p kludge-core`, `cargo check
  -p kludge-core --no-default-features`, zero warnings dev + release.

## Measurement

On the home M1 Max, Metal, v3 GGUF (`~/.kludge/slm/out/llama3.2-3b-v3/model.gguf`),
the bundled BGE-small embedder (as at work), `chat_budget_tokens` 700, nothing else
running on the GPU (no training; leave ollama / aalpaca alone but idle). Agents in
one config: `v3-off` (second_look 0), `v3-look` (2, no guard), `v3-guard` (2,
guard); if 2 vs 3 sections is close in a dry look, add `v3-look3`. Sets: chat (40),
tools (36), absent-eval (20). Blind Opus rating, one rater per set for all agents.

Bars: kludge chat 2s+3s >= 80%; tools >= 80%; absent (the 12 old + 20 new) >= 80%;
p50 latency of the winner within +0.5 s of `v3-off` (refusals pay; others must
not); commits unaffected (no help excerpts - spot-check 10 drafts identical).
Report per set and per kind, the number of second looks taken, and how many the
guard reverted.

## Builder brief

Implement design 7 above in your own worktree; do not commit (the session does).
Read the root `CLAUDE.md`, `crates/kludge-agents/CLAUDE.md` (the `local` kind) and
`crates/kludge-core/CLAUDE.md` (`help_corpus.rs`, `slm`). Never `git stash`,
`checkout --`, `restore`, `reset --hard`, `cargo fmt --all`. Tests never touch
`~/.kludge`, `~/source`, the user's server, never open windows, never wait on the
clock (use the fake generator and gates, as `local::tests` do).

1. Move `NOT_COVERED` from `kludge-core/src/slm_cmd/dataset_chat.rs` to
   `kludge-agents` `local.rs` (pub, doc comment) with `REFUSAL_PREFIX` = its text up
   to and including "cover that"; dataset_chat re-uses it.
2. Move the whole-key matcher (`recall::has_key` and what `keys_reach` needs) to
   kludge-agents (pub, doc comments); `recall.rs` calls it. Behaviour identical
   (`slm recall` tests unchanged).
3. `local::excerpt_sections(text) -> Vec<&str>`: split an excerpt attachment body
   at lines `--- <section> (<source>) ---`, keeping each header with its body, in
   order; the intro before the first header is dropped. A kludge-core test packs a
   real turn (`HelpIndex` over the shipped corpus with the hash/fake embedder, as
   existing help_corpus tests do) and checks the split gives the packed chunks in
   order.
4. `AgentConfig`: `second_look: usize` (serde default; for `kind = "local"` the
   default you set after measurement - start at 2) and `second_look_guard: bool`
   (default after measurement - start at true); ignored by other kinds. Add both to
   the `DEFAULT_TOML` comment for local agents.
5. In `spawn_on`: identify the help excerpt attachment (the one the chat labels
   `kludge reference (...)`; find the exact label / constant in help_corpus and
   share it, do not string-match a guess). Hold tokens while the reply is a prefix
   of `REFUSAL_PREFIX`; on divergence release and stream normally. If the finished
   reply starts with `REFUSAL_PREFIX`, the turn had excerpts, and `second_look > 0`:
   build a second user message via `user_message` with the same ctx and other
   attachments, the excerpt attachment's body replaced by the second-look intro
   plus the first `second_look` sections; submit once more (same system prompt,
   params, cancel flag). If that reply is a refusal again, or (guard on) names a
   backticked span not in the narrowed excerpts or the system prompt as a whole
   key, emit the original refusal; else emit the second reply. Emit tokens of the
   chosen reply then one `Done` with the usage of both generations summed. The
   repeat guard and cancel keep working on both generations. With
   `second_look = 0` the path is today's.
6. `docs/slm/absent-eval.jsonl`: 20 held-out absent items (10 kludge, ~3-4 each for
   plyterm, ermine, tatami - read their docs at the paths in
   `~/.kludge/slm/tools/eval-agents-v3-tools.toml` read-only to be sure each
   feature really is absent), same line format as `chat-eval.jsonl` /
   `tools-eval.jsonl`, the reference saying it does not exist and naming the
   nearest thing. `sets` parses it (`--items`), and `the_shipped_slm_sets_parse`
   checks it, including the near-duplicate rule against the train guides and the
   question index.
7. Docs: `docs/guides/local-model.md` (one paragraph: what the second look is and
   the two fields), `crates/kludge-agents/CLAUDE.md` (the `local` kind section),
   `CHANGELOG.md` under `## [Unreleased]` only (no version bump).
8. Gate: `cargo test --workspace`, `cargo build -p kludge-core`, `cargo check -p
   kludge-core --no-default-features`, zero warnings dev + release (the CLAUDE.md
   count).

Report back: files changed, the label/constant used to find the excerpts, the
test names, the gate results (counts, warnings), and anything in the design you
could not do as written and why.
