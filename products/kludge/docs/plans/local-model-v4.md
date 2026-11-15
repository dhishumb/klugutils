# Local model v4 and v5: help chat and GitHub comments to a high mark

## Goal

Train the in-process Llama 3.2 3B further, in up to two more passes (v4,
then v5 if v4 misses a bar). The aim is for help chat (kludge, plyterm,
ermine, tatami) and GitHub comments (PR descriptions, PR review comments)
to run on the local model at work. The owner should not have to spend
premium Copilot tokens on them.

## Design

### Bars

Every bar is the share of answers rated 2 or 3 on the 1-3 blind scale.
One Opus rater rates every agent of a set together, because rater
variance is about 10 points. Every set is rated with the work embedder,
bundled BGE-small.

| set | v3 + second look (6.15) | v4 / v5 bar |
|---|---|---|
| kludge help chat (40 + 20 new) | 80% | **>= 90% correct** (automatic), <= 2% invented |
| plyterm / ermine / tatami help (36 + 24 new) | 69% | **>= 90% correct** (automatic), <= 2% invented |
| absent (20) | 90% | **>= 85%** (no new invention) |
| commits (30) | 77% | **>= 80%** (no regression) |
| PR description (new, 20 small + 20 mid) | - | **>= 80%**, within 10 pts of the frontier reference, grounding >= 95% |
| PR review comment (new, 20 small + 20 mid) | - | **>= 80%**, within 10 pts of the frontier reference, grounding >= 95% |

A model ships only when it beats the one before it on the set its pass
targets, and stays within its bar on every other set.

### Why v3 misses

The v3 measurements (memory, 2026-11-05) show that the misses come from
the model, not from retrieval:
- 9 of the 15 kludge answers rated 1 had the right section packed into
  the prompt.
- v3 still opens with the fixed `NOT_COVERED` refusal. The second look in
  6.15 forces a second try, but that recovers only part of the loss.

The dataset trains the refusal on every item whose answer was "missed".
A 3B model generalises that into "refuse when unsure". v4 changes what
the answers teach, rather than how many there are.

### Pass 1: v4

1. **Answerable items always answer.** When the source section is among
   the packed excerpts, the target answer is the key or command first,
   then one sentence, never `NOT_COVERED`. The refusal is trained only on
   the absent-style items, where no packed excerpt holds the answer. Those
   items come from the absent generator, held out from `absent-eval`.
   `--keep-miss 0` already exists, so this is a dataset-flag change plus
   the absent-train generator.
2. **Gold answers come from a strong model.** The answers in the train set
   are written by Opus subagents from the exact prompt the live turn
   sends: the packed excerpts plus the question. The guide-derived answers
   are checked against the excerpts with `keys_grounded`; every backticked
   key must be in the excerpts. This is distillation, which the owner
   approved, because the commit data is Claude-written too. Using the
   real pack teaches the model to answer from what it is actually given.
3. **More tool questions.**
   - Raise plyterm, ermine and tatami from today's share to about 45% of
     the chat train set: write about 300 new train questions from their
     user guides.
   - Grow both eval sets by 20-24 held-out items each (kludge 60, tools
     60) so that one item moves the score by under 2 points.
   - Train and eval stay disjoint by source section where possible, and
     always by question.
4. **GitHub comments, a new set.** The Git tab sends two kinds of prompt
   to the `pr_comment` holder:
   - `pr_draft::build_prompt`, the PR description;
   - `draft_prompt::pr_comment_user_prompt`, the review comment on
     `gh pr diff`.

   The train and eval inputs are real diffs from the owner's own products
   (kludge, pluck, ermine, plyterm). Each input is a range of 3-15 commits
   cut from history, exactly as the tab would build it. The targets are
   written by Opus from the same prompt. The newest ranges are held out
   for eval, the same way the commits set holds back its newest commits.
   - New `kludge slm dataset --set pr` (both kinds, `kind: "pr_desc"` /
     `"pr_review"`).
   - New `kludge slm eval --set pr`, which drives the Git tab's own prompt
     builders headlessly, the way `--set commits` does.
   - The bundled 400-line local diff budget applies, exactly as at run
     time.
5. **One LoRA over all four sources:** commits (unchanged), chat (new),
   absent-train (new) and PR (new). The mix is weighted so no source is
   under 15%. Same recipe as v3 (mlx-lm LoRA, fuse at the best val, GGUF
   Q4_K_M), 800 iterations. The resume path works if Metal faults again.

### Help is scored against a known answer (owner, 2026-11-05)

For help, the right answer is known exactly. The kludge key reference is
generated from the code and checked by a test. Every plyterm, ermine and
tatami item names its source section and its gold answer. So the help
sets get an **automatic score** as the primary metric, with no rater
variance, which allows big eval sets and fast iteration:

- **Correct:** the answer names every key or command in the item's gold
  answer (backticked tokens, compared after normalising the key
  notation, e.g. `<leader> f` = `Space f`), and names no key that is
  absent from the item's source section and the fixed prompt. The
  refusal is correct only on absent items.
- **Wrong key:** the answer names a key that is grounded, but it is the
  wrong one.
- **Invented:** the answer names an ungrounded key.
- **Refused:** the answer refuses an answerable item.

Each item gets exactly one label. `eval --set chat|tools|absent` prints
them per agent and per tool, and writes them into the eval JSON. The
**bar becomes 90% correct** on kludge and on the tools, at most 2%
invented, and absent at least 85%. The blind Opus rating stays as a
secondary check on wording and helpfulness, once per pass, not per
experiment.

The same truth source grows the training data: every binding in the
generated reference and every gold item yields questions with a verified
answer. A train answer that fails the automatic check against its own
excerpts is never written.

### GitHub comments: accuracy on small and mid-size PRs, frontier for large ones

The owner's rule (2026-11-05): the local model wins when it reads the
diff as accurately as a frontier model on small and mid-size PRs. A large
PR goes to the frontier agent configured in Settings. At home that is a
larger aalpaca model; at work it is Copilot.

- **Size buckets.** PRs are bucketed by changed lines, after
  `withhold_secret_files` and lockfile / min / map skips:
  - small: 150 lines or fewer;
  - mid: up to `[router.local] max_change_lines`, default 400, the local
    diff budget;
  - large: anything over that.

  The `pr` eval holds 20 small and 20 mid ranges per kind and no large
  ones, because large ones never reach the local model.
- **Routing.** It exists today, but is made explicit and configurable.
  - The `commit` / `pr_comment` holders are tried in config order. A
    `kind = "local"` holder is skipped when the change is over
    `max_change_lines`. That generalises today's fixed 300 lines / 2500
    tokens rule in `run_body_draft`, and PR create joins it.
  - The default config puts the local agent first and the frontier agent
    second on these roles: `aalpaca` at home, `copilot` at work.
  - The status line names who drafted the comment, and why, e.g.
    `pr: copilot (412 lines > 400 local)`.
- **Accuracy, measured two ways.**
  1. *Grounding* (mechanical, every item). Every file path, function or
     type name, and backticked identifier in the draft must appear in the
     PR's diff or its `--stat`. The score is the share of drafts with no
     ungrounded reference. It works like `keys_grounded` for chat.
  2. *Blind rating against the frontier.* The reference (Opus, writing
     from the same prompt) is rated as one more blind agent, next to v3
     and v4, by one rater. The rubric asks: are the claims about the
     change true, does it name the right files and behaviour, and would a
     reviewer keep it?

  **Win** means all three of these:
  - local >= 80% (2s + 3s);
  - local within 10 points of the reference;
  - grounding >= 95%, on both small and mid.
- **Runtime guard.** This is the same idea as chat's key guard. A local
  PR draft with an ungrounded file or identifier is not shown. It is
  re-drafted once by the next role holder (the frontier), and the status
  line says why. The guard is on by default (`[router.local] pr_guard`);
  turn it off to see raw local drafts.

### Where the PR data comes from (owner, 2026-11-05)

The owner's own comments are not needed. The repos already hold Claude's
work: what code changed, and what was written about it.

- **Description targets.** About 200 release ranges have both a diff and
  a CHANGELOG section written about exactly that diff: kludge has 122
  tags, ermine (qute) 59, plyterm 28, pluck 4 plus its CHANGELOG. For
  each range, `diff vPREV..vX` is the input and the CHANGELOG section for
  vX is the `pr_desc` target. Both are masked by the 7.0 rules.
  - A range over the mid limit is not dropped: it becomes a "large"
    routing example and never a train item.
  - The newest releases per repo are held out for eval.
  - Opus gold fills the in-between ranges (3-15 commits), cut from the
    same history.
- **Review targets.** These are Opus gold answers written from the exact
  prompt, plus a check that comes from the history itself: **later fix
  commits**. A commit in the next N releases that changes the same lines
  and says `fix` points at a real issue in the earlier range. A review
  that names that file and that behaviour scores a *catch*, giving a
  per-agent catch rate. It is an accuracy signal next to grounding, and
  it is measured for the reference (Opus) too, so "close to frontier"
  includes catches.
- **Session transcripts** (`~/.claude/projects`) are too few to matter:
  11 are left. They are not used.

### Pass 2: v5 (only if v4 misses a bar)

- Read v4's rated-1 answers per set.
- Write targeted train items for the failure kinds found, for example
  wrong key, wrong tool, a refused answerable question, a review comment
  that only restates the diff.
- Retrain from base on the v4 mix plus those items. Do not stack LoRAs.
- Same evals and the same rater protocol.
- If v5 still misses a bar, report the gap and the evidence, and stop.
  Do not run a third pass unasked.

### Shipping

- Each passing model is published as `models-v4` / `models-v5` on
  dhishumb/kludge, private. It is a single file under 2 GiB, with
  `SHA256SUMS`, the Meta licence, and a SOURCE file giving iterations,
  data counts and val loss.
- kludge then bumps `LOCAL_MODEL`, with the previous model standing in
  until the new one is fetched (`LOCAL_PREVIOUS`, as in 6.14.0).
- The `pr_comment` role goes to the local agent in the default config,
  with Copilot as the fallback. That is the owner's ask: comments must
  not spend premium tokens. The same goes for help chat.

## Files

- `crates/kludge-core/src/slm_cmd/`:
  - `dataset_chat.rs` (answerable items never refuse; absent-train;
    gold-answer import);
  - `dataset_pr.rs` (new);
  - `eval_pr.rs` (new), plus wiring in `eval.rs` / `sets.rs`.
- `crates/kludge-tab-git/src/{pr_draft.rs, draft_prompt.rs}`: pub
  builders reused headlessly (no behaviour change).
- `docs/slm/`:
  - `chat-eval.jsonl` (+20), `tools-eval.jsonl` (+24);
  - new `chat-train-tools.jsonl`, `absent-train.jsonl`,
    `pr-eval-ranges.jsonl`.
- `scripts/slm/build-model.sh`: mix weights and 800 iterations.
- `crates/kludge-config/src/lib.rs`: `LOCAL_MODEL` and `LOCAL_PREVIOUS`
  on ship; the default `pr_comment` role.
- `docs/guides/local-model.md`, `CHANGELOG.md`, `CLAUDE.md` rows.

## Tests that must pass

- The full gate (tests, kludge-core build, slim check, dev + release with
  0 warnings) and `scripts/audit.sh`.
- `dataset --set chat` with the new flags: no answerable item's target is
  `NOT_COVERED`; every target's keys are grounded in its own excerpts;
  train and eval questions are disjoint.
- `dataset --set pr`: the prompts are byte-identical to what the Git tab
  builds for the same range (a golden test per kind); secret-file hunks
  are withheld (7.0 rule); no eval range overlaps a train range.
- `eval --set pr` runs headless with an `echo` agent.

## Measurement

- Rate v3 vs v4 (then v4 vs v5) on every set in one run each, with one
  Opus rater per set. Rate the commits and absent sets too, for
  regressions.
- Embedder: bundled BGE-small, which is what work uses.
- Keep the box quiet: no other cargo builds or training during generation
  and timing. aalpaca and ollama stay up, never stopped. Report GPU load
  at the start of each run.
- Latency: PR description and review first-text p50 on the home M1 Max,
  next to the commits numbers. The local diff budget keeps them close to
  commit drafts, under about 3 s for the whole draft.

## Builder brief

You are in a worktree of kludge at v7.1.x. Implement the kludge code for
this plan's pass 1. Do not train or publish; the session does that.

1. `slm dataset --set chat` gains:
   - `--no-refuse-answerable`, the default from now on: an item whose
     source part is packed never gets `NOT_COVERED`;
   - `--absent-train <file>`, which adds those items with the refusal
     target, using their real packed excerpts;
   - `--gold <file>`: a JSONL of `{id, answer}` that replaces generated
     answers for matching ids. Refuse any gold answer whose backticked
     keys fail `keys_grounded` against that item's excerpts, and log it.
   - `--emit-prompts <file>` writes `{id, system, user}` per item, so that
     gold answers can be written from exactly those prompts.
2. `slm dataset --set pr`:
   - Inputs: `--repo` and `--all` as for commits. Cut ranges of 3-15
     consecutive commits, seeded. Hold out the newest N ranges per repo
     as eval (`--holdout`).
   - Prompts: build them with the Git tab's own `pr_draft::build_prompt`
     and `draft_prompt::pr_comment_user_prompt`. Make the minimal pub
     surface needed, with no behaviour change. Use the local budget.
   - `--emit-prompts` for gold writing and `--gold` to fill the targets.
     The output is mlx chat lines, written as 0700 / 0600 like the commits
     set.
3. `slm eval --set pr --agent <name>...`: headless, both kinds, blind
   A/B/C as the other sets, written to `~/.kludge/slm/evals/`.
4. Write 20 new held-out kludge chat items and 24 tool items (plyterm,
   ermine, tatami: 8 each) in the existing eval format, taken from the
   docs. Write `docs/slm/chat-train-tools.jsonl` (about 300 train
   questions, with source sections, disjoint from every eval question).
   Write `docs/slm/absent-train.jsonl` (about 80 questions about features
   no tool has, disjoint from `absent-eval`).
5. `scripts/slm/build-model.sh` gains `--mix chat=..,commits=..,pr=..,absent=..`
   (weights by repeat or subsample, seeded) and an `--iters` default
   of 800.
6. Tests as listed. Zero warnings. No real network, Keychain or
   `~/.kludge` in tests. Never touch the owner's `~/source` repos except
   to read git history through `git log` / `git diff` in the dataset code
   at run time (tests use fixture repos).
7. Report: files, the new flags, test counts, and sample emitted prompts
   (one per kind).

/execute-plan docs/plans/local-model-v4.md
