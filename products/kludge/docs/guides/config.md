# Config (the `config` document)

kludge's config is not a file. It lives in the embedded database
(`~/.kludge/kludge.db`) as TOML documents, one row each, with the last 20
versions of every document kept:

| Document | What |
| --- | --- |
| `config` | This page: chat, router, agents, editor, git, ... |
| `keymaps` | Additive global keymap entries |
| `debug` | DAP `[[launch]]` entries |
| `rules` | User-level coder rules |
| `profile:<name>` | A config overlay (see `[profile]` below); the Settings tab shows it as `overlay:<name>` |

The server owns the documents and parses them at start; reload at
runtime with **`!reload`** in chat. The text is stored verbatim, so
comments and ordering survive.

## Change a setting

You want to change a setting. Press `<leader> <leader> s` for the
Settings tab, which edits every document as a property grid or as raw
TOML, validates before it saves, reloads every terminal on save and
restores earlier versions ([settings.md](settings.md)). Or run `kludge
config edit` (the Settings tab when a server runs, else `$VISUAL` /
`$EDITOR` on a copy). A save reloads every session; `!reload` re-reads by
hand.

```sh
kludge config list                   # documents, last saved (UTC), size, history depth
kludge config edit [doc]             # the Settings tab (server running), else $VISUAL / $EDITOR on a copy
kludge config export [doc] > f.toml  # default doc: config
kludge config export --defaults [doc]  # the built-in text: every key, its default, a few words
kludge config import <doc> f.toml    # `-` reads stdin
```

`import` and `edit` validate with the document's real parser (a type
error such as `tab_width = "x"` is refused and nothing is saved). With
a server running they save through it and it reloads at once, so every
attached terminal sees the change; without one they write the database
directly.

## Bundles

`kludge config bundle` moves a whole setup between machines in one
TOML file: every config document, every overlay, every profile (both
parts, secret flags kept) and, with `--http`, the HTTP collections.

```sh
kludge config bundle export setup.toml          # `-` writes stdout; the file is 0600
kludge config bundle export setup.toml --http   # + the HTTP collections
kludge config bundle import setup.toml          # --merge (the default)
kludge config bundle import setup.toml --replace
kludge config bundle import setup.toml --only profiles   # or config / http
```

**The file holds your secrets in plain text** (tokens, passwords); its
header says so. Keep it out of git. The format:

```toml
# kludge config bundle - `kludge config bundle import <file>` restores it.
# Written 2026-09-30 12:22:40 UTC by kludge: 3 document(s), 2 profile(s).
# WARNING: every profile's values are in this file IN PLAIN TEXT,
# secrets included (tokens, passwords). Keep it private.

kludge_bundle = 1

[docs]
config = """
[editor]
tab_width = 4 # four
"""
"profile:work" = """
[editor]
tab_width = 8
"""

[[profiles]]
name = "dev"

[[profiles.http]]
key = "API_TOKEN"
value = "t0ken"
secret = true

[[profiles.env]]
key = "RUST_LOG"
value = "debug"
secret = false

[http]            # only with --http: collection name -> its JSON
api = """{ "name": "api", "requests": [ ... ] }"""
```

**Import rules.** Everything is checked first: each document with its
real parser, profile names and var keys, each collection's JSON. One
bad entry refuses the whole bundle, naming it (`bundle not imported:
document `config`: line 3: invalid type ...`), and nothing is saved.
Then:

| | `--merge` (default) | `--replace` |
| --- | --- | --- |
| Documents in the bundle | replace the stored text (history kept) | same |
| Documents not in it | left alone | removed (their text goes to history) |
| Profiles in the bundle | merged key by key per part: the bundle's value and secret flag win, local keys it lacks stay | replaced: the bundle's vars, in order (the cookie jar stays) |
| Profiles not in it | left alone | removed (history keeps them) |
| Collections (`[http]`) | added / replaced by name | same, and the ones not in it removed - only when the bundle has an `[http]` table |

`--only config|profiles|http` checks and writes that part alone. The
summary is one line per thing touched (`config: replaced (+3 -1
lines)`, `profile dev: merged (http +1 ~0 =2, env +0 ~1 =3)`,
`collection api: added (4 request(s))`) and a total. With a server
running the import goes through it, which reloads the config once so
every terminal follows. Cookie jars are not exported.

**Load order**, per document: an override file (below) -> the stored
row -> the built-in default. Defaults are never written as rows (a
fresh store is empty, and `kludge config export` / `edit` start from
the built-in text), so a later release's new defaults reach every
document you never saved.

**Every key, whatever you saved.** The built-in `config` text lists
every key kludge accepts, each with its default and a few words, live or
commented; keys that parse but do nothing yet are marked "accepted,
currently no effect". A saved document is never rewritten when a
release adds keys, so `kludge config export` shows only what you saved;
`kludge config export --defaults [doc]` always prints the full built-in
text of `config`, `keymaps`, `debug` or `rules` (an overlay's keys are
`config`'s), and the Settings tab's title says so over a saved document.

**What applies live on `!reload`:** the chat's agents, router and
coder config; `[ui]` overlay background and `tab_bar`; keymaps; `[editor]`
leader, which-key delay, line numbers, fold gutter and decorations (editor
tabs re-read them; a `:set` override is replaced); `[git] repos` (the
Git tab rescans); debug launch configurations; user rules; and a changed
`[router.embeddings]` (the server swaps its embedder). The `[ui] tabs`
order is read when a session starts, and LSP registrations when a file is
opened.

For a guided first-time setup, run `kludge init`: it walks profile name,
embedding backend and an optional bundled-model download, and saves a
sensible config without hand-editing. See [`init`](#init) below.

## Top-level structure

```toml
[profile]   # which config overlay to merge
[chat]      # chat-pane behavior
[router]    # how prompts get routed to agents
[router.embeddings]   # the embedder: routing, search, notes, the index
[router.local]        # the in-process model (local-model.md)
[[agents]]  # one block per agent
[routes]    # rule-router conditions -> agent name lists
[coder]     # the !agent loop and the code index
[editor]    # editor tab, plus the detached-session cache shed
[lsp]       # language-server lifecycle
[search]    # workspace search modal: Ask agent, exclusions, RAG budget
[ui]        # overlay background, tab order, quit confirm, update check
[files]     # the Files tab: trash, starting sort
[explorer]  # the Files preview's image protocol
[git]       # repos to scan, custom commands
[http]      # the HTTP tab
[cloud]     # the Cloud tab
[notes]     # the Notes tab: vault, trash, templates
[network]   # proxy, CA bundle, headers for model and embedder calls
[policy]    # which agent and model fills a role
[profiles]  # the profile (KEY=value set) a session starts on
```

## `[profile]`

The **config overlay** selector. Not to be confused with `[profiles]`
below (the `KEY=value` sets): an overlay is a partial config document.

| Setting | Type   | Default | Effect                                                          |
| -------- | ------ | ------- | --------------------------------------------------------------- |
| `active` | string | `""`    | Overlay to merge: the `profile:<active>` document (`overlay:<active>` in the Settings tab) is deep-merged on top of `config` at load (tables key-wise, scalars and arrays replaced). `$KLUDGE_PROFILE` wins. Empty = none |
| `dir`    | string | `""`    | Set to read overlays from `<dir>/<name>.toml` files instead of the store |

A missing or unparsable overlay is a warning in the chat; the base
still loads. Save an overlay with `kludge config import profile:work
work.toml` (or `kludge init` with a profile name).

## `[chat]`

| Setting | Type   | Default        | Effect                                                  |
| -------------------- | ------ | -------------- | ------------------------------------------------------- |
| `default_routing`    | string | `"auto"`       | `"auto"` · `"broadcast"` · `"<agent name>"`             |
| `attach_active_tab`  | bool   | `true`         | Attach the active tab's `ChatContext` to each prompt    |
| `max_tokens`         | int    | `4096`         | Accepted, currently no effect                           |
| `plan_temperature`   | float  | `0.2`          | Accepted, currently no effect                           |
| `broadcast_strategy` | string | `"first-good"` | `"first-good"` · `"vote"` · `"none"`                    |
| `broadcast_threshold`| float  | `0.5`          | Minimum plan confidence for first-good                  |
| `rag_top_k`          | int    | `3`            | Code-index hits attached to a `help` agent's turn (0 = no RAG) |
| `rag_budget_tokens`  | int    | `2000`         | Cap on that attachment in estimated tokens (chars / 3.5, headers included): it stops before the chunk that would pass it; `0` = no cap |
| `rag_recency_weight` | float  | `0.25`         | How much a recently modified file is lifted, blended on top of the hybrid (fused) rank |
| `rag_recency_half_life_days` | float | `14.0` | Half-life of that boost; `0` turns it off |
| `design_budget_tokens` | int  | `4000`         | Cap on `!design`'s pack (`0` = no cap) |
| `why_explain_budget_tokens` | int | `2000`    | Cap on `!why --explain`'s pack |
| `design_agent`       | string | `""`           | The agent `!design` asks; empty = routed like any turn |
| `[[chat.help_docs]]` | tables | none           | Other tools' docs a `help = "retrieved"` agent also answers from ([local-model.md](local-model.md)) |

`rag_top_k` and `rag_budget_tokens` are sized for an 8k-token agent
window: three item-shaped chunks and room for the question and the
answer. See [indexing.md](indexing.md#rag-for-chat-turns).

## `[router]`

| Setting | Type   | Default   | Effect                                                |
| --------- | ------ | --------- | ----------------------------------------------------- |
| `mode`    | string | `"rules"` | `"rules"` · `"embeddings"`                            |
| `fallback`| string | `"ollama"`| Agent to fall back to on timeout / no-match; must exist in `[[agents]]` |

## `[router.embeddings]`

The one embedder: agent routing (`mode = "embeddings"`), the code index,
search, notes and the `?` modal's related keys all use it.

| Setting      | Type   | Default                    | Effect                                            |
| ------------ | ------ | -------------------------- | ------------------------------------------------- |
| `backend`    | string | `"ollama"`                 | `"ollama"`, `"openai_compat"` (OpenAI, Azure, Voyage, vLLM), `"bundled"` (in-process ONNX, no network) or `"disabled"` |
| `endpoint`   | string | `"http://localhost:11434"` | Ollama URL (`ollama` only)                        |
| `model`      | string | `"nomic-embed-text"`       | Ollama tag, OpenAI-compatible model id, or the bundled model's directory name (`bge-small-en-v1.5`) |
| `timeout_ms` | int    | `1500`                     | Per-call timeout; on a miss the router falls back |
| `top_k`      | int    | `1`                        | Number of agents the router picks                 |
| `idle_unload_minutes` | int | `5`                     | `bundled` only: drop the in-process model after this many idle minutes; `0` keeps it |
| `threads`    | int    | `4`                        | `bundled` only: ONNX Runtime threads; `0` = one per core |

`[router.embeddings.openai_compat]` (`endpoint`, `auth_header`
`"bearer"` or `"api_key"`, `api_key_env`, `api_key`, `api_version`,
`deployment`) configures the OpenAI-compatible backend, and
`[router.embeddings.bundled]` (`model_dir`, default `$KLUDGE_MODELS_DIR`
else `~/.klugutils/data/kludge/models`) the bundled one; its `auto_fetch`
is accepted, currently no effect (nothing downloads by itself). A `[router.embeddings.network]`
block overrides `[network]` for the embedder.

The `bundled` model is never loaded at startup. The first call that needs
it (a semantic search, `!search`, `!index`, `!agent`, embeddings routing)
loads it on a worker thread, and an idle check unloads it again. The `?`
help modal's semantic pass only runs while it is already loaded.

With the default Ollama backend, run `ollama serve` and `ollama pull
nomic-embed-text`. At work, run `kludge fetch-models` for the bundled
model. On any HTTP error or timeout the router falls back to `rules` and
tags the explanation `embeddings unavailable -> ...`.

## Changing the embedding model

Vectors from one model can't be searched with another's: a store whose
notes were embedded with `nomic-embed-text` (768 numbers each) finds
nothing with `bge-small-en-v1.5` (384), and two models of the same size
rank garbage. kludge records which model wrote each vector table, and
the server re-embeds a table another model wrote **by itself**, in the
background (no terminal needs to be attached): at start, after a save that
changed `[router.embeddings]` (no restart: the running server swaps its
embedder), and once the model becomes available. The notes are re-embedded from their text and
swapped in one step (none is ever lost); the code index re-runs every
root (`index: re-embedding (1/3)` on the status row). Meanwhile a
search says `re-embedding for <model>: n/m`.

To check by hand:

```sh
kludge embeddings check          # the embedder, a probe, every table, a verdict
kludge server status             # embeddings: bundled bge-small-en-v1.5 (384-dim), resident
                                 #   notes/items  3 rows  768-dim  nomic-embed-text  re-embedding 1/3
                                 #   coder/index/chunks  75 rows  384-dim  bge-small-en-v1.5  re-embedding 75/302
                                 # index: re-embedding (1/1 repos, 75/302 chunks)
kludge server status --json      # the same as one JSON object
kludge db list                   # each vector table's size and model (and a rebuild's progress)
```

`kludge embeddings check` exits 1 on a failure or a mismatch and prints
the fix in one line: `kludge fetch-models` when the bundled model's
files are missing (a running server finds them on its next search - it
looks again every 30 s), a config edit when the backend is off, or the
server's own re-embed. A model that failed to load is tried again on
the next use a minute later. When a server is running it is asked
first: while it re-embeds, the table reads `re-embedding n/m`, the
verdict is `verdict: re-embedding by the server: n/m`, there is no fix
and the exit is 0 - nothing for you to do. With no server the same
store is a `MISMATCH` with the fix (start the server), exit 1.

The code index is rebuilt rather than swapped: its chunks are dropped
and every root runs again. The rows it held are recorded first, so the
progress (`75/302`) survives a restart - a server restarted mid-way
picks up the roots left - and until the last root is done the table is
`re-embedding`, never `ok` (listed with 0 rows and `-` for the
dimension while it is dropped).

### The JSON shapes

A table row, in `kludge embeddings check --json`'s `tables` and `kludge
server status --json`'s:

```json
{"table": "coder/index/chunks", "rows": 75, "dim": 384,
 "model": "bge-small-en-v1.5", "backend": "bundled",
 "verdict": "reembedding", "detail": "rebuilt for bge-small-en-v1.5",
 "state": null, "progress": {"done": 75, "total": 302}}
```

`verdict` is `ok`, `empty`, `unknown`, `mismatch` (`detail` says why,
`state` is the server's `queued` / `waiting: <why>`, or `null` with no
server) or `reembedding` (`progress` the rows written of the rows there
were; `dim` is `null` while the table is dropped). `kludge embeddings
check --json` is `{embedder: {backend, model, dim}, probe: {ok, dim, ms,
error}, tables: [...], verdict: "ok" | "failed" | "mismatch" |
"reembedding", fix: <one line> | null, server: <a running server was
asked>}`.

`kludge server status --json`:

```json
{"server": {"pid": 4242, "version": "8.6.1", "protocol": 19},
 "sessions": {"attached": 1, "detached": 0, "list": [{"id": 1, "cwd": "/src/app", "active_tab": "Editor",
              "attached": true, "age_secs": 90, "buffers": 2, "built_tabs": ["editor"]}]},
 "embeddings": {"backend": "bundled", "model": "bge-small-en-v1.5", "dim": 384,
                "state": "resident", "last_used_secs": 4},
 "tables": [{"table": "coder/index/chunks", "verdict": "reembedding", "...": "..."}],
 "reembed": {"running": true, "table": "coder/index/chunks", "model": "bge-small-en-v1.5",
             "done": 75, "total": 302, "state": "running"},
 "index": {"state": "reembedding", "roots": 0,
           "detail": "index: re-embedding (1/1 repos, 75/302 chunks)",
           "progress": {"repos_done": 0, "repos_total": 1, "chunks_done": 75, "chunks_total": 302}},
 "llm": {"state": "not_loaded", "model": null, "bytes": null, "compute": null,
         "error": null, "line": "llm: not loaded"},
 "help_docs": null,
 "store": {"path": "/home/u/.kludge/kludge.db", "bytes": 1048576},
 "threads": 23}
```

`reembed` is `null` when nothing converts (`state` `running`, `queued` or
`waiting: <why>` otherwise); `index.state` is `none`, `up_to_date`,
`stale`, `upgrading`, `indexing`, `reindexing`, `reembedding`, `done` or
`waiting`; `llm.state` is `not_loaded`, `loading`, `resident`, `failed`
or `absent` (not in this build). With no server running, `kludge server
status --json` prints `{"server": null}` and exits 1; an unknown flag
is a usage error (exit 2).

## `[[agents]]`

Each `[[agents]]` block declares one agent. Order matters only as a
fallback when the router can't decide. Samples are in [agents.md](agents.md).

| Setting | Type     | Default    | Effect                                                       |
| --------------- | -------- | ---------- | ------------------------------------------------------------ |
| `name`          | string   | (required) | Unique identifier; what `!route` and rules reference         |
| `kind`          | string   | `"echo"`   | `"acp"` (spawn a child, JSON-RPC over stdio), `"ollama"`, `"local"` (in-process model), `"echo"`, or `"azure-oauth"` in a build that includes it |
| `command`       | array    | `[]`       | Argv for `kind = "acp"`. First entry is the binary           |
| `endpoint`      | string?  | Ollama's   | `ollama` only: the server URL (`http://localhost:11434`)     |
| `model`         | string?  | (none)     | `ollama`: the model tag (required). `local`: a model directory name or `.gguf` path overriding `[router.local]` |
| `models`        | tables   | none       | `[[agents.models]]`: the models the agent serves (`id`, `multiplier`, `tier`, `aliases`, `confirm`); `!<agent> <id or alias> <prompt>` picks one. `tier` and `confirm` are only shown by `kludge models` |
| `default_model`, `fallback_model` | string? | none | Accepted, currently no effect (`kludge models` prints them; no turn uses them) |
| `policy`        | table    | none       | `[agents.policy]`: `max_multiplier` refuses a picked model above it (`0.0` = no cap); `prefer_free`, `warn_above`, `daily_budget_units` are accepted, currently no effect |
| `help`          | string?  | by kind    | How a `help`-role agent gets the key reference: `"full"`, `"retrieved"`, `"search"` (the default for `local`) |
| `second_look`, `second_look_guard`, `second_look_mode` | | `3`, `true`, `"force"` | `local` only; see [local-model.md](local-model.md) |
| `roles`         | array    | `[]`       | Free-form tags used by the rule + role tiebreakers           |
| `weight`        | float    | `1.0`      | Multiplied into embedding similarity scores; orders agents of the same role |
| `description`   | string   | `""`       | Free-form blurb embedded by the embeddings router            |
| `system_prompt` | string?  | (none)     | Prepended to every outgoing prompt                           |
| `timeout_ms`    | int      | `0`        | Per-turn timeout in ms; 0 disables. On expiry: cancel + try `router.fallback` once |
| `env`           | table    | `{}`       | Extra env vars for the spawned child, passed exactly as written (no `${VAR}` expansion) |
| `shim`          | string?  | (none)     | Accepted, currently no effect                                |

### Built-in `echo`

Useful for testing the chat plumbing without a real backend. The default
config holds it with `roles = ["debug"]`.

```toml
[[agents]]
name   = "echo"
kind   = "echo"
roles  = ["debug"]
weight = 0.1
```

Removing the echo block is fine; just make sure `[router] fallback`
points at an agent that exists.

### ACP example

```toml
[[agents]]
name        = "claude"
kind        = "acp"
command     = ["claude-code-acp"]
roles       = ["plan", "review", "long-context"]
description = "long-context plan/review specialist"
weight      = 1.0
timeout_ms  = 30000
system_prompt = "Wrap structured plans in <plan>...</plan> JSON."
```

The `command` binary must speak ACP (JSON-RPC 2.0 over stdio,
newline-delimited: one JSON message per line) and accept `initialize` /
`session/new` / `session/prompt` / `session/cancel`.

## `[routes]`

Used by `router.mode = "rules"`. Each entry is `<rule key> = [agent
names...]`. Rule keys are comma-separated `<kind>:<value>` conditions —
**all** must match for the rule to fire. Rules are tried in alphabetical
order of their key, and the first with an agent that exists in
`[[agents]]` wins. Conditions may be written in any order, so name the
more specific rule to sort first (`ext:rs,tab:files` before `tab:files`).
A condition with no `kind:` never matches.

| Condition kind       | Matches if…                                                |
| -------------------- | ---------------------------------------------------------- |
| `tab:<name>`         | active tab's `ChatContext.kind` == name (`files`, `http`, …) |
| `ext:<ext>`          | any attachment's file extension equals `ext`               |
| `contains:<word>`    | prompt (lowercased) contains the word                      |
| `role:<name>`        | reserved tag-only condition (always matches today)         |

```toml
[routes]
"ext:rs,tab:files"   = ["aider", "claude"]
"tab:http"           = ["claude"]
"contains:explain"   = ["claude"]
"contains:fix"       = ["aider", "ollama"]
```

If no rule matches, the router falls back to a role heuristic
(`fix`/`bug` → `edit` agents, `explain`/`review` → `review/plan`, …),
then to `[router] fallback`, then the first agent in the list.

## `[coder]`

Coding-agent layer settings (indexing, planner / coder / reviewer roles,
test runner, iteration limits). See the [coder guide](coder.md) for usage.

| Setting | Type   | Default | Effect                                                |
| -------------- | ------ | ------- | ----------------------------------------------------- |
| `enabled`      | bool   | `true`  | Accepted, currently no effect                         |
| `auto_index`   | bool   | `true`  | The Editor indexes a project (a folder with `.git` / `.kludge` / `.hg` / `.svn`) the first time it opens a file in it; a file outside any project is never indexed. `!index` / `kludge kg index` work either way |
| `top_k`        | int    | `6`     | Retrieval count for the decomposer and `!search`      |
| `step_top_k`   | int    | `3`     | Focused retrieval per step                            |
| `plan_budget_tokens` | int | `2500` | Cap on the planner's retrieved context (`0` = no cap) |
| `step_budget_tokens` | int | `1500` | The same cap for each step's prompt                   |
| `multihop_retrieval` | bool | `true` | Read and ignored: every search is hybrid           |

`top_k` / `step_top_k` keep the planner and step prompts inside an
8k-token window.

### `[coder.roles]`

Each role falls back to the chat default routing if unset.

| Setting | Type    | Effect                                       |
| ---------- | ------- | -------------------------------------------- |
| `planner`  | string? | Agent that decomposes utterances             |
| `coder`    | string? | Agent that writes code                       |
| `reviewer` | string? | Agent that reviews diffs (advisory)          |

### `[coder.index]`

| Setting | Type     | Default                                                             | Effect |
| ------------------- | -------- | ------------------------------------------------------------------- | ------ |
| `chunk_lines`       | int      | `80`                                                                | Window size |
| `chunk_overlap`     | int      | `16`                                                                | Overlap between adjacent windows |
| `respect_gitignore` | bool     | `true`                                                              | Honor `.gitignore` during the walk |
| `max_file_bytes`    | int      | `1000000`                                                           | Skip files larger than this |
| `exclude`           | array    | `["target/", "node_modules/", ".git/", "dist/", "build/", ".kludge/"]` | Gitignore-syntax patterns to skip, on top of a built-in list of lock files, vendored code and caches that always applies ([indexing.md](indexing.md#what-gets-indexed)); `!pattern` re-includes |
| `max_dir_map_lines` | int      | `150`                                                               | Layout lines in the `!agent` planner prompt (`0` = all) |
| `max_dir_map_chat_lines` | int | `1000`                                                              | Lines `!tree` prints (`0` = all) |
| `roots`             | array    | `[]`                                                                | Roots `!index --all` / `kludge kg index --all` cover besides the indexed ones (absolute, `~/` allowed) |
| `watch_git`         | bool     | `true`                                                              | Re-index a root when its checked-out branch moves (checked every 30 s) |

The embedding model is read from `[router.embeddings]`; see
[indexing.md](indexing.md).

### `[coder.test]`

Auto-detected from project markers when `command` is empty:
`Cargo.toml` → `["cargo","check"]`,
`package.json` → `["npm","test"]`,
`pyproject.toml` → `["pytest"]`,
`go.mod` → `["go","test","./..."]`.

| Setting | Type    | Default | Effect                                          |
| ------------- | ------- | ------- | ----------------------------------------------- |
| `command`     | array   | `[]`    | Override the auto-detected command              |
| `timeout_ms`  | int     | `120000`| Accepted, currently no effect (nothing times the run out) |

### `[coder.ship]`

For `!ship` and the Git tab's ship pipeline ([coder.md](coder.md)).

| Setting      | Type   | Effect |
| ------------ | ------ | ------ |
| `test`, `format`, `pre_commit` | array | Override the detected command; an empty array skips the step |
| `draft_agent` | string | The agent that drafts the pipeline's commit message and PR text; unset, the default agent |

`mode`, `llm_derive_profile`, `llm_derive_timeout_ms` and
`prompt_template` are accepted and do nothing.

### `[coder.iteration]`

| Setting | Type    | Default | Effect                                              |
| ---------------------- | ------- | ------- | --------------------------------------------------- |
| `max_steps_total`      | int     | `12`    | Cap on decomposed steps                             |
| `max_retries_per_step` | int     | `3`     | Retries on test-failure feedback                    |
| `fail_open`            | bool    | `true`  | Continue past a step that exhausts retries (logged) |

## `[editor]`

| Setting | Type     | Default      | Effect                                                             |
| --------------------- | -------- | ------------ | ------------------------------------------------------------------ |
| `leader`              | string   | `"space"`    | The leader key: the prefix of every chord, in every tab             |
| `which_key_delay_ms`  | int      | `300`        | Pause after a chord prefix before the which-key sheet opens; `0` opens it at once |
| `note_links`          | bool     | `false`      | Show `2 notes` after a definition line that notes link               |
| `line_numbers`        | string   | `"absolute"` | `"absolute"` / `"relative"` / `"off"`                               |
| `render_whitespace`   | string   | `"boundary"` | `none` / `boundary` / `trailing` / `selection` / `all`              |
| `indent_guides`       | bool     | `true`       | `│` guides in leading whitespace                                    |
| `unicode_whitespace_glyphs` | bool | `false`  | `·` / `→` for whitespace instead of ASCII `.` / `>` — off because they are ambiguous-width and shift borders in some terminals |
| `indent_width`        | string   | `"auto"`     | `"auto"` (first indented line decides) or a column count            |
| `cursor_line`         | bool     | `true`       | Band the cursor's row in the focused pane                           |
| `trailing_whitespace` | bool     | `true`       | Dark-red tint on trailing runs                                      |
| `bracket_pairs`       | bool     | `true`       | Colour `()[]{}` by depth; the cursor's pair is bold + underlined    |
| `rulers`              | int list | `[]`         | Ruler columns to tint; `[]` disables                                |
| `tab_width`           | int      | `2`          | Cells a tab occupies (matches edtui's own default; VS Code users may prefer 4) |
| `wrap`                | bool     | `true`       | Wrap long lines instead of scrolling horizontally                   |
| `fold_gutter`         | bool     | `true`       | `+` closed / `-` open fold markers left of the line numbers (folding keys work either way) |
| `detached_shed_minutes` | int    | `5`          | Minutes a session may sit with no terminal attached before its tabs drop their render caches (syntax spans, bracket tables, the Files preview, the search modal); they rebuild on the first frame after `kludge --attach`. `0` = never |
| `auto_indent` / `auto_pairs` | bool | `true` | Indent on `Enter` / `o` / `O`; insert closers. The Editor reads these; every other editable box keeps both on |
| `format_on_save`      | bool / ext list | `false` | LSP formatting after `:w`: `true`, `false` or `["rs", "py"]` |
| `inlay_hints`         | bool     | `true`       | Ask the language server for inlay hints and draw them dim after the line (`<leader> r h` toggles) |
| `diagnostic_text`     | string   | `"eol"`      | `"eol"`: the line's first diagnostic dim after it; `"off"` (`<leader> r v` toggles) |
| `git_signs`           | bool     | `true`       | Git signs in the gutter (`+ ~ _`) and the `<leader> g` hunk keys |
| `scrolloff`           | int      | `4`          | Rows kept between the cursor and the pane's top / bottom (`:set so=N`) |
| `trim_trailing`       | bool     | `false`      | Trim trailing whitespace on `:w` (`:set tt`); an `.editorconfig` setting wins |
| `large_file_kb`       | int      | `2048`       | Files over this open plain: no syntax, LSP, inlay hints, git signs, folds or bracket colours (`:set lsp` re-enables); `0` = never |
| `theme`               | string   | `"dracula"`  | Syntax colours: `dracula`, `github-dark`, `github-light`, `solarized-dark`, `solarized-light`, `gruvbox-dark`, another bat theme name, or a `.tmTheme` path (`:colorscheme` for the session) |
| `editorconfig`        | bool     | `true`       | Apply `.editorconfig` files (indent, tab width, line endings, final newline, trailing whitespace) |
| `breakindent`         | bool     | `true`       | Wrapped lines continue at their indent (`:set nobri`) |
| `cursor_column`       | bool     | `false`      | Band the cursor's column (`:set cuc`) |
| `textwidth`           | int      | `80`         | `gq` reflows to this width |
| `debug_panel_height`  | int      | `14`         | Rows the debug panel opens with (at least 6); `=` / `-` in a focused panel pane change it for the session |

The background tints (cursor line `Indexed(236)`, trailing whitespace
`Indexed(52)`, rulers and indent guides `Indexed(235)`, the cursor's
block's guide `Indexed(237)`) are **picked for a dark
terminal**. On a light theme, set the ones you don't want to `false`;
there is no colour table yet.

`render_whitespace` and `indent_width` warn at load time when the value
isn't recognised and fall back to `boundary` / `auto`. Every key has a
runtime `:set` equivalent — see the [Editor tab
guide](editor.md).

## `[lsp]`

| Setting | Type | Default | Effect |
| ----------------------- | ---- | ------- | ------ |
| `idle_shutdown_minutes` | int  | `10`    | Stop a language server (one per language and project root) once no session has had a file of it open for this long; opening a file starts it again, and its diagnostics come back as usual. `0` keeps servers for the life of the kludge server |

A server with any file open is never stopped. The check runs every 30
seconds, so a server stops up to half a minute after the interval.

## `[search]`

The workspace search modal (`<leader> f` / `<leader> /` / `F3`).

| Setting | Type     | Default | Effect |
| ----------- | -------- | ------- | ------ |
| `ask_agent` | string   | `""`    | The `[[agents]]` entry that answers Ask mode (one-shot, off the chat transcript). Empty = the chat's default agent |
| `exclude`   | [string] | `[]`    | Paths the modal's Files and Text modes and `!index` skip, on top of `.gitignore`. Gitignore syntax relative to the root being searched: `target/` is any directory named target, `/build` only the root's, `*.lock` any lock file, `!keep.lock` re-includes |
| `rag_budget_tokens` | int | `0` | The token budget the RAG and Ask modes pack the code graph's neighbourhood to when the modal opens; `=` / `-` in RAG's rows change it by 500 for that open only. `0` = `[chat] rag_budget_tokens` |

```toml
[search]
exclude = ["target/", "*.lock", "node_modules/"]
```

The shipped config carries that line commented out. A repository can
add its own patterns in `.kludge/search-ignore` (same syntax, one per
line) — it applies whenever that folder is the search root or is being
indexed. A file excluded after it was indexed drops out of the index on
the next `!index` (or `i` in the modal). `!reload` applies a change.

## `[ui]`

| Setting | Type   | Default     | Effect |
| -------------------- | ------ | ----------- | ------ |
| `overlay_background` | string | `"none"` | Background painted under every popup / overlay (help, palette, which-key sheet, search, pickers, completion / hover popups, Git modals and review view, HTTP / Notes popups). `"none"` keeps them on the terminal's own background like the tabs; a `"#rrggbb"` colour (e.g. `"#141620"`) is for transparent terminals, where a popup over the window behind is hard to read |
| `tabs` | list of strings | `["editor", "git", "http", "cloud", "notes", "settings", "files"]` | The tab order: what the digit keys jump to, what `Tab` cycles, and the optional bar. Names are case-insensitive (`explorer` works for `files`) |
| `tab_bar` | bool | `false` | Draw a tab bar across the top. Off: no bar, and a status row at the bottom shows the profile and the tab in front |
| `confirm_quit` | bool | `true` | `q` asks first: a one-line confirm over the bottom row of the tab (`end this session? ...`, or `quit kludge? ...` with `--standalone`). `y` or a second `q` confirms; `Esc` or any other key stays and is not acted on. `false` quits at once |
| `markdown_viewer` | string | `"mdx"` | External markdown viewer: `O` on a markdown file in Files, `O` on a note in Notes (exported to a temp `.md`) and `:preview!` / `<leader> m o` in the Editor run `<viewer> <path>` in your terminal, with the session's profile env; kludge comes back when it exits (a non-zero exit: `mdx exited with an error` on the status line). Words split on spaces (`"glow -p"`). Not on `PATH`: the OS opener (`open` / `xdg-open`), detached, and the status line says `mdx not found: opened with open`. Empty: the OS opener only. A GUI app goes through the opener form (`"open -a Typora"` on macOS), which runs detached. Applies on `!reload` |
| `update_check` | bool | `true` | Once a day per server, on a worker: `git ls-remote --tags` against the install checkout's `origin` (the path `scripts/install.sh` records in `~/.kludge/install.json`). A `vX.Y.Z` newer than the running version puts `vX.Y.Z available: git fetch --tags && git checkout vX.Y.Z && ./scripts/install.sh --upgrade` on the status row until dismissed (F4 > "Dismiss update notice", keymap `update.dismiss`; server-wide, for that version). No network or no remote: nothing shown, one line in the server log. `kludge --check-update` asks now |
| `update_remote` | string | `""` | The remote the update check asks instead (a URL or a path). Empty: the recorded checkout's `origin` |

kludge paints no background anywhere else, so tabs keep the terminal's
own palette. An overlay cleared to the *default* background is
see-through in a transparent terminal and whatever is behind the window
bleeds into its text; the opaque fill keeps it readable. An
unparseable value behaves like `"none"`. `!reload` applies a change.

`tabs` lists tabs by name; tabs you leave out follow in the default
order, so `tabs = ["files"]` just moves Files to the front. An unknown
name is ignored with a load warning (in the chat at start-up and after
`!reload`), and so is `"db"`: the DB browser is the Notes tab's second
view now (`1` / `2` inside Notes). A tab your build doesn't have (an
addon left out with `--no-default-features`) is skipped. The order is
read when a session starts: `!reload` warns about bad names, but the
running sessions keep their order - open a new terminal (or `kludge
--attach` a new session) to see it.

```toml
[ui]
tabs = ["files", "editor", "git"]   # Files first; HTTP, Cloud, Notes, Settings follow
```

## `[files]`

| Setting | Type   | Default  | Effect |
| ------- | ------ | -------- | ------ |
| `trash` | bool   | `true`   | `dd` / `D` move to the OS trash: `~/.Trash` on macOS (the `trash` command when on `PATH`), the XDG trash (`$XDG_DATA_HOME/Trash`, default `~/.local/share/Trash`) elsewhere. `X` is the permanent delete (type `yes`). `false`: `dd` / `D` delete for good too |
| `sort`  | string | `"name"` | The listing's starting sort: `name`, `modified` (newest first), `size` (largest first) or `extension`. Directories always come first; `s` cycles and `S` reverses in the tab. A reload re-applies it only when the value changed |
## `[http]`

| Setting | Type   | Default       | Effect |
| ----------------- | ------ | ------------- | ------ |
| `watch_linked`    | bool   | `false`       | Watch collections linked to a Bruno folder and re-read one when its files change (`R` re-reads either way) |
| `tree_start`      | string | `"collapsed"` | How the collections tree starts: `"collapsed"`, `"open"`, or `"remember"` (as you left it, per collection) |
| `history_body_kb` | int    | `256`         | Each request-history entry keeps its response body up to this many KB, so `Enter` in the history (`'`) reloads the response and `D` diffs against it; `0` keeps none |

The connection settings (timeout, redirects, proxy, TLS verification,
client certificate, CA) are not config: they are reserved keys of the
profile's `[http]` part (`_timeout_ms`, `_client_cert`, `_ca_cert`,
...). See [http.md](http.md#settings).

### `[http.providers]`

The sidebar's providers block ([http.md](http.md#providers)): `Enter`
on a provider fills the body of your one runprovider request (`POST
{{BASE}}/runprovider`, the request whose URL ends in `/runprovider`) in
place. Off while `valkey` or `prefix` is empty; the row says which.
The 5.8 `url` key is gone (the request's own URL is used); a document
that still has it loads, the key ignored.

| Setting | Type   | Default              | Effect |
| ------------------ | ------ | -------------------- | ------ |
| `valkey`           | string | `""`                 | The Valkey connection: a `[manual]` connection's alias (the Cloud tab's Valkey view), an `[aws]` cache by its cache name, `profile`, or a `redis://` / `rediss://` URL. `profile` is the profile's own `VALKEY_URL` / `VALKEY_HOST`, not the Cloud tab's current connection; an ElastiCache entry is named by its cache name, the word before the host on its `[aws]` row. A profile without those keys says so and names its `[aws]` caches; an unknown name lists the connections there are |
| `prefix`           | string | `""`                 | The key prefix the providers live under, e.g. `"adaptv2:dev:"` |
| `schema_field`     | string | `"schema"`           | Where a provider's schema is: the hash field (`HGET <prefix><name> schema`), else the key `<prefix><name>:schema` (then `<prefix><name>/schema`). A JSON Schema gives a generated sample; a plain sample body has its strings blanked |
| `collection`       | string | `"providers"`        | The collection searched first for the runprovider request (after the open request tabs); every other collection is searched after it |
| `header`           | string | `"security_context"` | The collection-level header the runprovider request inherits, as `security_context: {{security_context}}` |
| `security_context` | string | `""`                 | The shared security context: the value of `{{security_context}}` (copied to the runprovider request's collection's variable) |

The security context is a long JSON; keep it in a multi-line literal
string, pasted in the Settings tab's raw mode (`R`) or `kludge config
edit`:

```toml
[http.providers]
valkey = "adapt-dev"
prefix = "adaptv2:dev:"
security_context = '''
{"user": "...", "entitlements": [...]}'''
```

A 200 KB value parses in about 0.7 ms and the Settings grid draws it
cut with `...`. Every save of the `config` document keeps the previous
text in its 20 versions of history, so a 200 KB context costs up to
about 4 MB of `config/history` rows.

## `[cloud]`

| Setting | Type | Default | Effect |
| -------------- | ---- | ------- | ------ |
| `allow_writes` | bool | `false` | Let the Cloud tab put and delete (`P` / `D`: an S3 object, a DynamoDB item). Off, it is read-only and says so when you try; on, every write still asks `y/n`. Applies live on a reload |
| `value_search_max_keys` | int | `2000` | The most keys a Valkey value search scans |
| `lambda_log_lines` | int | `200` | Log lines the Cloud tab fetches for a Lambda |
| `valkey_watch_secs` | integer | `5` | `w` in the Valkey keys watches them: every this many seconds the SCAN runs again and the open value is read again (only while the view is in front). `0` turns the toggle off. Applies live on a reload |

The credentials and endpoints are not config: they come from the active
profile's `env` part (`AWS_REGION`, `AWS_ACCESS_KEY_ID`, ...); Valkey
connections are added in the Cloud tab's Valkey view. See
[cloud.md](cloud.md).

## `[profiles]`

| Setting | Type   | Default   | Effect |
| -------- | ------ | --------- | ------ |
| `active` | string | `"local"` | The profile a **new** session starts on (empty = `local`). Each session then keeps its own: `s` in the Settings tab or `Enter` in the HTTP sidebar's Profiles view switches that terminal only, shown as `profile:<name>` in the status row |

`[env]` is the old name of this table: it still loads (as `[profiles]`)
with the warning `[env] is deprecated: rename it to [profiles] (same
keys)`; when both are present `[profiles]` wins and `[env]` is ignored.

The profiles themselves (`KEY=value` sets in an `[http]` and an `[env]`
part, secrets, `.env` import / export) are not config: they live in
the `env/profiles` table. See [profiles.md](profiles.md).

## `[explorer]`

| Setting | Type | Default | Effect |
| --- | --- | --- | --- |
| `image_protocol` | string | `"auto"` | The Files preview's image protocol: `"auto"` asks the terminal; `"kitty"`, `"sixel"`, `"iterm2"` or `"halfblocks"` force one (use it when detection misfires, as under a multiplexer) |

## `[git]`

| Setting | Type | Default | Effect |
| --- | --- | --- | --- |
| `repos` | array | `[]` | Folders scanned one level down for git repos (the Git tab's repo dropdown); `~/` allowed. Empty: the tab says to set it |
| `[[git.commands]]` | tables | none | Custom keys: `key` (one plain character), `name`, `command` (run with `sh -c` in the repo; `{sha}`, `{branch}`, `{file}` filled in from the pane) and `confirm` (ask `y/N` first). A key that collides with a built-in is reported and skipped |

## `[notes]`

| Setting | Type | Default | Effect |
| --- | --- | --- | --- |
| `vault` | string | `""` | A folder every note is also written to as a markdown file, synced both ways; empty = off |
| `trash_days` | int | `30` | Trashed notes older than this are purged when the tab starts; `0` = never |
| `templates` | string | `"templates"` | The category whose notes are templates |
| `decisions_category` | string | `"decisions"` | The category decision notes are filed under |

## `[network]`

Proxy and TLS for the HTTP calls the CLI makes: `kludge fetch-models`,
`kludge models` and `kludge slm`'s embedder. `[router.embeddings.network]`
(the same keys) is laid over it, and is what the server's embedder reads;
the agents read neither, and there is no per-agent `network` table.

| Setting | Type | Default | Effect |
| --- | --- | --- | --- |
| `proxy` | string | `""` | Proxy URL; empty honours `HTTPS_PROXY` / `HTTP_PROXY` |
| `ca_bundle` | string | `""` | A PEM bundle of extra roots; empty honours `SSL_CERT_FILE` |
| `timeout_ms` | int | `0` | Per-request timeout; `0` = the backend's own |
| `extra_headers` | table | `{}` | Headers added to every request; a value may reference `${VAR}`, which is expanded from the environment |

## `[policy]`

`[policy.roles.<role>]` (`agent`, `model`, an optional `confirm`) is
accepted, currently no effect: nothing routes by it yet.

```toml
[policy.roles.review]
agent = "claude"
model = "opus"
```

## The `keymaps` document

You want your own global key. Edit the `keymaps` document (`kludge config
edit keymaps`) and add lines under `[global]`: `"F2" = "chat.focus"`. It
is additive: the built-in keys always win for plain letters and digits.
Keys may carry `ctrl+` / `alt+` / `shift+` modifiers; an F-key works from
every tab, even where text is typed. The default document binds `ctrl+e`
`g` `h` `l` `n` `t` `y` to the tabs for terminals where Ctrl is free;
delete them under zellij.

| Action | Does |
| --- | --- |
| `help`, `process`, `quit` | The `?` help, the `~` process popup, quit |
| `chat.focus`, `chat.cycle` | Focus the chat input; cycle collapsed, normal, maximized |
| `terminal.cycle` | Show the inline terminal |
| `shell.suspend` | Suspend to `$SHELL` |
| `tab.next`, `tab.prev`, `tab.1` to `tab.9` | Cycle or jump to a tab |
| `tab.editor` `tab.git` `tab.http` `tab.cloud` `tab.notes` `tab.settings` `tab.files` | Bring that tab forward |
| `palette`, `search`, `which_key.pin` | The F4 palette, the search modal, pin the which-key sheet |
| `session.end`, `session.switch`, `profile.pick` | End this session, the switcher, the profile picker |
| `debug.project` | Debug a project: Issei's projects and apps in the Editor (`<leader> d p`) |
| `update.dismiss` | Hide the "vX.Y.Z available" line |

`kludge config export keymaps` shows the document with every default and
comment. Per-tab keys are not remappable.

## Rules (`rules` document + `rules.toml`)

Loaded together with project winning. See the [rules guide](rules.md)
for the full schema.

| Where                                  | Purpose                                |
| -------------------------------------- | -------------------------------------- |
| the `rules` document                   | User defaults across every project     |
| `<repo>/.kludge/rules.toml`            | Per-project rules (a file, checked in) |

## Env var overrides

| Variable               | Effect                                                |
| ---------------------- | ----------------------------------------------------- |
| `KLUDGE_DB_PATH`       | Path to the database file (config included) instead of `~/.kludge/kludge.db` |
| `KLUDGE_CONFIG_PATH`   | An override *file* read instead of the `config` document (missing = defaults). Tests and isolated daemons only. `kludge config export` prints that file then (and says `config: from $KLUDGE_CONFIG_PATH <path>` on stderr), as the three overrides below do for their documents |
| `KLUDGE_DEBUG_CONFIG`  | Same, for the `debug` document                        |
| `KLUDGE_RULES_PATH`    | Same, for the `rules` document                        |
| `KLUDGE_PROFILE`       | Profile to overlay; wins over `[profile] active`      |
| `EDITOR` / `VISUAL`    | Used by Files tab `e` / `:open` to launch your editor |
| `KLUDGE_MODELS_DIR`    | Where the bundled embedding model lives, instead of `~/.kludge/models` |
| `SHELL`                | Your terminal's shell, used by `!` (suspend) and the inline terminal |

## init

```sh
kludge init           # interactive; refuses if `config` holds your changes
kludge init --force   # overwrite (the previous text stays in history)
```

The wizard prompts (defaults in `[brackets]`):

1. Profile name — blank for none; non-empty saves the
   `profile:<name>` document as the embedder overlay and uncomments
   `[profile] active` in the base.
2. Embedding backend — `ollama` (default) · `openai_compat` ·
   `bundled` · `disabled`.
3. (If `bundled`) Model name + optional `kludge fetch-models`
   invocation right now.

It edits the built-in config text minimally, so the commented agent
examples and per-section notes stay readable.

## A session outlives its terminal

kludge has no restore file. A session keeps running on the server after
its terminal closes or crashes: `kludge --list` shows it and `kludge
--attach <id>` returns to it with every tab as you left it. A new session
starts empty in the directory it was opened from.

## Tips

- **Recover from a broken config**: kludge prints `config: <error>` in
  the chat transcript on bad TOML and falls back to defaults. Fix the
  file and `!reload`.
- **Try a new agent without changing the default**: leave
  `default_routing = "auto"` and use `!route <name>` for one session.
- **Quiet down a noisy embedded preview**: set `attach_active_tab =
  false` to stop sending tab context with every prompt.
