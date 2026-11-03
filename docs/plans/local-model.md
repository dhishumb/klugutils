# Local model for the non-coding work

## Goal

Move the everyday, non-coding model work to a small free model running on the
work M3:
- commit messages and PR descriptions / comments, trained on the user's own
  history;
- chat about using kludge;
- trivial unit tests.

Coding stays on Copilot. Each use moves to the local model only when a blind
eval says it is good enough there. Copilot stays behind it as the fallback.

## Design

The work flow runs in five stages. The session builds the kludge parts in
v5.19.0. The user does the model and release steps by hand.

```
home:  pick model -> tarball -> models-v2 release        (user, once)
work:  kludge slm fetch                                  (downloads the tarball)
       kludge slm dataset   --all                        (git history -> jsonl)
       kludge slm train                                  (mlx_lm.lora, LoRA adapter)
       kludge slm serve                                  (mlx_lm.server, OpenAI API)
       kludge slm eval --set commits|prs|chat|tests \
                       --agent local --agent copilot     (blind 1-3 ratings)
       move each use whose set local wins (roles / routes in config)
```

### Decisions

1. **The model is Qwen2.5-Coder-1.5B-Instruct, 4-bit MLX build (about 0.9 GB).**
   - It is Apache 2.0, so it can sit in a release asset with its LICENSE and
     no extra terms. Llama 3.2's licence needs "Built with Llama" plus the
     acceptable-use policy shipped alongside it.
   - It is trained on code and diffs. A home test of the vanilla Llama 3.2 1B
     (2026-10-30) drafted a wrong, chatty message for `bae9085`. A coder model
     also suits the trivial unit tests, and the instruct tuning covers chat.
   - At 4-bit it fits under 1 GB, and LoRA trains on a 4-bit base (QLoRA).
   - Before the tarball is cut, a home bake-off compares it with
     Qwen2.5-1.5B-Instruct (the general model, better at chat) and Llama 3.2
     1B, across all four eval sets (see Measurement). The winner ships, and
     the release-asset name names it.

2. **The model ships as MLX safetensors, not GGUF.**
   - mlx-lm trains on a Hugging Face-format directory (`config.json`,
     `model.safetensors`, tokenizer files).
   - Going to GGUF would need fuse, `--de-quantize`, llama.cpp's
     `convert_hf_to_gguf.py` and `llama-quantize`. That is four tools at work
     for no gain, since serving stays in MLX (decision 4).
   - GGUF and in-process aalpaca stay a later, separate step; see
     `project_local_slm` memory.

3. **The release is `models-v2` on `dhishumb/kludge`, the same mechanism as
   `models-v1`.**
   - Asset: `kludge-slm-<model>-4bit.tar.gz` plus `.sha256`. The tarball holds
     the model directory at its root, plus a `SOURCE` file with the Hugging Face
     repo, revision hash and licence.
   - `kludge slm fetch` reuses `fetch_models::download_and_extract`, so it gets
     `[network]` proxy / CA / headers (what works at work today) and the
     sha256 check.
   - The user creates the release (`gh release create`); the session does it
     only on an explicit yes.
   - The user confirms that bringing model weights into work this way is
     allowed.

4. **Serving: `mlx_lm.server` plus a new built-in `openai` agent kind.**
   - `mlx_lm.server --model <dir> --adapter-path <adapters> --port 8765`
     speaks OpenAI `/v1/chat/completions` (streaming).
   - It applies the adapter at load time, so trying a new training run means
     restarting the server, with no fuse step and no new big file.
   - kludge has no OpenAI chat kind today, only `echo` / `acp` / `ollama` and
     the default-off `azure-oauth` addon. The new kind is
     `kludge-agents/src/openai.rs`:
     - Config: `endpoint` and `model` (the existing `AgentConfig` fields) and an
       optional `api_key_env`, naming an environment variable. A secret never
       goes in config.
     - Registered in `AgentRegistry::with_builtins`.
     - The Git tab's drafts reach it through the existing "other kinds"
       one-shot path in `try_primary_agent`. It is useful beyond mlx too: LM
       Studio, vLLM, any OpenAI-compatible server.

5. **Fallback by role order.** Today a failed primary falls to a hardcoded
   ollama, which doesn't exist at work.
   - `Config::agents_with_role(role)` returns every holder, in config order.
   - `run_body_draft` tries each in turn and only then the ollama rescue.
   - At work, `local` is listed first and `copilot` second for `commit` /
     `pr_comment`, so a stopped `slm serve` costs nothing.
   - Until the eval says otherwise, only `copilot` holds the roles.

6. **Train on exactly what kludge sends.**
   - `COMMIT_SYSTEM_PROMPT` and the user-prompt text move out of
     `build_commit_prompt` into a pure, public
     `kludge_tab_git::draft_prompt::commit_user_prompt(stat, diff) -> String`
     (it includes the per-file truncation).
   - `build_commit_prompt` and `slm dataset` both call it. A mismatch between
     the training prompts and what the tab sends is the commonest way a
     fine-tune quietly fails.

7. **Dataset rules (`kludge slm dataset`).** Per commit,
   `git diff <c>^ <c> --stat` and the diff go through `commit_user_prompt`;
   the target is the commit message.
   - **Skipped:** merges; other authors (`git config user.email`; overridable
     with `--author`); subjects starting `wip` / `fixup!` / `squash!` / `Merge`;
     messages under 10 characters; root commits; and prompts over
     `--max-chars` (default 12000, about 3k tokens). An oversized prompt is
     skipped, never re-truncated, so the format matches serving. The skips are
     counted.
   - **Trailers** (`Co-Authored-By:`, `Signed-off-by:`, `Change-Id:`) are
     stripped from targets, so the model never learns to invent them.
   - **Secret-looking paths** (`.env*`, `*.pem`, `*.key`, `id_rsa*`,
     `*.p12`) are removed from the diff before the prompt is built.
   - **Holdout:** the newest `--holdout` (default 30) kept commits across
     repos go to `eval.jsonl` and are never trained on. The rest split 90/10
     into `train.jsonl` / `valid.jsonl` with a fixed seed.
     `manifest.json` records counts, repos, skips by reason and the holdout
     commit hashes.
   - **Line format** (mlx-lm chat):
     `{"messages":[{"role":"system",...},{"role":"user",...},{"role":"assistant",...}]}`.
     `eval.jsonl` adds `"commit"` and `"repo"`.
   - **Location:** `~/.kludge/slm/data/<stamp>/`, directory 0700 and files
     0600. Diffs are company code. The command never sends anything anywhere.
   - **Repos:** `--repo <root>` (repeatable), or `--all` for `[git] repos`;
     `--since <date>` limits the history.

8. **`slm train` / `slm serve` are thin wrappers.** Each builds an argv and
   runs it in the foreground with the user's terminal.
   - Train:
     `python3 -m mlx_lm lora --model <fetched dir> --train --data <latest dataset> --adapter-path ~/.kludge/slm/adapters/<stamp> --iters 600 --batch-size 4 --max-seq-length 4096 --mask-prompt`
     (`--mask-prompt` trains on the answer only). It honours `--iters` and
     `--data`.
   - Serve:
     `python3 -m mlx_lm server --model <dir> [--adapter-path <latest or --adapter>] --port 8765`.
     `--base` serves with no adapter, for the vanilla baseline.
   - A missing mlx-lm (`python3 -c "import mlx_lm"` fails) gives
     `mlx-lm not installed (pip install mlx-lm)` and exit 1.
   - Both print the full command first, so the user can rerun or tweak it by
     hand.
   - Flags are as of mlx-lm 0.2x. If one is refused on the first work run, the
     wrapper's printed command shows exactly which, and the fix is one string.

9. **`slm eval --set commits|prs|chat|tests` is a blind human rating.** No metric scores a commit message
   well, and the decision is the user's taste.
   - The sets:
     - `commits` / `prs`: the held-back items from `slm dataset`.
     - `chat`: about 25 fixed kludge questions, shipped in the repo as
       `docs/slm/chat-eval.jsonl` (question plus reference answer, written
       from `CLAUDE.md` and the key tables; kludge's questions are the same
       at home and at work).
     - `tests`: about 10 small Python / JavaScript functions, in
       `docs/slm/tests-eval.jsonl` (function plus a reference test).
   - Every `--agent <name>` answers each item through the same path real use
     takes:
     - Draft sets go through a public `draft_once(cfg, system, prompt)`
       extracted from `try_primary_agent`, collecting the text.
     - Chat and tests sets go through the chat's own turn assembly (system
       prompt plus the key-reference RAG) for the question. If that can't be
       run headless, the builder stops and reports. A parallel prompt is
       never invented, since it would rate a path real use never takes.
   - The terminal shows the input (diff stat, question or function), the
     reference (the real message, answer or test) and the answers shuffled
     under labels `A` / `B` / `C`, never agent names.
   - The user rates each draft: `3` would commit as-is, `2` needs small
     edits, `1` unusable.
   - Results go to `~/.kludge/slm/evals/<stamp>.json`: per item the drafts,
     the label-to-agent map, ratings and latency.
   - The summary per agent: mean rating, the share of 3s, the share of 2s
     and 3s, and p50 latency.
   - `--no-rate` writes the drafts only. `--n` limits the item count.
   - Temperature 0 for the `openai` / `ollama` kinds during eval.

10. **Config: `[slm]`** — `model` (directory name), `release_tag`
    (`models-v2`), `release_asset`, `sha256`, `port` (8765), `dir`
    (default `~/.kludge/slm`). The defaults ship in `DEFAULT_TOML` with
    comments.
    - No agent is added by default. The guide shows the `[[agents]]` block for
      `local` (`kind = "openai"`, `endpoint = "http://127.0.0.1:8765/v1"`,
      `model = "default"`).

11. **Each use is handled differently.** Training only helps where the
    user's own past output exists and the style matters.

    | Use | Training | Data | How it reaches the local model |
    |---|---|---|---|
    | Commit messages | yes | git history (decision 7) | `commit` role |
    | PR descriptions / comments | yes, same adapter | `gh`: PRs the user wrote and review comments they left (decision 12) | `pr_comment` role |
    | Chat about kludge (keys, commands, "how do I...") | **no**: the answer is in kludge's own reference, which the chat already sends as RAG; the 2026-10-30 test answered from context correctly, including "not in the context" | none | chat router (decision 13) |
    | Trivial unit tests | **no**: no clean pairs exist, and a coder model does these vanilla | none | chat router |
    | Real coding | never | none | stays on Copilot |

    One adapter trains on commits and PRs together. The tasks are told apart
    by their prompts (different system prompts), which is how the Git tab
    already calls them.

12. **The PR dataset: `slm dataset --prs`**, added to the same run.
    - **PR descriptions:** for each repo with a GitHub remote, `gh pr list
      --author @me --state merged --limit <n> --json number,title,body`.
      The prompt is built from `gh pr diff <n>` exactly as the Git tab's PR
      description draft builds it (`pr_draft.rs`; factor its prompt text into
      `draft_prompt` like the commit one). The target is title plus body.
    - **Review comments:** the user's own submitted reviews with a body
      (`gh api repos/{o}/{r}/pulls/{n}/reviews`). The prompt is the tab's
      `build_pr_comment_prompt` text; the target is the review body.
    - The same skip rules apply (template-only bodies, under 20 characters,
      oversized prompts, secret paths), with the same trailer strip and the
      same holdout: the newest 15 PR items go to `eval-prs.jsonl`.
    - Without `gh`, or unauthenticated, it is one stderr line and the commit
      part still runs.

13. **Chat routing is config only; no code.** kludge's router already has
    `router.mode = "embeddings"`: it picks the agent whose `description`
    best fits the prompt, using the bundled embedder that works at work.
    Per-agent `timeout_ms` re-routes a slow turn to `router.fallback`. The
    guide shows:
    - `local`: description "how to use kludge, keys and commands, git commit
      and PR text, small unit tests for a given function";
    - `copilot`: description "write, refactor, debug or review code";
    - `router.fallback = "copilot"`, and `local.timeout_ms = 20000`.

    Kludge-functionality chat uses the chat's existing RAG over its key
    reference, unchanged. If routing misjudges, the guide's `[routes]` rules
    (`contains:`, `tab:`) pin it; the chat already names the agent that
    answered.

14. **Out of scope:** in-process inference (`aalpaca-lite`), GGUF export,
    training for chat or tests, training on notes or code chunks, any change
    to the chat router itself.

Version: minor, **5.19.0**. Protocol unchanged.

## Files

- `crates/kludge-agents/src/openai.rs` (new): `OpenAiFactory` / agent,
  streaming SSE `/chat/completions`, `api_key_env`.
- `crates/kludge-agents/src/lib.rs`: register `OpenAiFactory`; module.
- `crates/kludge-agents/CLAUDE.md`: the `openai` kind.
- `crates/kludge-config/src/lib.rs`:
  - `AgentConfig.api_key_env: Option<String>` and `temperature: Option<f32>`
    (serde default);
  - `Config::agents_with_role`;
  - the `[slm]` section, `SlmConfig`, its `DEFAULT_TOML` block;
  - doc comments on `endpoint` / `model` widened to "ollama / openai".
- `crates/kludge-tab-git/src/draft_prompt.rs` (new): `COMMIT_SYSTEM_PROMPT`,
  `commit_user_prompt`, `truncate_diff_per_file` (moved), `draft_once`
  (extracted).
- `crates/kludge-tab-git/src/lib.rs`: `build_commit_prompt` calls
  `commit_user_prompt`; `run_body_draft` walks `agents_with_role`; uses moved
  items; the PR-comment prompt text moves to `draft_prompt`.
- `crates/kludge-tab-git/src/pr_draft.rs`: the PR-description prompt text
  moves to `draft_prompt` (golden-tested like the commit one).
- `crates/kludge-core/src/chat.rs` (or wherever the turn's agent prompt is
  assembled): a headless entry point for `slm eval --set chat|tests`, only if
  one can be exposed without changing behaviour.
- `docs/slm/chat-eval.jsonl`, `docs/slm/tests-eval.jsonl` (new): the fixed
  eval sets.
- `crates/kludge-tab-git/CLAUDE.md`: the fallback order.
- `crates/kludge-core/src/slm_cmd.rs` (new) and `slm_cmd/` (`dataset.rs`,
  `prs.rs` for the `gh` part, `eval.rs`, `run.rs` for train / serve argv,
  `tests.rs`).
- `crates/kludge-core/src/fetch_models.rs`: make `download_and_extract`
  `pub(crate)` (and the dest-dir check generic: the slm tarball has no
  `model.onnx`).
- `crates/kludge-core/src/main.rs`: `slm` dispatch.
- `crates/kludge-core/src/completions.rs`: `slm` verbs and flags, `--agent`
  live values (configured agent names).
- `crates/kludge-core/src/cli_out.rs`: contract rows for `slm` if it uses the
  shared output.
- `crates/kludge-core/CLAUDE.md`: the `slm` verbs.
- `docs/guides/local-model.md` (new): the walkthrough below, for the user.
- `CLAUDE.md` (root): a `kludge slm` row in the Client / server table.
- `CHANGELOG.md`, `README.md` pin, `Cargo.toml` version (session, at release).

## Tests that must pass

All in the crates named. None opens a window, waits on the clock, spawns
python, or touches `~/.kludge` or the user's server.

- **kludge-agents `openai`:**
  - `streams_tokens_from_a_chat_completions_server`: a fake tokio HTTP server
    sends three SSE `data:` chunks and `[DONE]`. Each chunk is released by a
    channel the test signals after observing the previous token. The tokens
    arrive in order and the turn ends.
  - `a_non_200_names_the_status_and_body`.
  - `the_api_key_comes_from_the_named_env_var_and_is_never_logged`: the
    server sees `Authorization: Bearer x`, and the agent's debug / log text
    doesn't contain `x`. The env var is injected through `AgentConfig.env` /
    a test env map, never the process env.
  - `temperature_is_sent_when_set`.
- **kludge-config:**
  - `agents_with_role_keeps_config_order`.
  - `slm_defaults_parse_and_default_toml_round_trips`.
- **kludge-tab-git:**
  - `commit_user_prompt_matches_the_old_builder`: a golden test on a
    fixture stat / diff, byte-equal to the pre-move output, captured before
    the move.
  - `pr_prompts_match_the_old_builders`: the same for the PR-description and
    PR-comment prompt text.
  - `a_failed_first_role_holder_falls_to_the_second`: two agents hold
    `commit`; the first is a kind that produces no output, the second `echo`.
    The draft is echo's, and the ollama rescue is never reached.
  - `with_no_role_holder_the_ollama_rescue_still_runs`: the existing
    behaviour, unchanged.
- **kludge-core `slm`** (temp git repos, `HOME` / dirs injected):
  - `dataset_keeps_own_commits_and_skips_the_rest`: a merge, a `wip`, another
    author's commit, a 5-character message and the root commit are skipped,
    and each reason is counted in the manifest.
  - `dataset_strips_trailers_and_secret_paths`: `Co-Authored-By` is gone from
    the target. A `.env` hunk is absent from the prompt, and the other file's
    hunk is present.
  - `dataset_skips_oversized_prompts_without_retruncating`.
  - `holdout_is_the_newest_and_disjoint_from_training`: the eval hashes are
    the newest N, and no hash or prompt in eval appears in train / valid.
  - `split_is_deterministic`: two runs give identical files.
  - `every_line_is_a_three_message_chat_with_the_kludge_system_prompt`.
  - `dataset_files_are_private`: directory 0700, files 0600.
  - `train_and_serve_build_the_documented_argv`: exact vectors, including
    `--base` / `--adapter` / `--iters`.
  - `missing_mlx_lm_is_one_line_and_exit_1`: an injected probe, with no
    python run.
  - `eval_labels_are_blind_and_ratings_tally`: two `echo`-backed agents and
    scripted stdin ratings. The prompt text shown contains no agent name, the
    JSON maps labels to agents, and the means and shares are right.
  - `eval_no_rate_writes_drafts_only`.
  - `prs_dataset_from_a_fake_gh`: a `gh` shim on an injected PATH answers
    `pr list` / `pr diff` / `api .../reviews` from fixtures. Template-only
    and short bodies are skipped, the newest 15 are held back, and the lines
    carry the PR system prompts.
  - `prs_without_gh_is_one_line_and_commits_still_run`.
  - `the_shipped_eval_sets_parse`: `docs/slm/*.jsonl` lines have the fields
    `slm eval` reads.
  - `slm_fetch_refuses_a_sha_mismatch`: a local tarball through the extract
    function.
  - `completions::tests::slm_completes_verbs_and_agent_names`.
- **Gate:** each step's exit status is checked on its own.
  - `cargo test --workspace --no-fail-fast`
  - `cargo build -p kludge-core`
  - `cargo check --no-default-features -p kludge-core`
  - dev and release `--all-targets` warning count 0.
  - `cargo check -p kludge-agents --tests` and `cargo check -p kludge-tab-git --tests`
    on their own (feature declarations).

## Measurement

Two separate measurements: one the builder can run at home, and the one that
decides the role flip, run at work by the user.

**Home (builder / mechanic, before release):**
- **`slm dataset --repo ~/source/rust/kludge`:** report counts kept / skipped
  by reason, prompt-length p50 / p95 in characters, and the time taken.
- **`openai` kind against a real server:** run `mlx_lm.server` at home if
  mlx-lm is installed. Otherwise use aalpaca's or ollama's OpenAI-compatible
  `/v1` (ollama serves `/v1/chat/completions` on 11434). Draft one commit
  through the Git tab path and report the latency and the text.
- **The bake-off (session plus user, at home):** Qwen2.5-Coder-1.5B-Instruct
  vs Qwen2.5-1.5B-Instruct vs Llama-3.2-1B-Instruct, all 4-bit.
  - Vanilla, temperature 0, each served via `slm serve --base`.
  - Rated with `slm eval` on four sets: 20 kludge commits, the `chat` set,
    the `tests` set, and PRs where kludge has any (otherwise skipped at
    home).
  - The model with the best combined share of 2s and 3s ships. If a
    general model wins chat but loses tests badly, the session brings both
    numbers to the user rather than averaging them away.
  - **Noise to hold constant:** the same 20 commits, the same prompt,
    temperature 0, one rating sitting, nothing else loading models on the
    machine.

**Work (user), which decides the flip:**
1. **Chat and tests, before any training:** `slm eval --set chat` and
   `--set tests` with `--agent local-base --agent copilot`. These never get
   trained, so this run decides them on the spot: route them to `local` when
   the rule below holds.
2. **Commits and PRs, the vanilla baseline:** `slm eval --set commits` and
   `--set prs` with `local-base` and `copilot`.
3. **Train**, then the same two sets with `local` and `copilot`, on the
   **same** holdouts.
4. **The rule, per set:** a use moves to `local` (first in its role or
   route, Copilot second) when both hold:
   - `local`'s share of 2s and 3s is at least `copilot`'s minus 10 points;
   - `local`'s p50 latency is under 10 s.

   Uses that miss stay on Copilot. Each use moves on its own: commits can
   move while PRs stay.

**Noise for the work eval:**
- The holdout is never trained on; the manifest hashes prove it.
- The same 30 items for every agent and every run.
- Blind, shuffled labels.
- Temperature 0 where the kind allows it.
- Rate in one sitting.
- Don't train while evaluating: MLX and the server share the GPU, and
  latency is part of the decision.

Copilot's own sampling can't be pinned, so its numbers carry noise of a
couple of points. That's why the threshold is 10.

## Builder brief

You are adding local-model support to kludge (Rust, Ratatui, client / server;
read the root `CLAUDE.md` and the `CLAUDE.md` of every crate you touch first).
Work in your worktree; **do not commit**; the session reviews and commits.
Zero compiler warnings in the crates you touch. Never run `cargo fmt --all`,
`git stash`, `git checkout --`, `git restore` or `git reset --hard`. Tests never
open windows, never wait on the clock (deadlines are 60 s hang-catchers only),
never run python, never touch `~/.kludge` or a running kludge server - inject
dirs, env and process runners.

Build, in this order:

1. **The `openai` agent kind** (`crates/kludge-agents/src/openai.rs`), modelled
   on `ollama.rs`:
   - It POSTs `{endpoint}/chat/completions` with `model`, `messages` (the
     system prompt from `AgentConfig.system_prompt` or the caller), `stream:
     true` and `temperature` when set. It parses SSE `data:` lines until
     `[DONE]`, emitting `choices[0].delta.content`.
   - Auth: when `api_key_env` is set, read that variable from the agent's
     env map (`AgentConfig.env`, falling back to the process env through the
     same helper `acp` uses). Send `Authorization: Bearer`. Never log or Debug
     the value.
   - Register it in `AgentRegistry::with_builtins`.
   - Add `api_key_env` and `temperature` to `AgentConfig`, both
     `#[serde(default)]`.
2. **`Config::agents_with_role(&str) -> Vec<&AgentConfig>`**, in config order.
   - In `kludge-tab-git`, `run_body_draft` takes the list and tries each
     holder in turn with `try_primary_agent`. Only when every holder produces
     nothing does it run the ollama rescue.
   - Status notices name each failure (`local failed (connection refused) -
     trying copilot`).
   - Applies to the commit, PR-body and PR-comment drafts and the ship draft:
     find every `agent_with_role("commit" | "pr_comment")` in the crate.
   - Move the PR-description prompt text (`pr_draft.rs`) and the PR-comment
     prompt text into `draft_prompt` too. Golden-test each before moving it.
3. **`crates/kludge-tab-git/src/draft_prompt.rs`.**
   - **Do this first:** write `commit_user_prompt_matches_the_old_builder`
     against the current `build_commit_prompt` text for a fixture stat and
     diff (pass them in; factor the git calls out).
   - Then move `COMMIT_SYSTEM_PROMPT` and `truncate_diff_per_file` into the
     module, add `pub fn commit_user_prompt(stat: &str, diff: &str) -> String`,
     and make `build_commit_prompt` call it.
   - Extract `pub async fn draft_once(cfg: &AgentConfig, system: &str,
     prompt: &str, ctx: &SessionCtx) -> Result<String, String>` from
     `try_primary_agent` (collect the streamed text). `try_primary_agent`
     keeps streaming to the modal through it or beside it, without duplicated
     agent-spawn code.
   - Make the module `pub`.
4. **`[slm]` config** (`SlmConfig`: `model`, `release_repo` (default
   `dhishumb/kludge`), `release_tag` `models-v2`, `release_asset`, `sha256`,
   `port` 8765, `dir`).
   - Parsed like `[router.embeddings.bundled]`, with a commented
     `DEFAULT_TOML` block. Leave `model` / `release_asset` / `sha256` empty
     with a comment: the session fills them when the release exists.
5. **`kludge slm`** (`crates/kludge-core/src/slm_cmd.rs` plus a `slm_cmd/`
   directory), dispatched from `main.rs`. Verbs:
   - `fetch [--force]`: reuse `fetch_models::download_and_extract` (make it
     `pub(crate)`, parameterise the "already present" check). Extract into
     `<dir>/models/<model>/` and refuse a sha mismatch.
   - `dataset [--repo <root>]... [--all] [--since <date>] [--author <email>] [--holdout 30] [--max-chars 12000] [--seed 7]`:
     exactly the rules in the plan's Design section 7. Use `git` through
     `gitcmd`-style spawns with the session-free env. Write to
     `<dir>/data/<UTC stamp>/` (0700 / 0600) and print the counts and the
     path.
   - `train [--data <dir>] [--iters 600]` and
     `serve [--base | --adapter <dir>] [--port n]`: build the argv in Design
     section 8. Run it in the foreground, inheriting the stdio, after printing
     it. Probe `import mlx_lm` first. The process runner and the probe are
     injected for tests.
   - `dataset --prs` (and by default when `gh` is present): Design section
     12. Every `gh` call goes through an injected runner; tests use a fixture
     shim on an injected PATH.
   - `eval --set commits|prs|chat|tests --agent <name>... [--data <dir>] [--n 30] [--no-rate] [--seed 7]`:
     Design section 9.
     - For `chat` / `tests`, find where the chat assembles a turn's agent
       prompt (system prompt plus the key-reference RAG) and call that
       headless. If that needs a behaviour change or a live session, stop
       and report what blocks it, and ship the draft sets only.
     - Write `docs/slm/chat-eval.jsonl` (25 kludge how-to questions with
       reference answers, taken from `CLAUDE.md` and the help tables: keys,
       CLI verbs, where things are) and `docs/slm/tests-eval.jsonl` (10 small
       pure Python / JavaScript functions with a reference pytest / jest
       test).
     - Each draft goes through `draft_once`, with `COMMIT_SYSTEM_PROMPT` and
       the item's user prompt; `temperature = 0` is forced for
       `openai` / `ollama` kinds.
     - Ratings are read from an injected `BufRead`. The display text must
       never contain an agent name.
     - Write `<dir>/evals/<stamp>.json`. Print the per-agent summary: mean,
       share of 3s, share of 2s and 3s, p50 latency.
   - Usage errors exit 2, failures exit 1, matching `cli_out`'s contract.
   - Add `slm` to `completions.rs`, with agent names as `--agent` live
     values from the config.
6. **Docs:**
   - The `openai` kind in `crates/kludge-agents/CLAUDE.md`.
   - The fallback order in `crates/kludge-tab-git/CLAUDE.md`.
   - The `slm` verbs in `crates/kludge-core/CLAUDE.md`.
   - A `kludge slm ...` row in the root `CLAUDE.md` Client / server table.
   - `docs/guides/local-model.md`: the user's walkthrough. Write it for
     someone new to model training:
     - `pip install mlx-lm`, `kludge slm fetch`, `dataset --all`, `train`,
       `serve` (leave it running in a terminal);
     - the `[[agents]]` block for `local` (`kind = "openai"`,
       `endpoint = "http://127.0.0.1:8765/v1"`, `model = "default"`) and for
       `local-base` (the same model on the port of a second
       `slm serve --base --port 8766`);
     - the chat routing of Design section 13: descriptions,
       `router.mode = "embeddings"`, `router.fallback = "copilot"`,
       `timeout_ms`, and a `[routes]` example for pinning;
     - `slm eval`, how to read the summary, and the flip rule from the
       Measurement section;
     - how to roll back: remove `local` from the roles.

Run the plan's "Tests that must pass" list plus the full gate, checking each
step's exit status separately (never through a pipe).

Report back:
- each step's exit status and the passed / failed / ignored counts;
- dev and release warning counts;
- the home measurements: `slm dataset --repo ~/source/rust/kludge` counts,
  skip reasons, prompt-length p50 / p95 and time; and one real `openai`-kind
  draft against a local `/v1` server (aalpaca, ollama or mlx_lm), with its
  latency and text;
- any mlx-lm flag you could not verify;
- every file changed.
