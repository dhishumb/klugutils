# An accurate local help chat

## Goal

The owner wants the local help chat to be accurate above all. 6.3's blind
rating (2026-11-04): chat 42% (v2) / 50% (vanilla) rated 2 or 3 against an
80% bar. The cause is retrieval, not the model: of the 34 answerable eval
questions, the section holding the answer reached the model for 14; 8 got
no excerpt at all (the relevance floor judged "go to definition", "comment
out a bunch of lines", "make the database file smaller" generic), and 12
got neighbouring sections ("fire off a request" missed `http.md#Sending`,
"stage just one hunk" missed `git.md#Review view`). v2 then said "the
excerpts don't cover that", as trained. Fix retrieval first, measured;
then show the sources with every answer; then retrain on what retrieval
really returns.

## Design

1. **Measure recall before changing anything: `kludge slm recall`.**
   `slm recall --set dev|eval [--budget 700] [--json]` (+ hidden tuning
   flags `--vec-weight`, `--chunk-words`, `--floor`) builds the help index
   exactly as the server does (`[router.embeddings]` of the run's config),
   and for every sourced item reports: was any part of its source section
   in the packed excerpts (recall@budget), its best rank (MRR@20), how
   many items got no excerpt, and the misses with what came instead.
   `dev` = the sourced lines of `chat-train-guides.jsonl` plus 200 key
   items generated as `dataset --set chat` does (seeded); `eval` =
   `chat-eval.jsonl`'s kludge items, held out - tuning reads `dev` only,
   `eval` is reported, never tuned on. Why: every change below is a
   number before it is a release, and the work Mac embeds with the bundled
   BGE-small while home uses nomic through aalpaca - both are measured.

2. **The floor stops eating help questions.** A turn routed to a help
   agent is a help question; the floor exists only to keep excerpts out
   of "write unit tests for this" turns. New rule: no excerpts only when
   the turn carries a selection / file attachment AND the query has no
   word outside `GENERIC`; otherwise the best hits are packed. Target: 0
   kludge-kind eval items with no excerpt.

3. **Question index (doc2query).** Each corpus section gets user-style
   questions attached as extra retrieval text - lexical (BM25 over heading
   + text + its questions) and vector (each question embedded, the
   section scored by its best question or its text, whichever is higher).
   Sources: `docs/slm/help-queries.jsonl` (new, ~3 questions per section,
   written from the docs in users' words: "fire off", "kick off", "undo",
   "bunch of"), plus `chat-train-guides.jsonl`'s questions. Never the
   eval's (a near-duplicate of an eval question - token Jaccard >= 0.8 -
   is refused by the set check, as for the train guides). Shipped with
   `include_str!`; the corpus hash covers it, so the vector cache
   rebuilds by itself. Why: the misses are vocabulary mismatch, and
   questions in users' words are the cheapest bridge for a 3B model's
   retriever.

4. **Tune on dev with the real embedders.** `VEC_WEIGHT` (0.3, tuned only
   on the hash embedder), `CHUNK_WORDS` (180: ~3 sections fill 700
   tokens - smaller chunks fit more distinct sections), `MAX_EXCERPTS`,
   and the key-table chunk size (25 bindings) - swept with `slm recall`
   on dev for nomic and BGE-small; one setting chosen that is best or
   within 2 points of best on both. The budget stays 700 unless recall
   at 1,000 is >= 5 points better and the chat bar still holds (1.55 s
   measured at 1,000 at home; the work Mac reads prompts up to a third
   slower).

5. **Every local help answer names its sources.** After a retrieved
   help turn's answer, one transcript line: `sources: Git tab > Review
   view (docs/guides/git.md), ...` - the excerpt headings, best first, at
   most 3. The user can check a key against the guide; a wrong answer is
   visible as one. ASCII; a transcript line like the overflow notice.
   Copilot (full help) gets none.

6. **Retrain (v3) on real retrieval.** `dataset --set chat` builds each
   item's excerpts with the improved retrieval; injection of a missed
   source drops to what dev recall leaves (a miss stays a miss in about
   one item in ten and answers "not covered" - the eval's real rate),
   absent items unchanged. Train as v2 (fuse-best). Measure v2 vs v3 on
   the new retrieval: blind rating of the 40 chat items plus the 36
   tools items; commits must not regress (rated again, 30 items).

7. **Not now:** an 8B model for chat (draft bars missed at 7.8 s; chat-only
   use may fit - a later measurement); a reranker pass (latency).

## Files

- `crates/kludge-core/src/help_corpus.rs` (+ tests): the floor rule,
  question text per chunk (lexical and vector), the tunables as fields of
  one `RetrievalParams` (defaults = the chosen setting) so `slm recall`
  can sweep them.
- `crates/kludge-core/src/slm_cmd/recall.rs` (new), `slm_cmd.rs` (verb,
  usage), `sets.rs` (the queries set, its checks), `dataset_chat.rs`
  (excerpts from real retrieval, the injection rate).
- `crates/kludge-core/src/chat.rs`: the sources line.
- `docs/slm/help-queries.jsonl` (new data).
- `docs/guides/local-model.md`, `docs/guides/chat.md`,
  `crates/kludge-core/CLAUDE.md`, CHANGELOG.

## Tests that must pass

1. `recall_counts_hits_misses_and_empties`: a fixture corpus + items ->
   the exact recall, MRR and empty counts; `--json` shape.
2. `a_help_question_always_gets_excerpts`: "whats the key for go to
   definition", "how do i make the database file smaller" -> excerpts;
   "write unit tests for this" with a selection -> none.
3. `questions_lift_their_section`: a fixture where a query shares no word
   with a section's text but matches one of its questions -> that section
   ranks first, lexical-only and with vectors.
4. `the_queries_set_parses_and_never_near_duplicates_the_eval`: every
   line's source resolves; Jaccard >= 0.8 against any eval question
   refused (and a seeded bad line is refused naming both).
5. `the_corpus_hash_moves_with_the_queries`: changing a question changes
   the sha (the vector cache rebuilds).
6. `a_local_help_answer_ends_with_its_sources`: retrieved echo agent ->
   the sources line after the answer, at most 3, ASCII; a full-help agent
   gets none.
7. The 6.3 tests stay green (`help_corpus::tests`, `app_local_chat_tests`,
   `prompt_tests::copilot_prompt_is_unchanged`, `slm_cmd::tests`),
   updated only where the floor rule changes an expectation (named in
   the report).
8. Gate: workspace tests, plain `cargo build -p kludge-core`, slim check,
   zero warnings dev and release.

## Measurement

- `slm recall --set dev` and `--set eval` at 700 before (6.3.1) and after
  each step (floor; questions; tuning), for nomic (aalpaca) and
  BGE-small (bundled, `kludge fetch-models` at home into an isolated
  `KLUDGE_HOME` if not present). **Bars on eval (held out):** recall@700
  >= 85% on both embedders; 0 items with no excerpt.
- Chat timing (`slm bench --set chat`): first text p50 under 2 s, within
  0.15 s of 6.3's 1.08 s at 700 (the question text adds to the index, not
  the prompt).
- Index cost: build time, cached vector size, RSS (the 6.3 bar: +10 MB
  over no index).
- After v3: blind rating, chat >= 80% 2s + 3s (absent >= 80%), commits
  not below v2's 80%.
- Noise: as 6.3 (aalpaca's resident models named; nothing generating).

## Builder brief

Implement Design 1-5 of `docs/plans/help-accuracy.md` (6 - the v3
training - is a separate mechanic step after this lands). Work in your
worktree; don't commit.

- Order: build `slm recall` first and record the 6.3.1 baseline (dev and
  eval, nomic: the home config's `[router.embeddings]`; BGE-small: the
  bundled backend - if its files are missing, report it and measure nomic
  only), then the floor, then the questions (`docs/slm/help-queries.jsonl`
  is written by another agent and will be in your tree or handed to you;
  until then use `chat-train-guides.jsonl`'s questions only), then the
  sweep, then the sources line. Record the numbers after every step.
- Read first: root `CLAUDE.md`, `crates/kludge-core/CLAUDE.md` ("The
  chat's help corpus", "The local model"), `docs/plans/local-chat.md`,
  `docs/plans/help-other-tools.md` (landing just before you: the corpus
  gains other tools' docs - keep that working).
- Constraints: no new crate; nothing blocking under the chat lock or on
  the session thread; with no `help`-role retrieved agent, nothing
  changes; Copilot's full-help prompt byte-identical; tests never wait on
  the clock, never touch `~/.kludge`, `~/source` or the network (fixture
  corpora, the hash / counting embedders); measurement runs are not tests
  (run them with the real config, report the numbers); ASCII literals.
- Gate: `cargo test --workspace`, `cargo build -p kludge-core`, `cargo
  check -p kludge-core --no-default-features`, zero warnings dev and
  release (the CLAUDE.md count). Never `cargo fmt --all`; never `git
  stash` / `checkout --` / `restore` / `reset --hard`.
- Docs: guides, `crates/kludge-core/CLAUDE.md`, CHANGELOG `[Unreleased]`.
  No version bump.
- Report: the recall table (dev / eval x nomic / BGE-small x each step),
  the chosen parameters and why, timing and index cost, each test and
  result, gate counts, anything unverified.
