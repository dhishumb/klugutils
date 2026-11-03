# The local model

kludge 6.0 can run a small chat model **inside the kludge server**, for
the everyday non-coding work: commit messages, PR text, questions about
kludge. Nothing extra runs: the model loads the first time a local agent
answers and drops out of memory again after 15 idle minutes. Coding
stays on Copilot, which also answers whenever the local model can't.

This page is the work part: fetch the model, configure it, route to it,
rate it, and roll back. (Building and training the model happens at home;
see `docs/plans/local-model.md`.)

## 1. Fetch the model (once)

The model ships as a private release asset, `models-v2` on
`dhishumb/kludge`. When the release exists, the `[router.local]` block of
your config names it (`model`, `release_asset`, `sha256`). Then:

```sh
kludge fetch-models --llm
```

It downloads through your `[network]` settings (proxy, CA bundle,
headers - the same as the embedder's fetch), joins the parts when the
asset is split, checks the sha256 of the whole and installs
`~/.kludge/models/llm/<model>/model.gguf`. A mismatch installs nothing.
If GitHub is blocked, fetch the asset by hand and put the GGUF at that
path; or point `[router.local] path` at any GGUF you have.

Check it with `kludge server status`: `llm: not loaded` until the first
local turn, then `llm: <model> resident (metal), 2.4 GB`.

## 2. Add the local agent

In your config (`kludge config edit`):

```toml
[[agents]]
name        = "local"
kind        = "local"
roles       = ["commit", "pr_comment"]
description = "commit and PR text, small unit tests for a given function"
timeout_ms  = 20000
```

A `local` agent has no endpoint: it uses `[router.local]` (the model,
`max_tokens` 512, `ctx` 8192, `compute = "auto"` - Metal, else the CPU).
Its own `model = "..."` overrides the model: a directory name under
`~/.kludge/models/llm/`, or a path to a `.gguf` - handy for comparing two
models (`local-a` / `local-b`).

## 3. Who drafts commits and PRs: the role order

The Git tab's commit, PR-description and PR-review drafts try **every
agent holding the role, in config order**, then the old ollama rescue.
List `local` first:

```toml
# [[agents]] order is the order they are tried in:
#   local, then copilot-cheap, then copilot.
[[agents]]
name    = "local"
kind    = "local"
roles   = ["commit", "pr_comment"]

[[agents]]
name        = "copilot-cheap"
kind        = "acp"
command     = ["copilot", "--acp", "--model", "<the cheapest model>", "--reasoning-effort", "low"]
roles       = ["commit", "pr_comment"]
description = ""        # never picked by the chat router: reached only through roles

[[agents]]
name        = "copilot"
kind        = "acp"
command     = ["copilot", "--acp"]
roles       = ["commit", "pr_comment"]
description = "write, refactor, debug or review code"
```

`copilot-cheap` is configuration only: pick the model with the lowest
premium-request multiplier your org allows (the Copilot CLI's `/model`
list shows them; a 0x one if there is one). Don't hard-code one here.

**Size routing.** Small changes go local, big ones on down the list:

- The draft counts the change's changed lines after collapsing
  identical hunks across files (a version bump in 30 files counts once)
  and leaving lockfiles and binaries out.
- Over `[router.local] max_changed_lines` (300), or a prompt over
  `max_prompt_tokens` (2500), the local agent is passed over - **only when
  another agent follows it**. The status line says so: `drafting via
  copilot-cheap (412 distinct lines > 300 for local)`.
- There is no file-count limit.
- If the local model fails (no model file, a load error), the next
  holder drafts: `local failed (local: no model ...) - trying
  copilot-cheap`.

The local agent's commit prompt carries `[router.local] commit_budget`
(400) diff lines; every other agent gets the tab's usual prompt (800
lines), unchanged.

## 4. The chat: routing by description

Chat routing is configuration too:

```toml
[router]
mode     = "embeddings"     # pick the agent whose description fits the prompt
fallback = "copilot"        # anything the router can't place, and a local turn past timeout_ms

[routes]
# Pin what the embeddings router misjudges:
"contains:refactor" = ["copilot"]
"tab:editor"        = ["copilot"]
"contains:test for" = ["local"]
```

The bundled embedder does the routing (it works at work); the chat names
the agent that answered.

**Do not give `local` the `help` role yet.** That role prepends the
chat's whole key reference (every tab's keys) to the system prompt:
68,000 characters, about 17,000-19,000 tokens with every tab built -
more than twice the local model's 8,192-token `ctx`, so every such turn
would fail with a context overflow and fall back. Without the role it
gets neither the reference nor the chat's RAG (both go to `help`-role
agents only), so it cannot answer kludge questions well either: keep
them on Copilot until the reference is cut down for the local model.

## 5. Rate it: `kludge slm eval`

A blind 1-3 rating decides whether a use moves to the local model:

```sh
kludge slm eval --set commits --repo ~/work/some-repo --n 30 \
    --agent local --agent copilot-cheap --agent copilot
```

- Each of the 30 newest commits is drafted by every agent, through the
  same path the Git tab takes (the local agent gets its own prompt
  budget, the others the tab's).
- You see the files, the real message and the drafts as `A` / `B` / `C`,
  shuffled per commit, never with names. Type `3` (would commit as-is),
  `2` (small edits) or `1` (unusable) for each. Rate in one sitting.
- `--no-rate` only collects the drafts.
- Results: `~/.kludge/slm/evals/<stamp>.json`. The summary prints per
  agent: mean, share of 3s, share of 2s and 3s, and p50 latency - and
  per size bucket (1-50, 51-150, 151-300, over 300 lines).

**The rule:** keep `local` first in the `commit` / `pr_comment` roles
only when its share of 2s and 3s is within 10 points of Copilot's and its
p50 latency is under 10 s. The over-300 bucket says whether
`copilot-cheap` is good enough for the big diffs.

(`--set chat` and `--set tests` are not available yet: the chat's prompt
is built inside a live session, so it can't be rated from the command
line.)

## 6. Measure it: `kludge slm bench`

```sh
kludge slm bench --model ~/.kludge/models/llm/<model>/model.gguf \
    --commits ~/work/some-repo --n 20 --runs 3
```

prints load time, prompt-reading and generation speed, time to the first
words and to the whole draft (p50 / p95) for prompt budgets of 800, 400
and 200 diff lines, a chat-sized answer, and memory - on Metal and on the
CPU path. The bars: a commit draft's first words under 3 s and the whole
draft under 6 s (p50), a chat answer under 2 s.

## 7. Roll back

Remove `"commit"` / `"pr_comment"` from the `local` agent's roles (or
delete the agent) and `kludge config edit` saves it: the next draft goes
to Copilot. The model file can stay; with no local turn it is never
loaded. To drop the feature from a build: `--no-default-features`.

## Reference: `[router.local]`

| Key | Default | Meaning |
|---|---|---|
| `model` | `""` | directory under `~/.kludge/models/llm/` |
| `path` | `""` | a GGUF to use instead |
| `release_repo` / `release_tag` | `dhishumb/kludge` / `models-v2` | where `fetch-models --llm` downloads from |
| `release_asset` | `[]` | the asset file(s), in order |
| `sha256` | `""` | of the whole asset |
| `idle_unload_minutes` | 15 | drop the model after this long unused (0 = keep) |
| `max_tokens` | 512 | longest reply |
| `ctx` | 8192 | prompt + reply window, tokens |
| `threads` | 0 | CPU threads (0 = one per core) |
| `compute` | `auto` | `auto` / `metal` / `cpu` |
| `max_changed_lines` | 300 | size routing: pass the local agent over above this |
| `max_prompt_tokens` | 2500 | ... or above this prompt size (chars / 4) |
| `commit_budget` | 400 | diff lines in the local agent's commit prompt |
