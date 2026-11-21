# The local model

kludge can run a small chat model **inside the kludge server**, for the
everyday non-coding work: commit messages and PR text. Nothing extra runs:
the model loads the first time a local agent drafts and drops out of
memory after 15 idle minutes. Coding stays on your frontier agent (for
example Copilot), which also answers whenever the local model can't.

**Help is the search, not the model.** A question about kludge to a local
agent is answered by the key search (`kludge keys`, see
[help.md](help.md#finding-a-key-kludge-keys)): the five best keybindings
and commands and a `sources:` line, with no model call and no model
installed.

The four steps alone, for a work Mac, are in
[local-model-work-setup.md](local-model-work-setup.md). Training the model
happens at home (`docs/plans/local-model.md`).

## 1. Fetch the model (once)

You want the model on disk. Run:

```sh
kludge fetch-models --llm
```

It downloads the model named by `[router.local]` (`llama3.2-3b-v3`, about
2 GB) through your `[network]` settings, joins the parts, checks the
sha256 of the whole and installs
`~/.kludge/models/llm/<model>/model.gguf`. A mismatch installs nothing.
Until the default is installed, an installed `llama3.2-3b-v2` answers in
its place and `kludge server status` says so. A `model` or `path` you set
yourself never falls back.

**The repo is private**, so the download works only where GitHub lets you
in without a login; elsewhere it fails with a 404 and says so. Fetch the
asset yourself and install it from the file:

```sh
gh release download models-v3 -R dhishumb/kludge -p 'llama3.2-3b-v3.tar.gz'
kludge fetch-models --llm --from llama3.2-3b-v3.tar.gz
```

`--from` checks the sha256 and unpacks into
`~/.kludge/models/llm/llama3.2-3b-v3/`; your file stays where it is. For a
split asset, list the parts in order. `--force` re-installs over a model
already there. `--model <name>` fetches one published model only.

Or point `[router.local] path` at any GGUF you have. Check with `kludge
server status`: `llm: not loaded` until the first local turn, then `llm:
<model> resident (metal), 2.4 GB`.

## 2. Add the local agent

You want commit and PR drafts from the local model. In `kludge config
edit`:

```toml
[[agents]]
name        = "local"
kind        = "local"
roles       = ["commit", "pr_comment"]
description = "commit and PR text, small unit tests for a given function"
timeout_ms  = 20000
```

A `local` agent has no endpoint: it uses `[router.local]` (the model,
`max_tokens` 512, `ctx` 8192, `compute = "auto"`: Metal, else the CPU). Its
own `model = "..."` overrides the model: a directory name under
`~/.kludge/models/llm/`, or a path to a `.gguf`.

### Which model drafts what

Two models are published. `llama3.2-3b-v3` (the default) is for commit
messages and help-style chat. `llama3.2-3b-v4` is better at PR
descriptions and review comments. To use both, add a second agent that
names v4 and holds only `pr_comment`:

```toml
[[agents]]
name  = "local"
kind  = "local"
roles = ["commit"]

[[agents]]
name  = "local-pr"
kind  = "local"
model = "llama3.2-3b-v4"
roles = ["pr_comment"]
```

Run `kludge fetch-models --llm` again: it also fetches every published
model a local agent names and has not installed. By hand: `gh release
download models-v4 -R dhishumb/kludge -p 'llama3.2-3b-v4.tar.gz'`, then
`kludge fetch-models --llm --from llama3.2-3b-v4.tar.gz`. The server holds
one model at a time, so a commit after a PR draft reloads v3 (a few
seconds).

## 3. Who drafts commits and PRs: the role order

You want small changes drafted locally and big ones by the frontier. The
Git tab's commit, PR-description and PR-review drafts try **every agent
holding the role, in config order**. List `local` first:

```toml
[[agents]]
name  = "local"
kind  = "local"
roles = ["commit", "pr_comment"]

[[agents]]
name    = "copilot"
kind    = "acp"
command = ["copilot", "--acp"]
roles   = ["commit", "pr_comment"]
```

- **Size routing.** The draft counts the change's changed lines after
  withholding secret files, collapsing identical hunks and leaving
  lockfiles, generated files and binaries out. Over `[router.local]
  max_change_lines` (400) the local agent is passed over, only when
  another agent follows it. The status line names who drafts and why:
  `pr: copilot (412 lines > 400 local)`.
- **The PR guard** (`pr_guard`, on). A local PR draft that names a file
  or identifier the diff lacks is not shown; the next holder drafts it
  once more. With none after it, the local draft shows with a warning.
- **Failure.** If the local model fails (no model file, a load error) the
  next holder drafts: `local failed (...) - trying copilot`.
- The local commit prompt carries `commit_budget` (400) diff lines; other
  agents get the tab's usual 800.

## 4. The chat: routing by description

You want chat questions to reach the local agent. Give it the `help` role
and a description, and route by description:

```toml
[[agents]]
name        = "local"
kind        = "local"
roles       = ["commit", "pr_comment", "help"]
description = "how to use kludge, keys and commands; small unit tests for a given function"
timeout_ms  = 8000

[router]
mode     = "embeddings"      # pick the agent whose description fits
fallback = "copilot"         # what the router can't place, and a local turn past timeout_ms

[routes]
"contains:test for" = ["local"]
```

Without a `kind = "local"` agent holding the `help` role, every chat
question stays on your other agents.

### Questions about kludge

A local agent answers a help question with the key search
(`help = "search"`, its default): the best five entries as `` `key` - what
(tab > section) `` lines, then `sources:`, no model call. "Write unit
tests for this" with a selection or file attached is not a help question
and still goes to the model.

`help = "retrieved"` makes the model answer instead, from a short fixed
prompt and the excerpts of the key reference and the guides that match the
question, up to `[router.local] chat_budget_tokens` (700). The answer ends
with `sources:` so you can check a key it gives. `help = "full"` (the
default for every other kind) sends the whole reference.

### Unit tests for one function

Select the function in the Editor (`v` / `V`) and press `<leader> t a`: it
is queued for your next chat turn. Then ask "write unit tests for this".
The Editor's whole-file context usually will not fit the local model.

### What does not fit

A turn whose message would pass `[router.local] max_prompt_tokens` (2,500)
goes to `[router] fallback` and the transcript says why. If the model
itself fails, the turn falls back once the same way. When the model starts
repeating a phrase, the answer stops after its first copy (`local:
stopped a repeat`).

### A second look before "not covered"

With `help = "retrieved"`, when the answer is the fixed "The excerpts I
have don't cover that" line, the model is asked once more over only the
best sections of its excerpts. Per agent:

```toml
[[agents]]
name              = "local"
kind              = "local"
roles             = ["help"]
help              = "retrieved"
second_look       = 3        # sections the second look keeps; 0 = off
second_look_guard = true     # keep its answer only when its keys are in them
second_look_mode  = "force"  # "force" | "insist" | "ask"
```

`force` (the default) tells the model the excerpts hold the answer and bans
the refusal's opening, and always runs the key guard. `insist` only tells
it. `ask` still lets it refuse.

### Questions about your other tools

A `retrieved` local agent can answer for other tools, such as a terminal
or window manager, from their markdown docs on disk. One table per tool:

```toml
[[chat.help_docs]]
name  = "plyterm"
about = "a terminal emulator: panes, tabs, a which-key sheet"
docs  = ["~/source/rust/plyterm/README.md", "~/source/rust/plyterm/docs"]
```

| Setting | What it is |
| --- | --- |
| `name` | Lowercase letters, digits and `-`; unique; not `kludge`. Every excerpt is headed with it |
| `about` | One line; the system prompt names the tool with it |
| `docs` | Files, or directories whose `*.md` files are taken (one level; `CHANGELOG*`, `CLAUDE.md` and dot-files skipped). Absolute or `~/` paths only |

Files are read on the first question after a start and checked again on
every question, so an edited doc is in the next answer. A file over 256 KB
is skipped. `kludge server status` has a `help docs:` line. **Name the
tools in the agent's `description`**, or the embeddings router never sends
their questions local.

## 5. Rate it: `kludge slm eval`

You want to know whether the local model is good enough to move a use onto.

```sh
kludge slm eval --set commits --repo ~/work/some-repo --n 30 \
    --agent local --agent copilot
```

Each of the 30 newest commits is drafted by every agent. You see the
files, the real message and the drafts as `A` / `B` / `C`, shuffled, never
named. Type `3` (commit as is), `2` (small edits) or `1` (unusable) for
each. `--no-rate` only collects the drafts. Results go to
`~/.kludge/slm/evals/<stamp>.json`, with mean, share of 3s, share of 2s
and 3s and p50 latency per agent and per size bucket.

**The rule:** keep `local` first only when its share of 2s and 3s is
within 10 points of the frontier's and its p50 latency is under 10 s.

The other sets: `--set chat`, `--set tests` (rated through the chat's own
turn), and `--set tools`, `--set absent`, which are scored automatically
with `--no-rate`: each answer is `correct`, `wrong_key`, `invented` or
`refused`. `--set pr` scores PR drafts by whether they name files the diff
lacks. `kludge slm dataset` builds training data from your own commits and
the chat guides, and `kludge slm recall` measures how often the help
retrieval packs the section holding an answer. These are for building
models; `kludge slm --help` has the flags.

## 6. Measure it: `kludge slm bench`

```sh
kludge slm bench --model ~/.kludge/models/llm/<model>/model.gguf \
    --commits ~/work/some-repo --n 20 --runs 3
```

It prints load time, prompt and generation speed, time to first words and
to the whole draft (p50 / p95) for prompt budgets of 800, 400 and 200
diff lines, a chat-sized answer, and memory, on Metal and on the CPU path.
The bars: a commit draft's first words under 3 s and the whole draft under
6 s, a chat answer under 2 s. `--set chat --budgets 400,700,1000` times the
chat turn instead.

## 7. Roll back

Remove `"commit"` / `"pr_comment"` from the `local` agent's roles (or
delete the agent) and save with `kludge config edit`: the next draft goes to your other agent. The
model file can stay; with no local turn it is never loaded. Chat questions
go back the same way: remove `"help"` from the roles.

## Reference: `[router.local]`

| Setting | Default | Meaning |
| --- | --- | --- |
| `model` | `llama3.2-3b-v3` | Directory under `~/.kludge/models/llm/` |
| `path` | `""` | A GGUF to use instead |
| `release_repo` / `release_tag` | `dhishumb/kludge` / `models-v3` | Where `fetch-models --llm` downloads from |
| `release_asset` | `["llama3.2-3b-v3.tar.gz"]` | The asset file(s), in order |
| `sha256` | the asset's | Of the whole asset (also checked by `--from`) |
| `idle_unload_minutes` | 15 | Drop the model after this long unused (0 = keep) |
| `max_tokens` | 512 | Longest reply |
| `ctx` | 8192 | Prompt plus reply window, tokens |
| `threads` | 0 | CPU threads (0 = one per core) |
| `compute` | `auto` | `auto`, `metal` or `cpu` |
| `max_change_lines` | 400 | Size routing: pass the local agent over above this many changed lines |
| `max_prompt_tokens` | 2500 | A local chat turn over this goes to `[router] fallback` |
| `pr_guard` | true | Re-draft a local PR draft that names a file or identifier the diff lacks |
| `commit_budget` | 400 | Diff lines in the local commit prompt |
| `chat_budget_tokens` | 700 | The excerpts a `retrieved` chat turn carries |
| `chat_rag_tokens` | 0 | Code RAG for a local chat turn (0 = none) |

A config saved before these defaults existed may hold empty `model`,
`release_asset` and `sha256`; delete those lines to get the defaults.
