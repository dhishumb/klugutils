# Local model, in-process, trained at home

## Goal

Move kludge's everyday, non-coding model work at work to a 3-4B model:
- commit messages and PR text;
- chat about using kludge;
- trivial unit tests.

The model runs **inside the kludge server** through a vendored, stripped-down
aalpaca, so no model server is started or kept running. It is trained **at
home** on the user's own products, then shipped once as a private GitHub
release. Coding stays on Copilot, which is also the fallback for every use.

## Design

The work splits into two places:

```
home (M1 Max, 64 GB):  dataset  ->  LoRA train (mlx-lm)  ->  fuse  ->  GGUF Q4_K_M
                        ->  eval in kludge (in-process)  ->  models-v2 release   (once, re-cut when retrained)
work (M4 Pro, 48 GB):  kludge fetch-models --llm   (once)
                        kludge uses the model in-process; loads on first use, unloads when idle
```

### Decisions

1. **The model runs in-process: `vendor/aalpaca-lite`, a copy, not a
   dependency.**
   - kludge has no cross-repo path dependencies (root CLAUDE.md), and this
     session never edits the aalpaca repo. So the needed parts of aalpaca are
     copied into kludge, the way `vendor/edtui` and `vendor/sqlite-vec` are.
   - The copy is taken from commit `6252f9b` with `git archive`. aalpaca's
     working tree has 27 uncommitted changes, and those are not copied.
     `vendor/aalpaca-lite/VENDORED.md` records the commit and every cut.
   - Kept: the GGUF reader, tensor, quant (Q4_K / Q5_K / Q6_K / Q8_0 /
     Q3_K), tokenizer, sampler (with the JSON / JSON-schema constraint), the
     portable kernels, the Metal kernels, and the llama engine:
     `config.rs`, `weights.rs`, `forward.rs`, `kv_cache.rs`, `metal.rs` (no
     `aalpaca_policy` references).
   - Dropped: policy, protocol, registry, the scheduler / spec-decode /
     `gpu_sched`, Vulkan, BERT, vision, whisper, server, CLI, TUI and catalog.
     A small new `Model` front replaces `backend.rs`, the one file tied to
     policy (14 references).
   - Licence: aalpaca is MIT (the user's own), and the licence file is kept.
   - API, all sync:
     - `Model::load(path, opts) -> Result<Model>`
     - `model.generate(&messages, &GenOpts, on_token) -> Result<String>`
     - `model.generate_json(&messages, schema, &GenOpts)`
     - `model.resident_bytes()`
     - `GenOpts { max_tokens, temperature, stop, think: false }`
   - The chat template comes from the GGUF's `tokenizer.chat_template`
     metadata, for llama 3 and qwen2 / qwen3. With qwen3, `think: false`
     inserts the empty `<think></think>` block, which is the model's own
     non-thinking switch. That fixes the 63 s / 2,700-token thinking run in
     the home test.

2. **A `local` agent kind with the LazyModel pattern.**
   - `kludge-agents/src/local.rs` implements the `local` kind (feature
     `bundled-llm`, default-on).
   - It reuses the `embeddings/lazy.rs` shape: the model loads on the first
     turn on its own thread, idles out after `[router.local]
     idle_unload_minutes` (default 15), and `is_resident()` is cheap.
   - So at work nothing is "kept running": the kludge server already runs
     (the CLI auto-starts it), and the model takes memory only from the
     first draft until 15 minutes after the last.
   - Generation runs on that thread, never under the chat lock, and tokens
     stream back over a channel.
   - One model at a time, with turns queued in order. Two sessions drafting
     at once share it.
   - `kludge server status` reports `llm: <model> resident, 2.4 GB` or `not
     loaded`.

3. **Size: a 3-4B model, Q4_K_M, about 2.0-2.5 GB, or an 8B if it passes the latency bar.** The home test on
   2026-11-02, vanilla, on one commit (`bae9085`):

   | Model | Result | Time |
   |---|---|---|
   | Llama 3.2 1B | wrong subject, no body | |
   | Llama 3.2 3B | a right subject and a mostly right body | 1.4 s |
   | Qwen3 4B | the most accurate, but only after a long thinking pass | |

   - Candidates: Llama-3.2-3B-Instruct, Qwen3-4B-Instruct-2507 (the
     non-thinking build; ollama's `qwen3:4b` kept reasoning even with an
     empty think block) and
     Qwen2.5-Coder-3B-Instruct, plus one 8B stretch candidate, Llama-3.1-8B
     (Q4_K_M, about 4.9 GB). The work Mac is an M4 Pro with 48 GB, so
     memory isn't the limit for an 8B, and the bake-off's latency bar
     decides.
   - The chip doesn't matter to the file. A GGUF is plain data; training on
     the home M1 Max and running on the M4 Pro is the same file on the same
     Metal API.
   - Speed does differ. Generating text is limited by memory bandwidth, and
     the M4 Pro has about 273 GB/s against the M1 Max's 400 GB/s. So expect
     generation at work to be up to about a third slower than at home.
     Prompt reading is compute-bound and roughly even. Home numbers are
     therefore **not** a conservative bound; the user re-measures at work
     (`slm bench`). This is a personal tool in a private repo, so
     the Llama and Qwen-research licences are fine. Each LICENSE ships in the
     tarball.
   - **The pick, pending the bake-off: Qwen3-4B-Instruct-2507** (non-thinking,
     2.5 GB). It understood the diff best at home. Its slower speed matters
     less once only small diffs reach it (decision 9): a 300-line diff is a
     prompt of about 1,500-2,500 tokens, not 2,900 plus.
   - **Fallback pick: Llama-3.2-3B-Instruct** (2.0 GB, about twice as fast).
     It ships instead if the 4B misses the latency bars at work, or isn't
     clearly better in the eval's 1-150 and 151-300 buckets.
   - The bake-off decides (Measurement), run in-process through the new
     agent so it measures the runtime that ships.
   - GitHub's per-file limit is 2 GiB. A larger tarball is split into
     `.part1` / `.part2` with one `.sha256` for the whole; `fetch-models`
     joins them.

4. **Training happens at home on the user's own products. No training at
   work.**
   - **Commits:** kludge 457, pluck 88, ermine (in `~/source/rust/qute`) 49,
     about 594 in all. pyterm wasn't found under `~`; add it with
     `--repo <path>`.
   - 555 of the 594 commits carry `Co-Authored-By: Claude`. The model
     therefore learns the commit style the user has been accepting, which is
     effectively distillation of that quality bar. That's the intent.
   - **Chat about kludge, written once at home by a Claude session:** about
     400 items in the chat's real RAG shape. Each item has a question; the
     chunks kludge's retrieval actually returns for it (taken by running the
     retrieval, not written by hand); and an answer that cites them. About
     15% of the items are "not in the context" cases.
   - Sources: the four products' CLAUDE.md files, `docs/guides/`, and the
     help / Here tables.
   - This teaches the format and the vocabulary. The facts still come from
     RAG at run time, so a release that changes keys doesn't need a retrain.
   - **Trivial unit tests, written by the same session:** about 200 small
     functions with their test, mostly Python / pytest and JavaScript / jest
     (the work languages), plus some Rust.
   - **PR text:** these repos have few PRs. It rides on the commit training
     (same diff-reading skill), and the PR-description prompt is held to the
     same exact text as the tab's.
   - **The prompt is the tab's prompt.** `COMMIT_SYSTEM_PROMPT`, the commit
     user prompt and the PR prompts move into a public
     `kludge_tab_git::draft_prompt`. The Git tab and `slm dataset` both call
     it (golden-tested), so training sees byte-identical prompts.

5. **The home pipeline is a script, not kludge code:
   `scripts/slm/build-model.sh`.**
   - Order: `mlx_lm.lora` (on the bf16 base: 64 GB is plenty, and it's better
     than training on a 4-bit base), then `mlx_lm.fuse --de-quantize`, then
     llama.cpp `convert_hf_to_gguf.py`, then `llama-quantize Q4_K_M`, then a
     sha256, then the tarball, split when over 1.9 GiB.
   - Tools, at home only: `pip install mlx-lm`, `brew install llama.cpp`, and
     llama.cpp's `convert_hf_to_gguf.py` (its `gguf` / `transformers`
     requirements).
   - The script prints each command before it runs it and stops at the
     first failure. `--iters`, `--base`, `--data` and `--out` are flags.
   - The release is `gh release create models-v2` on `dhishumb/kludge`. The
     user gives the yes, as with `models-v1`.

6. **Fetching at work: `kludge fetch-models --llm`.**
   - It uses the same download path as the embedder: `[network]` proxy / CA
     / headers, and the sha256 check.
   - New: multi-part assets, joined and then checked.
   - The result lands in `~/.kludge/models/llm/<model>/model.gguf`.
     `[router.local]` names it: `model`, `release_tag` (`models-v2`),
     `release_asset` (a list), `sha256`, `idle_unload_minutes`, `max_tokens`
     (512), `ctx` (8192), `threads`.

7. **Routing, with Copilot behind everything.**
   - `Config::agents_with_role` returns the holders in config order, and the
     Git tab's drafts try each one before the ollama rescue: `commit` /
     `pr_comment` = `[local, copilot]`.
   - Chat uses `router.mode = "embeddings"` (the bundled embedder works at
     work) with descriptions:
     - `local`: "how to use kludge, keys and commands, commit and PR text,
       small unit tests for a given function";
     - `copilot`: "write, refactor, debug or review code".
     - `router.fallback = "copilot"`; `local.timeout_ms` re-routes a slow
       turn.
   - **The cheapest Copilot model for what local hands off.** The Copilot
     CLI (1.0.98) takes `--acp` with `--model <m>` and `--reasoning-effort
     <level>`. So a second agent is config only:
     `copilot-cheap` (`kind = "acp"`, `command = ["copilot", "--acp",
     "--model", "<cheapest>", "--reasoning-effort", "low"]`).
     - Its description is left empty, so the chat router never picks it.
       It's reached only through roles.
     - Roles: `commit` / `pr_comment` = `[local, copilot-cheap, copilot]`.
       Small diffs go local, big ones to the cheap model, and the premium
       model is only the last resort when both fail.
     - Coding chat stays on `copilot` (premium, or `auto`).
     - Which model is cheapest is the work account's call. The CLI's
       `/model` list shows each model's premium-request multiplier, and the
       org may allow only some. The guide says to pick a 0x / lowest
       multiplier model there, and not to hard-code one.
     - `slm eval --agent local --agent copilot-cheap --agent copilot` on the
       over-300-line bucket shows whether the cheap model is good enough for
       big diffs.
   - All of this is config, shown in the guide. No router code changes.
   - A missing model file means one notice, `local: no model (kludge
     fetch-models --llm)`, and Copilot answers.

8. **Eval: `kludge slm eval --set commits|chat|tests --agent <name>...`, a
   blind 1-3 human rating.** No metric judges a commit message, and the call
   is the user's.
   - Answers come through the real paths: drafts through
     `draft_prompt::draft_once`, chat and tests through the chat's own turn
     assembly, run headless.
   - The display has labels `A` / `B` / `C`, never agent names, and the
     results go to `~/.kludge/slm/evals/`.
   - The `commits` set can be any repo: `--repo <path> --n 30` takes the
     newest 30 commits.
   - At work, those are commits the model never saw. That is the honest test
     of whether training on home repos carries over to work code.

9. **Routing by size: small changes go local, big ones go to Copilot.** One
   local model, not two. A second model would mean a second download, a
   second training run and another 2 GB resident, and a model switch costs
   a load. All that to save about a second on tiny diffs.
   - Before a commit / PR draft, the Git tab counts the staged diff's
     changed lines (`--numstat`, insertions plus deletions) and its files.
     Lockfiles (`Cargo.lock`, `*.lock`, `package-lock.json`, `yarn.lock`)
     and binary files are left out of the count, so a version bump doesn't
     look big.
   - **Repeated hunks are collapsed first.** Work commits can be one line
     changed across 30 files: a version, a renamed key, an import path. Hunks
     whose `+` / `-` lines are identical across files become one hunk headed
     `same change in 30 files: a.py, b.py, ... (+27)`. The size is measured
     on that collapsed diff, so the rule counts the *distinct* change, not
     the file count.
     - The collapse is part of the local budget in `commit_user_prompt`,
       golden-tested. The dataset uses it too, so training sees the same
       shape.
     - Copilot's prompt is unchanged.
   - If the next role holder is a `local`-kind agent and the collapsed change
     exceeds `[router.local] max_changed_lines` (default 300) or its prompt
     exceeds `max_prompt_tokens` (default 2500, estimated as characters / 4),
     that holder is skipped for this draft and the walk moves on to Copilot.
   - There is no file-count limit. 30 files of the same one-line change is a
     small, local job.
   - The draft's status line says why: `drafting via copilot (412 distinct
     lines > 300 for local)`.
   - Small diffs mean short prompts, which is exactly where the local model
     is fast (Measurement) and accurate. Big, cross-cutting changes, where a
     small model both slows down and loses the thread, go to Copilot.
   - The home repos: 56% of 596 commits are 300 changed lines or fewer
     (median 206, p90 2,971; lockfiles excluded; counted before any
     collapse).
   - The dataset keeps only commits within the limits, so the model trains
     on the sizes it will be sent. That leaves about 336 commits from home,
     more once collapsing shrinks the repetitive ones.
   - `slm eval` reports every agent's ratings per size bucket (1-50, 51-150,
     151-300, over 300 lines). The defaults get re-set from that: the local
     limit is the largest bucket where `local` stays within 10 points of
     Copilot.

10. **Out of scope:** training at work, training on code chunks or notes,
   Vulkan, speculative decoding, the aalpaca scheduler, `mlx_lm.server` or any
   other long-running model server (dropped from the earlier plan: the user
   can't keep one running at work).

Versions: phase A, the runtime / agent / fetch / routing / eval, is a minor
(5.20.0). Phase B, the home scripts, is a patch (5.20.1) or folded into A.
The protocol is unchanged.

## Files

**Phase A (kludge code):**
- `vendor/aalpaca-lite/` (new): `Cargo.toml`, `LICENSE`, `VENDORED.md`,
  `src/{lib.rs, model.rs, gguf/, tensor/, quant/, tokenize/, sample/,
  llama/{config,weights,forward,kv_cache,metal}.rs, kernels/{portable,metal}/}`
  (exact layout the builder's choice; one crate, or a few).
- Root `Cargo.toml`: workspace member; no `[patch]`.
- `crates/kludge-agents/Cargo.toml`: feature `bundled-llm`, optional dep
  `aalpaca-lite`.
- `crates/kludge-agents/src/local.rs` (new), `src/local/lazy.rs` (or a
  generalised `embeddings/lazy.rs`), `src/lib.rs` (register under the
  feature).
- `crates/kludge-agents/CLAUDE.md`.
- `crates/kludge-core/Cargo.toml`: `bundled-llm` in `default`.
- `crates/kludge-core/src/server/mod.rs`: status residency.
- `crates/kludge-config/src/lib.rs`: `LocalLlmConfig` (`[router.local]`),
  `DEFAULT_TOML` block, `Config::agents_with_role`.
- `crates/kludge-core/src/fetch_models.rs`: `--llm`, multi-part, a generic
  presence check.
- `crates/kludge-tab-git/src/draft_prompt.rs` (new), `lib.rs`,
  `pr_draft.rs`: the moved prompts, the role walk, `draft_once`.
- `crates/kludge-tab-git/CLAUDE.md`.
- `crates/kludge-core/src/slm_cmd.rs` plus `slm_cmd/{dataset,eval,tests}.rs`
  (new); `main.rs`; `completions.rs`; `cli_out.rs` contract rows.
- `crates/kludge-core/CLAUDE.md`; root `CLAUDE.md` (a stack-table row for
  `aalpaca-lite`, a `kludge slm` row, the `fetch-models --llm` note).

**Phase B (home):**
- `scripts/slm/build-model.sh` (new), `scripts/slm/README.md`.
- `docs/slm/chat-train.jsonl`, `chat-eval.jsonl`, `tests-train.jsonl`,
  `tests-eval.jsonl` (new; written by a session at home).
- `docs/guides/local-model.md` (new): the user's walkthrough, home and work.

## Tests that must pass

None opens a window, waits on the clock, runs python, downloads a model or
touches `~/.kludge` or the user's server. Model tests use a **tiny GGUF
fixture** that the test builds itself: 2 layers, a small vocab and random
weights, written by a test helper with the vendored GGUF code. Real models
are used only in `#[ignore]` measurement tests.

- **aalpaca-lite:**
  - `a_tiny_llama_generates_deterministically_at_temperature_zero`: the same
    tokens twice.
  - `the_forward_pass_matches_the_upstream_engine`: the vendored forward on
    the tiny fixture equals logits recorded from aalpaca `6252f9b`'s engine,
    within 1e-4. The recording is a checked-in fixture made once by the
    builder.
  - `json_schema_constraint_yields_valid_json`.
  - `qwen3_template_with_think_off_has_the_empty_think_block`, and
    `llama3_template_matches_its_reference`, each a string compare against
    the template's rendering.
  - `metal_and_portable_agree` (macOS only): logits within 1e-3 on the
    fixture.
- **kludge-agents `local`:**
  - `loads_on_first_turn_not_at_start`.
  - `idle_unload_is_driven_by_an_injected_clock`: no sleeps.
  - `two_queued_turns_run_in_order`.
  - `a_missing_model_file_is_one_notice_and_no_panic`.
  - `generation_never_runs_on_the_caller_thread`.
- **kludge-config:** `agents_with_role_keeps_config_order`;
  `router_local_defaults_parse_and_default_toml_round_trips`.
- **kludge-tab-git:**
  - `commit_user_prompt_matches_the_old_builder` and
    `pr_prompts_match_the_old_builders` (golden, captured before the move);
  - `a_failed_first_role_holder_falls_to_the_second`;
  - `identical_hunks_across_files_collapse_to_one`: 30 files with the same
    one-line change give one hunk listing the files, and the size is 2
    lines;
  - `different_hunks_never_collapse`;
  - `lockfiles_and_binaries_are_left_out_of_the_size`;
  - `a_large_distinct_change_skips_local_for_copilot`: the walk passes the
    `local` holder, and the status names the reason;
  - `a_large_change_with_only_local_holding_the_role_still_drafts_locally`:
    the limits only skip a holder when there is a next one;
  - `with_no_role_holder_the_ollama_rescue_still_runs`.
- **kludge-core:**
  - `fetch_llm_joins_parts_and_checks_the_sha`, with local files;
    `a_part_sha_mismatch_is_refused`.
  - `status_reports_llm_residency`.
  - `dataset_*`: own commits kept; merges / wip / short / root commits
    skipped and counted; trailers stripped from targets; secret paths
    (`.env*`, `*.pem`, `*.key`) dropped; oversized prompts skipped without
    re-truncating; holdout newest and disjoint; a deterministic split; files
    0600 / directory 0700; every line a three-message chat with
    `COMMIT_SYSTEM_PROMPT`.
  - `eval_labels_are_blind_and_ratings_tally`;
    `eval_commits_from_any_repo_takes_the_newest_n`.
  - `the_shipped_slm_sets_parse`.
  - `completions::tests::slm_completes_verbs_and_agent_names`.
- **Gate:** each step's exit status is checked on its own.
  - `cargo test --workspace --no-fail-fast`
  - `cargo build -p kludge-core`
  - `cargo check --no-default-features -p kludge-core`, which builds without
    `bundled-llm`.
  - dev and release `--all-targets` warning count 0.
  - `cargo check -p kludge-agents --tests --no-default-features --features bundled-llm`
    on its own.

## Measurement

All of it on this Mac first (an M1 Max). The user repeats the latency rows at
work on the M4 Pro. `#[ignore]` tests or a `kludge slm bench` verb print the
numbers.

**Runtime (phase A, before release):** for each candidate GGUF (Llama 3.2
3B, Qwen3 4B, Qwen2.5-Coder 3B, each Q4_K_M; the user's home ollama blobs or
downloads are fine for measuring):
- load time (cold file cache, then warm);
- prompt-eval tokens/s on a 3,000-token commit prompt;
- generation tokens/s;
- p50 / p95 commit-draft wall time over 20 commits;
- resident memory while loaded (an 8B must stay under 8 GB), and the
  server's RSS after idle unload (it
  must return within 50 MB of the never-loaded figure);
- Metal against the portable kernels.

**What dominates the time:** reading the prompt, not writing the answer. On
2026-11-02, warm, through ollama on this Mac, a 2,900-token commit prompt took:

| Model | Prompt reading | Generation | Total for a ~100-token message |
|---|---|---|---|
| Llama 3.2 3B | 3.5-4.4 s (635-790 tok/s) | 56-62 tok/s | about 5 s |
| Qwen3 4B | 5-8.7 s (330-575 tok/s) | 14-39 tok/s | about 9-16 s |

Both models were loaded at once, alongside aalpaca's server, so the spread
is partly contention. A short chat question (a few hundred tokens) is about
1-2 s.

**So the levers, all measured by `slm bench`:**
- **A prompt budget per agent.** `draft_prompt::commit_user_prompt(stat,
  diff, budget)` gets a budget parameter. The Git tab's 50 lines per file /
  800 total stays for Copilot; the `local` agent gets its own
  (`[router.local] commit_budget`). The dataset is built at the local budget,
  so training still sees exactly what the local model will be sent.
  - The sweep: 800 / 400 / 200 total lines, measuring time and the eval's
    2+3 share, and picking the smallest budget that loses under 5 points.
- **Prefix caching.** The system prompt's KV cache is kept between drafts.
- **Streaming.** The first words show after the prompt is read, so
  time-to-first-token is the figure the user feels.
- **Model size.** The 3B against the 4B against the 8B, on the same budget.

**Pass bars (on the M1 Max, and again at work):**
- a chat answer under 2 s p50;
- a commit draft's first token under 3 s p50 and the full draft under 6 s;
- the server's idle RSS unchanged until first use.

Copilot over ACP answers in 2-3 s on datacenter GPUs. 1.x s for a full
commit draft is out of reach locally at the current prompt size; the budget
sweep says how close a smaller prompt gets.

**Noise to hold constant:** nothing else using the GPU (quit ollama and
aalpaca's server during the runs), the same 20 commits, temperature 0, three
runs each with the median reported, and a note whether the machine is on
power.

**Quality, the bake-off (vanilla, at home):** `slm eval` on 20 held-back
kludge / pluck / ermine commits, the `chat` set and the `tests` set, for the
three candidates and Copilot.
- The model with the best combined share of 2s and 3s that also passes the
  latency bar is the one trained.
- A split result (one wins chat, another wins tests) goes to the user with
  both numbers.

**Quality after training (home):** the same sets and holdout as the
bake-off, comparing trained against vanilla against Copilot. Ship when the
trained model beats its vanilla on every set and is within 10 points of
Copilot on the share of 2s and 3s for commits and chat.

**At work (user, once):**
- `slm eval --set commits --repo <a work repo> --n 30 --agent local --agent copilot`.
  These are work commits the model never saw.
- The `commit` / `pr_comment` roles keep `local` first only if it is within
  10 points of Copilot there. Otherwise they go back to Copilot alone (one
  config line), and the in-process model still serves chat if chat passed.
- **Noise:** blind shuffled labels, rated in one sitting, Copilot's sampling
  noise allowed for by the 10-point margin.

## Builder brief

**Phase A.** You are adding an in-process LLM to kludge (Rust, Ratatui,
client / server). Read the root `CLAUDE.md` and the `CLAUDE.md` of every
crate you touch, and `docs/plans/local-model.md` (this plan) in full.

Rules:
- Work in your worktree; **do not commit**. The session commits.
- Zero compiler warnings in the crates you touch.
- Never run `cargo fmt --all`, `git stash`, `git checkout --`,
  `git restore` or `git reset --hard`.
- **Never modify `~/source/alpaca`.** Read it, and copy from commit
  `6252f9b` only: `git -C ~/source/alpaca archive 6252f9b <paths> | tar -x -C <dest>`.
  Its working tree has uncommitted changes that must not be copied.
- Tests: the rules in "Tests that must pass". Tiny self-built GGUF
  fixtures; no real model, python, downloads or clock waits; no
  `~/.kludge`.

1. **`vendor/aalpaca-lite`**, per Design section 1.
   - Start from the aalpaca crates gguf, tensor, quant, tokenize, sample,
     kernels-portable and kernels-metal, plus engine `llama/{config, weights,
     forward, kv_cache, metal}.rs`. Remove every `aalpaca_policy` /
     `protocol` / `registry` / tokio dependency. Write a small sync `Model`
     front in place of `backend.rs`, with the API in Design section 1.
   - Chat templates from GGUF metadata for llama 3 and qwen2 / qwen3, with
     `think: false` for qwen3.
   - `VENDORED.md`: the source commit, each file taken and its path there,
     each cut and why, and how to re-sync (diff against a newer aalpaca
     commit).
   - Record the upstream logits fixture once, by running aalpaca `6252f9b`'s
     own engine on the tiny GGUF. Build it in a temporary copy made with
     `git archive`, never in `~/source/alpaca`. Check in only the numbers.
2. **The `local` kind** (`kludge-agents`, feature `bundled-llm`), per Design
   section 2. Reuse or generalise `embeddings/lazy.rs`; inject the clock and
   the loader for tests. Add `[router.local]` to `kludge-config`, with
   `DEFAULT_TOML` comments, and the server-status line.
3. **`kludge fetch-models --llm`**, per Design section 6.
4. **`draft_prompt` and the role walk**, per Design sections 4 and 7.
   Golden-test every prompt **before** moving it.
5. **`kludge slm dataset` / `slm eval` / `slm bench`**, per Design sections
   4 and 8 and the Measurement section.
   - `dataset` takes `--repo` (repeatable) and `--all`, `--since`,
     `--author`, `--holdout`, `--max-chars` (default 12000) and `--seed`, and
     writes `~/.kludge/slm/data/<stamp>/{train,valid,eval}.jsonl` plus
     `manifest.json`.
   - `eval` takes `--set commits|chat|tests`, `--agent` (repeatable),
     `--repo`, `--n`, `--no-rate` and `--seed`. Ratings come from an injected
     reader.
   - For the chat / tests sets, call the chat's real turn assembly headless.
     If it can't be called without a behaviour change, stop and report.
   - `bench --model <gguf> [--commits <repo> --n 20]` prints the
     Measurement runtime rows.
6. **Docs:** the crate CLAUDE.md files, the root CLAUDE.md (stack table,
   CLI table, the LazyModel rule naming the LLM too) and
   `docs/guides/local-model.md` (work part: fetch, config, routing, eval,
   rollback).

Run the gate in "Tests that must pass", each step's exit status separately.
Then run the Measurement section's runtime rows on this Mac, using the GGUFs
in `~/.ollama/models/blobs`: `llama3.2:3b` and `qwen3:4b` are there; find the
blobs with `ollama show --modelfile`. Ollama and aalpaca must be quit or idle
first.

Report:
- the gate's exit statuses and counts, and the warning counts;
- the runtime table (median of 3), with the Metal-vs-portable result;
- the idle-RSS check;
- what was vendored, and its line count;
- every file changed;
- anything not done as specified.

**Phase B** (mechanic plus a session at home, after A lands):
`scripts/slm/build-model.sh` per Design section 5; the `docs/slm/*.jsonl`
sets per Design section 4 (the chat items' context from kludge's real
retrieval); the bake-off; the training run; the trained-model eval; and the
release, on the user's yes.
