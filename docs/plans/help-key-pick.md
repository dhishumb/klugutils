# Help key pick: the local model chooses the key from a closed list

## Goal

Three LoRA variants (v3, v4, v5) all land near 60% correct on kludge help;
with the answering section packed, 13-14 of 49 answers still name the wrong
key. Move the key choice out of free generation: the model picks the key
from the keys the packed excerpts hold, under the JSON-schema sampler, and
the answer is written around the pick. Target: help correct >= 75% (from
61%) with invented <= 2% and absent "says no" >= 85%, p50 latency at most
+3 s.

## Design

1. **Candidates come from the excerpts, not the model.** Every key line of
   the packed excerpts (`` - `zR / zM` - Open all / close all folds `` in
   the key reference, `` | `key` | what | `` rows in the guides) becomes a
   candidate `{key, what, section}`; the key is the backticked span as
   written. Duplicates (same key and same what) collapse; at most 48
   candidates, in packing order (best section first). Reason: the answer
   can only be right if its key is in the excerpts, and a closed list
   removes the invented-key and near-miss-key failures.
2. **The pick is a constrained generation.** A short second prompt: the
   question, then the candidates numbered as `k. `key` - what (section)`,
   then "Which one answers the question? none if no line does."; the
   output schema is `{"type":"object","properties":{"pick":{"enum":[
   "1".."N","none"]}},"required":["pick"]}` through aalpaca-lite's
   `generate_json` (temperature 0). Numbers, not key texts, so two rows
   with the same key and different scopes stay apart and the enum stays
   short. Reason: a few output tokens (~0.5-1 s on Metal), no free text.
3. **The answer is written around the pick.** The normal help turn runs
   with one extra line ahead of the excerpts: "The answer is `<key>` -
   <what> (<section>). Say how to use it." After generation, if the
   answer's backticks do not include the picked key, the answer is
   replaced by the template `In <section>, press `<key>`: <what>.`
   followed by the turn's `sources:` line as today. Reason: keeps the
   phrasing natural when the model complies and guarantees the key when
   it does not.
4. **`none` falls through to today's turn** (first generation, second
   look, guard) untouched, so absent-feature refusals keep their path.
   A pick on a turn with no candidates (no key lines packed) is skipped
   the same way.
5. **Per agent, off by default until measured:** `[[agents]] key_pick =
   true` (`bool`, serde default false, read only by `kind = "local"`).
   The measurement decides whether 7.6 turns it on by default for local
   agents.
6. **Observable:** the server log line `llm: key pick <n>/<N>` or `llm:
   key pick none`; `slm eval` records the pick (`pick: {n, key} | null`)
   in each answer's JSON so misses can be split into "wrong pick" and
   "right pick, lost in writing".

## Files

- `crates/kludge-agents/src/local.rs` - candidates, the pick turn, the
  answer steering and fallback, the log line; tests.
- `crates/kludge-agents/src/local/` or the `LocalLlm` worker - a JSON
  constrained submit over `aalpaca_lite::Model::generate_json`.
- `crates/kludge-config/src/lib.rs` - `AgentConfig::key_pick`, its
  default, the `DEFAULT_TOML` comment, the config test.
- `crates/kludge-core/src/slm_cmd/eval_chat.rs` - record the pick.
- `crates/kludge-config/CLAUDE.md`, `crates/kludge-agents/CLAUDE.md`,
  `docs/guides/local-model.md`, `CHANGELOG.md` (Unreleased).

## Tests that must pass

- `key_candidates_from_reference_and_guide_rows` - both line shapes,
  dedupe, the 48 cap, packing order.
- `the_pick_schema_lists_every_candidate_and_none`.
- `a_pick_steers_the_answer` (fake generator: the picked key appears).
- `an_answer_missing_the_pick_gets_the_template`.
- `a_none_pick_runs_todays_turn` and `no_candidates_skips_the_pick`
  (events identical to `key_pick = false`).
- `key_pick_off_is_unchanged` - every existing local.rs help test passes
  untouched with the default.
- `key_pick_defaults_off_and_parses` (kludge-config).
- The workspace gate: `cargo test --workspace`, `cargo build -p
  kludge-core`, `cargo check -p kludge-core --no-default-features`, zero
  warnings dev and release.

## Measurement

`kludge slm eval --set chat`, `--set tools` and `--set absent` with two
agents in the scratch eval config, both `kind = "local"` on
`llama3.2-3b-v3`, same second-look settings, one with `key_pick = true`;
BGE embedder, isolated store and runtime dir, nothing else using the GPU
(no other eval or training running, aalpaca idle). Report correct /
wrong_key / invented / refused per set, absent says-no, p50 / p90 turn
time, and the split of misses into wrong pick / no candidate / pick lost.
Ship (7.6.0, default on for local agents) only if kludge help correct
rises by >= 10 points, invented <= 2%, absent says-no >= 85%, tools does
not drop, p50 rises <= 3 s.
