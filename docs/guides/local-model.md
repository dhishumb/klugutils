# The local model

kludge 6.0 can run a small chat model **inside the kludge server**, for
the everyday non-coding work: commit messages and PR text. Nothing extra
runs: the model loads the first time a local agent drafts and drops out
of memory again after 15 idle minutes. Coding stays on Copilot, which
also answers whenever the local model can't.

**Help is the search, not the model (7.6).** A question about kludge to a
local agent is answered by the key search (`kludge keys`, see
[keybindings.md](keybindings.md#finding-a-key-kludge-keys-76)): the five
best keybindings and commands and a `sources:` line, with no model call
and no model installed. Three trained models reached 61% right on the
help eval; the search puts the right key in its top three for 74% of
the same questions, instantly, and never invents one. Training for help
has stopped; the help datasets and evals stay in the tree.

**Setting it up at work:** the four steps alone are in
[local-model-work-setup.md](local-model-work-setup.md).

This page is the work part: fetch the model, configure it, route to it,
rate it, and roll back. (Building and training the model happens at home;
see `docs/plans/local-model.md`.)

## 1. Fetch the model (once)

The model ships as a release asset: `llama3.2-3b-v3.tar.gz` (about 2 GB:
the GGUF, its LICENSE and SOURCE) under the tag `models-v3` on
`dhishumb/kludge`. The `[router.local]` defaults name it - `model =
"llama3.2-3b-v3"`, `release_asset = ["llama3.2-3b-v3.tar.gz"]` and its
`sha256` - so there is nothing to configure. Until v3 is installed, an
installed `llama3.2-3b-v2` (the previous default) answers in its place,
and `kludge server status` says so (`llm: llama3.2-3b-v2 resident
(metal), 2.0 GB (llama3.2-3b-v3 not installed: kludge fetch-models
--llm)`); a `model` or `path` you set yourself never falls back. Then:

```sh
kludge fetch-models --llm
```

It downloads through your `[network]` settings (proxy, CA bundle,
headers - the same as the embedder's fetch), joins the parts when the
asset is split, checks the sha256 of the whole and installs
`~/.kludge/models/llm/<model>/model.gguf`. A mismatch installs nothing.

**The repo is private**, so that download only works where GitHub lets
you in without a login; elsewhere it fails with a 404 and says so. Fetch
the asset yourself - with `gh` (logged in) or from the release page in a
browser - and install it from the file:

```sh
gh release download models-v3 -R dhishumb/kludge -p 'llama3.2-3b-v3.tar.gz'
kludge fetch-models --llm --from llama3.2-3b-v3.tar.gz
```

`--from` takes the same path as the download: one sha256 over the
file(s) against `[router.local] sha256` (a mismatch installs nothing and
exits 1), then the tarball unpacked into
`~/.kludge/models/llm/llama3.2-3b-v3/`. Your file is left where it is.
For a split asset, list the parts in order (`--from a.part1 a.part2`).
`--force` re-installs over a model already there.

A config saved before the defaults named the model (its `[router.local]`
block says `model = ""`, `release_asset = []`, `sha256 = ""`) keeps
those empty values: delete the three lines (`kludge config edit`) to get
the defaults back.

Or skip all of it and point `[router.local] path` at any GGUF you have.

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

### Which model drafts what (7.5)

Two models are published, and each is better at one job:

| Model | Release | Drafts | Measured |
| --- | --- | --- | --- |
| `llama3.2-3b-v3` | `models-v3` | help chat, commit messages (`[router.local]`'s default) | help 61%, PR drafts 91% grounded |
| `llama3.2-3b-v4` | `models-v4` | PR descriptions and review comments | PR drafts 96% grounded, help 59% |

"Grounded" is the share of PR drafts that name no file or identifier the
diff lacks (`kludge slm eval --set pr`); "help" the share of help answers
scored `correct` (`kludge slm eval --set chat`). So v4 takes the PRs and
v3 keeps the help and the commits: two local agents, the second naming v4
as its `model` and holding only `pr_comment` (the template's commented
example, `kludge config export`):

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

Install v4 with `kludge fetch-models --llm` once `local-pr` is in the
config: after `[router.local]`'s model it fetches every published model a
`kind = "local"` agent names and has not installed, each from its own
release (a name it does not publish is one line, skipped). `kludge
fetch-models --llm --model llama3.2-3b-v4` fetches that one only. The repo
is private, so by hand:

```sh
gh release download models-v4 -R dhishumb/kludge -p 'llama3.2-3b-v4.tar.gz'
kludge fetch-models --llm --from llama3.2-3b-v4.tar.gz
```

The file's name says which model it is: it is checked against v4's
sha256 and unpacked into `~/.kludge/models/llm/llama3.2-3b-v4/`. Both
agents share the server's one loaded model at a time: a commit after a
PR draft reloads v3 (a few seconds).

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

**Size routing.** Small and mid-size changes go local, large ones to the
frontier - the next holder of the role:

- The draft counts the change's changed lines after withholding secret
  files, collapsing identical hunks across files (a version bump in 30
  files counts once) and leaving lockfiles, generated files (`*.min.js`,
  `*.map`, `*.snap`) and binaries out.
- Over `[router.local] max_change_lines` (400; the pre-7.2 name
  `max_changed_lines` still reads), the local agent is passed over - **only
  when another agent follows it**. The status line names who drafts and
  why: `pr: copilot (412 lines > 400 local)` / `commit: copilot (...)`.
- **The PR guard** (`[router.local] pr_guard`, on): a local PR description
  or review draft that names a file or identifier the diff and its
  `--stat` lack is not shown; the next holder drafts it once more (`pr:
  copilot (local draft named src/x.rs, retry_backoff - not in the
  diff)`). With no holder after the local one, the local draft is shown
  with a warning naming them. Off: the raw local drafts.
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

**Nothing goes local until you say so.** Without a `kind = "local"`
agent holding the `help` role, every chat question stays on Copilot,
exactly as before - its prompt is unchanged.

### Questions about kludge, and small unit tests (6.3)

Give the local agent the `help` role and a description that says what it
is for:

```toml
[[agents]]
name        = "local"
kind        = "local"
roles       = ["commit", "pr_comment", "help"]
description = "how to use kludge, keys and commands; small unit tests for a given function"
timeout_ms  = 8000

[router]
mode     = "embeddings"
fallback = "copilot"
```

A local agent's help question is answered by the key search (`help =
"search"`, the default for `kind = "local"` since 7.6): the best five
entries as `` `key` - what (tab > section) `` lines, then `sources:`, no
model call. "Write unit tests for this" with a selection or a file
attached is not a help question and still goes to the model.

With `help = "retrieved"` (the default before 7.6) the model answers
instead, from a short prompt and retrieved excerpts:

- Its system prompt is short and the same on every turn: what kludge is,
  how to answer, the tabs with a line each, and the global keys (about
  1,000 tokens). The model reads it once per load and reuses it.
- Each question brings short excerpts of the key reference and of these
  guides - the ones that match it best, at most two parts of a section,
  up to `[router.local] chat_budget_tokens` (700) - sent as one context
  block labelled `kludge reference (N excerpts, ~T tokens)`. The
  sections are matched by their text and by questions users ask about
  them (`docs/slm/help-queries.jsonl`, about three a section, in users'
  words: "fire off a request", "stage just one hunk"). The first such
  question after a start builds the index (the corpus and those
  questions embedded once, then cached in the database); until then the
  excerpts come from word matching alone (`lexical only`).
- The answer ends with a `sources:` line: the sections its excerpts came
  from, best first, at most three (`sources: Git tab > Review view
  (docs/guides/git.md), Git tab - Preview pane (key reference)`). A wrong
  key shows as one - check it against that guide or `?`.
- The budget is a speed trade. Measured on an M1 Max (Metal, Llama 3.2
  3B, 40 questions), the first words come at 0.61 s p50 with 400
  tokens, 1.08 s with 700 and 1.55 s with 1,000; a Mac that reads
  prompts more slowly needs the margin, so 700 is the default.
- Every question brings excerpts, except "write unit tests for this" (or
  any question of only general programming words) with a selection or a
  file attached - that one is about the code you sent.
- Copilot (`help = "full"`, every other kind's default) still gets the
  whole reference, byte for byte as before. A big remote model can opt
  into the short form with `help = "retrieved"`.

**Unit tests for a function: send just the function.** Select it in the
Editor (`v` / `V`) and press `<leader> t a`: the selection is queued for
your next chat turn. Then ask "write unit tests for this". The Editor's
whole-file context usually won't fit the local model.

**What doesn't fit goes to Copilot, with the reason.** A turn whose
message (excerpts, attachments, question) would pass `[router.local]
max_prompt_tokens` (2,500) goes to `router.fallback`, and the transcript
says why: `local: 4,100-token context > 2,500 - via copilot (send just
the function: select it (v / V) and <leader> t a)`. If the model itself
fails - no model file, a failed load, a prompt over its window - the turn
falls back once, the same way (`-> falling back to copilot`).

**Loops stop.** When the model starts repeating the same phrase, the
answer stops after its first copy, with one line `local: stopped a
repeat`.

**A second look before "not covered".** When the model's answer to a
question that brought excerpts is the fixed "The excerpts I have don't
cover that. ..." line, it is asked once more, with only the best
`second_look` sections of those excerpts (3 by default) under "These
excerpts hold the answer to the question. Answer from them: the key or
command first, then a sentence.", and the reply may not begin with the
refusal's first token. Fewer, better excerpts are what a small model
reads well. You never see the first refusal: while the answer could
still turn out to be it, its first words are held back (a normal answer
loses nothing but those few words' head start); the refusal costs one
more generation, about 1-2 s. The new answer is kept only when every
backticked key in it is in those sections or the system prompt - so a
feature kludge does not have does not get a key the excerpts never
named; otherwise, or when it refuses again, the refusal stands. All per
agent; the defaults:

```toml
[[agents]]
name              = "local"
kind              = "local"
roles             = ["help"]
second_look       = 3        # sections the second look keeps; 0 = off
second_look_guard = true     # keep its answer only when its keys are in them
second_look_mode  = "force"  # "force" | "insist" | "ask"
```

`second_look_mode` is how the second look asks:

- `force` (the default): the intro above, and the refusal's first token
  is masked at the reply's first step only, so greedy takes the next
  best (for Llama 3.2 that is token 791, `The`). It always runs the key
  guard, whatever `second_look_guard` says.
- `insist`: the same intro, nothing masked.
- `ask`: "These excerpts are the best matches for the question. Answer
  from them; if they do not answer it, say the excerpts don't cover it."
  In the first measurement every such second look refused again.

Measured 2026-11-05 (the trained `llama3.2-3b-v3`, the bundled BGE-small
embedder, a blind Opus rating with one rater per set for all four
agents; share of 2s and 3s):

| Set | off | insist, 2 sections | force, 2 | force, 3 |
|---|---|---|---|---|
| kludge chat (40) | 68% | 75% | 75% | 80% |
| kludge chat, answerable only (34) | 62% | 71% | 71% | 76% |
| kludge chat, absent (6) | 100% | 100% | 100% | 100% |
| other tools (36) | 61% | 67% | 67% | 69% |
| absent-eval (20) | 90% | 90% | 90% | 90% |

The bars were 80% for the kludge chat - met, with `force` over 3
sections - and 80% for the other tools - not met (69%). The absent
questions held at 90% in every column: pushing the second look toward an
answer did not make it invent features. Only refusals pay the second
generation; commit drafts were
byte-identical with the second look on and off.

It runs wherever a local turn carries the help excerpts: the chat and
`kludge slm eval --set chat`. A turn without them (a Git draft, "write
unit tests for this" on a selection, `kludge ask`, whose prompt holds
code, notes and HTTP history instead) is never asked twice.

### Questions about your other tools (`[[chat.help_docs]]`)

The local agent can also answer for other tools - a terminal, a browser,
a window manager - from their own markdown docs, read where each tool is
cloned. One table per tool:

```toml
[[chat.help_docs]]
name  = "plyterm"
about = "a terminal emulator: panes, tabs, a which-key sheet"
docs  = ["~/source/rust/plyterm/README.md", "~/source/rust/plyterm/docs"]

[[chat.help_docs]]
name  = "tatami"
about = "a tiling window manager"
docs  = ["~/source/rust/tatami/docs/USER_GUIDE.md"]
```

| Key | What it is |
| --- | --- |
| `name` | Lowercase letters, digits and `-`; unique; not `kludge`. Every excerpt of the tool is headed with it (`plyterm > User guide > Panes`) |
| `about` | One line; the system prompt names the tool with it |
| `docs` | Files, or directories whose `*.md` files are taken (one level, sorted; `CHANGELOG*`, `CLAUDE.md` and dot-files skipped). Absolute or `~/` paths only: the server has no working directory |

- Nothing changes until you add a table. With none, the prompt and the
  excerpts are exactly what they were.
- With tables, the fixed system prompt gains one paragraph: `You also
  answer questions about these tools, from the excerpts only: plyterm
  (...); tatami (...). When a question names one of them, never answer
  with kludge's keys.` - still the same text on every turn.
- The files are read on the first question after a start, never at
  start, and checked again (size and time) on every question after: an
  edited doc is in the next answer. A file over 256 KB is skipped, and a
  tool's docs stop at 1 MB; both are counted, never silent.
- `kludge server status` has a line for them: `help docs: plyterm 4
  files, ermine 3 files (1 missing), tatami 2 files` (`not read yet`
  until the first question). A missing or unreadable file is one line in
  `~/.kludge/server.log`.
- **Name the tools in the agent's description**, or the embeddings
  router never sends their questions local:
  `description = "how to use kludge, plyterm, ermine and tatami: keys,
  commands, settings; small unit tests"`.
- Copilot (`help = "full"`) does not get the tools' docs: its prompt is
  the kludge reference, as before.
- `kludge slm eval --set chat --items <file>` takes items about the tools
  too: `kind` the tool's name, `source` `plyterm:docs/USER_GUIDE.md#Panes`
  (the path under the directory holding all of a tool's `docs`). They
  resolve against the tools the config you run it under names.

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

**The home result** (blind rating, 2026-11-04, the trained
`llama3.2-3b-v2` against the vanilla Llama 3.2 3B it was trained from;
share of 2s and 3s):

| Set | v2 | vanilla | Bar | |
|---|---|---|---|---|
| commits | 80% | 47% | 70% | passes |
| chat | 42% | 50% | 80% | not yet |

`llama3.2-3b-v3` (`models-v3`) against v2, blind, share of 2s and 3s:

| Set | v3 | v2 |
|---|---|---|
| kludge help chat | 60% | 50% |
| plyterm / ermine / tatami help | 72% | 53% |
| commits | 77% | 70% |

So the recommended local roles are `commit` and `pr_comment`. `help` is
opt-in while the chat's retrieval is improved: add it to the local
agent's roles only if your own `--set chat` rating says so.
`docs/slm/absent-eval.jsonl` holds 20 held-out questions about features
that do not exist (10 about kludge, 10 about plyterm, ermine and tatami,
the tool's name as the kind); `--set chat --items
docs/slm/absent-eval.jsonl` rates them, with those tools in
`[[chat.help_docs]]`.

**How often the answer reaches the model: `kludge slm recall`.** Before
a rating, measure the retrieval itself:

```sh
kludge slm recall                 # both sets
kludge slm recall --set eval --json
```

For every question with a known source section it reports whether a
part of that section was in the excerpts at 700 tokens (`recall`), how
high the section ranked (`mrr@20`), how many questions got no excerpt
(`empty`), and whether the reference answer's keys reached the model
from any section (`keys`), then the misses with what came instead.
`dev` (the training guide questions and 200 generated key questions) is
what retrieval is tuned on; `eval` (`chat-eval.jsonl`) is held out. The
index is built with the configured `[router.embeddings]`, so run it at
work with the bundled embedder and at home with yours. Measured
2026-11-04 on `eval` (34 questions; in brackets the 23 the question index
holds no paraphrase of), at 700 tokens:

| Embedder | | 6.3.1 | now |
|---|---|---|---|
| nomic-embed-text (aalpaca) | recall | 41% (52%) | 74% (78%) |
| | no excerpt | 8 | 0 |
| | keys | 47% (57%) | 56% (61%) |
| BGE-small (bundled) | recall | 41% (48%) | 79% (87%) |
| | no excerpt | 8 | 0 |
| | keys | 50% (61%) | 62% (70%) |

The recall bar is 85%: BGE-small reaches it on the 23, nomic does not
yet. `help` stays opt-in until the chat's rating passes.

**Chat and tests** (6.3) are rated the same way, through the chat's own
turn (the local agent gets its excerpts, Copilot the whole reference):

```sh
kludge slm eval --set chat  --agent local --agent copilot   # docs/slm/chat-eval.jsonl
kludge slm eval --set tests --agent local --agent copilot   # docs/slm/tests-eval.jsonl
```

- `chat`: you see the question, the reference answer and where it comes
  from; "not in kludge" questions are right when the answer says so. The
  summary is split by kind (`kludge` / `absent`).
- `tests`: each function is sent as the selection with "write unit tests
  for this"; for Python you also see whether the tests ran green
  (`pytest`, when it is installed) - information, not a score.
- An agent without the `help` role answers without the reference, as in
  the chat.

### v4: help scored automatically, and the PR set (7.2)

`docs/plans/local-model-v4.md`. The help sets have a known answer, so they
are scored without a rater:

```sh
kludge slm eval --set chat   --agent local --agent copilot --no-rate   # docs/slm/chat-eval.jsonl (60)
kludge slm eval --set tools  --agent local --no-rate                   # docs/slm/tools-eval.jsonl (60)
kludge slm eval --set absent --agent local --no-rate                   # docs/slm/absent-eval.jsonl (20)
```

Every answer gets one label, printed per agent and per kind (`kludge`,
each tool, `absent`) and written per draft into the eval JSON:

| Label | When |
|---|---|
| `correct` | it names every key the item requires and no key that the item's source section, the fixed prompt and the gold answer lack; an absent item: the refusal |
| `wrong_key` | every key is grounded, but a required one is missing (an absent item: an answer where the refusal belongs) |
| `invented` | a key that is nowhere in those |
| `refused` | the refusal on an answerable item |

An item's `"required": [...]` lists the keys or commands that answer
its question (each a whole key of its gold answer; every answerable item
of `chat-eval.jsonl` and `tools-eval.jsonl` has one, absent items none);
the gold answer's other keys are optional but still grounded, so naming
a grounded extra key is fine - `invented` is the hard failure. An item
without the list requires all of its gold answer's keys.

Keys compare after the notation is normalised: `<leader> f` = `Space f`,
`Ctrl+R` = `ctrl-r` = `C-r`, `S-Tab` = `shift+tab`, `Return` = `Enter`, case
and spacing of named keys; a letter keeps its case (`G` is not `g`), and
`s/u` is either key. The blind sheet is still shown and written, second.

**Training data** (`kludge slm dataset --set chat`):
- `--n` (800) counts every item: the file items (guides, tools train,
  absent train) come first and the generated key items fill what is left;
  an `--n` the files already fill writes no key item and says so (`slm
  dataset: --n <n> leaves no room for key items (the files hold <count>);
  raise --n`);
- an answerable item never trains the refusal (`--no-refuse-answerable`,
  the default; `--refuse-answerable` / `--keep-miss` is v3's rule);
- `--absent-train docs/slm/absent-train.jsonl` adds 80 questions about
  features no tool has, answered with the refusal over their real excerpts;
- with `[[chat.help_docs]]`, `docs/slm/chat-train-tools.jsonl` (300 items,
  100 a tool) joins, retrieved from the tools' docs under the live prompt;
- `--emit-prompts p.jsonl` writes each line's exact prompt for gold
  writing, `--gold g.jsonl` (`{"id", "answer"}`) fills the targets (one
  naming a key its excerpts lack is refused and logged);
- a line whose target does not score `correct` against its own excerpts is
  never written (the manifest's `dropped_by_score`).

**GitHub comments** (`--set pr`): PR descriptions and review comments from
the history of your repos, built with the Git tab's own prompt builders:

```sh
kludge slm dataset --set pr --all --emit-prompts pr-prompts.jsonl   # release + 1-15 commit ranges
kludge slm dataset --set pr --all --gold pr-gold.jsonl              # the targets filled
kludge slm eval --set pr --agent local --agent copilot --agent reference --gold pr-gold.jsonl
```

- Release ranges (`vPREV..vX`) take `CHANGELOG.md`'s `## [X.Y.Z]` section
  as the description target (masked); commit ranges take gold.
- Commit ranges are `--ranges` (400) seeded windows a repo of 1 to 15
  first-parent commits, mostly 1-3 (a single commit is a small PR); a
  repeated commit set and a change of only docs, CHANGELOGs or lockfiles
  are dropped, and a repo stops once its small and mid ranges give
  `--max-items` (150) items. The manifest's `per_repo` counts what each
  repo's candidates became.
- Each range is bucketed: small (<= 150 changed lines), mid (<=
  `max_change_lines`), large (routing examples only, `large.jsonl`). The
  eval holds `--holdout` (20) small and 20 mid ranges per kind, newest
  first across the repos; no train range shares a commit with one.
  `eval-ranges.jsonl` pins them (`--eval-ranges` on the next build).
- `eval --set pr` reports per agent and bucket the share of drafts with no
  ungrounded file or identifier, and the catch rate: a later commit (within
  `--catch-releases` (3) releases or `--catch-commits` (40) commits,
  whichever reaches further) that says `fix` and changes code lines the
  range wrote is a catch when the review
  names that file and the fix. `reference` is the gold answer, rated blind
  next to the models.

**One LoRA over all four sources** (`scripts/slm/build-model.sh`):

```sh
scripts/slm/build-model.sh --fuse-best --iters 800 \
    --base ~/.kludge/slm/base/llama3.2-3b-instruct --license <Meta's LICENSE> \
    --data ~/.kludge/slm/data/<stamp> --data ~/.kludge/slm/data/<stamp>-chat --data ~/.kludge/slm/data/<stamp>-pr \
    --mix commits=1,chat=1,pr=2,absent=1 --out ~/.kludge/slm/out/llama3.2-3b-v4
```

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

`kludge slm bench --model <gguf> --set chat --budgets 400,700,1000` times
the chat turn instead: first words and the whole answer (p50 / p95), the
prompt tokens per turn (fixed and new), retrieval, the cold costs.

## 7. Roll back

Remove `"commit"` / `"pr_comment"` from the `local` agent's roles (or
delete the agent) and `kludge config edit` saves it: the next draft goes
to Copilot. The model file can stay; with no local turn it is never
loaded. To drop the feature from a build: `--no-default-features`.

Chat questions are back on Copilot the same way: remove `"help"` from the
`local` agent's roles.

## Reference: `[router.local]`

| Key | Default | Meaning |
|---|---|---|
| `model` | `llama3.2-3b-v3` | directory under `~/.kludge/models/llm/` (the default falls back to an installed `llama3.2-3b-v2` while v3 is missing) |
| `path` | `""` | a GGUF to use instead |
| `release_repo` / `release_tag` | `dhishumb/kludge` / `models-v3` | where `fetch-models --llm` downloads from |
| `release_asset` | `["llama3.2-3b-v3.tar.gz"]` | the asset file(s), in order |
| `sha256` | `ca7e0381...240c` | of the whole asset (also checked by `--from`) |
| `idle_unload_minutes` | 15 | drop the model after this long unused (0 = keep) |
| `max_tokens` | 512 | longest reply |
| `ctx` | 8192 | prompt + reply window, tokens |
| `threads` | 0 | CPU threads (0 = one per core) |
| `compute` | `auto` | `auto` / `metal` / `cpu` |
| `max_change_lines` | 400 | size routing: pass the local agent over above this many changed lines (also the PR sets' mid bucket); reads `max_changed_lines` too |
| `max_prompt_tokens` | 2500 | a local chat turn over this (chars / 4) goes to `[router] fallback` |
| `pr_guard` | true | a local PR draft naming a file or identifier the diff lacks is re-drafted by the next holder |
| `commit_budget` | 400 | diff lines in the local agent's commit prompt |
| `chat_budget_tokens` | 700 | the excerpts a retrieved chat turn carries (characters / 3.5) |
| `chat_rag_tokens` | 0 | code RAG for a local chat turn (0 = none) |

An agent's own `help = "full" | "retrieved" | "search"` picks how a
`help`-role agent gets the key reference (default: `search` for `kind =
"local"` - the key search answers, no model - and `full` for every other
kind).
