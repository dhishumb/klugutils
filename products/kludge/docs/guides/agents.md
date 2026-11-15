# Chat agents and routing - sample config

Reference snippets for the `[[agents]]`, `[router]` and `[routes]`
parts of the `config` document. They used to ship as `examples/` in
the repo and `~/.kludge/*.example/` after install; the config now lives
in the database, so they live here. Paste a block with
`kludge config edit` (or `kludge config export > c.toml`, edit, then
`kludge config import config c.toml`), then `!reload` in the chat pane
if no server applied it for you.

## Agents

Drop-in `[[agents]]` blocks for the `config` document. Each sample below is a
self-contained TOML snippet — paste what you want into your config
(`kludge config edit`) and run `!reload` in the chat pane to pick up the changes.

After a paste, in chat:

```
!reload          # re-read the config documents
!agents          # confirm the new agent shows up
!route <name>    # pin routing for the rest of the session
```

For the full chat / routing / broadcast / coder-loop documentation see
[`chat.md`](chat.md) and
[`coder.md`](coder.md).

### Field reference

```toml
[[agents]]
name        = "claude"          # unique handle used by !route
kind        = "acp"             # "echo" (in-process) | "acp" (stdio JSON-RPC)
command     = ["claude-code-acp"]   # binary + args; first element must be on $PATH
roles       = ["plan", "review", "long-context"]
weight      = 1.0               # tiebreaker when multiple agents match
description = "long-context plan/review specialist"   # used by embeddings router
timeout_ms  = 30000             # 0 disables; on expiry fallback agent gets re-prompted
system_prompt = "You answer in plans wrapped in <plan> tags."

[agents.env]                    # optional env vars passed to the child process
ANTHROPIC_API_KEY = "${ANTHROPIC_API_KEY}"
```

### Routes

When `[router] mode = "rules"`, kludge matches each prompt against the
`[routes]` keys (regex). First match wins:

```toml
[routes]
"^/lint"            = ["lint-bot"]
"tests?|spec"       = ["coder", "reviewer"]
"plan|design|spec"  = ["claude"]
```

When `mode = "embeddings"`, the router instead embeds the prompt + each
agent's `description` via local Ollama and ranks by cosine similarity.

### echo - the bundled in-process agent (default)

```toml
# Echo agent — bundled in-process default.
#
# This agent is wired into the binary; you don't need it in your config
# unless you want to tweak its weight/roles. It bounces input back so
# you can sanity-check the chat pane without setting up anything.

[[agents]]
name        = "echo"
kind        = "echo"
roles       = ["debug", "fallback"]
weight      = 0.1
description = "bounces input back; useful for plumbing tests"
```

### acp-agent - any binary that speaks ACP over stdio (claude / aider / opencode / copilot)

```toml
# ACP agent template
#
# kludge spawns the binary in `command` and speaks JSON-RPC 2.0 over
# stdio (the Agent Client Protocol). Any agent that exposes an ACP
# stdio shim drops in here — fill in `name`, `command`, and the
# description. Common shims live on $PATH after their respective install
# (e.g. via `npm i -g <pkg>` or `pipx install <pkg>`).

[[agents]]
name        = "primary"            # change this — used by `!route <name>`
kind        = "acp"
command     = ["acp-agent-binary"] # the binary name on $PATH
roles       = ["plan", "code", "review"]
weight      = 1.0
description = "general-purpose long-context coding agent"
timeout_ms  = 60000                # 0 disables

# Optional system prompt prepended to every turn. Useful for nudging
# the agent into the kludge plan-card format:
#
# system_prompt = """
# When you return a plan, wrap it in <plan>{...}</plan> at the very
# end of the response. Keys: summary, confidence, steps[], touches[].
# Each step has: kind ("edit"|"run"|"test"|"read"|"question"|"other"),
# target (path), description, content (full new file body for edits),
# command (for run/test).
# """

# Optional env vars passed through to the child process. Use ${VAR} to
# pull from the parent shell (kludge expands these at spawn time).
# [agents.env]
# OPENAI_API_KEY    = "${OPENAI_API_KEY}"
# ANTHROPIC_API_KEY = "${ANTHROPIC_API_KEY}"
```

### ollama-local - local Ollama via an ACP shim

```toml
# Local Ollama via an ACP shim.
#
# Run a local LLM through Ollama and talk to it from the chat pane.
# You'll need:
#   - `ollama serve` running on http://localhost:11434
#   - the model pulled (e.g. `ollama pull llama3.1`)
#   - an ACP shim binary that fronts Ollama (e.g. `ollama-acp`)
#
# Ollama is also used (separately) by the embeddings router and the
# `!index` repo RAG — both default to nomic-embed-text and don't need
# this agent block.

[[agents]]
name        = "local"
kind        = "acp"
command     = ["ollama-acp", "--model", "llama3.1"]
roles       = ["chat", "fallback"]
weight      = 0.5
description = "local LLM — fast, private, smaller context window"
timeout_ms  = 30000

[agents.env]
OLLAMA_HOST = "http://localhost:11434"
```

### broadcast - two agents + broadcast strategy + routes

```toml
# Broadcast across two agents and pick the better answer.
#
# Wire two ACP agents, set the chat default to fan out to all primaries,
# and let kludge merge the responses with the "vote" strategy. You can
# always override per-session with `!broadcast` and `!strategy`.

[chat]
default_routing    = "broadcast"
broadcast_strategy = "vote"        # "first-good" | "vote" | "none"
broadcast_threshold = 0.7

[[agents]]
name        = "primary"
kind        = "acp"
command     = ["acp-agent-a"]
roles       = ["plan", "code"]
weight      = 1.0
description = "primary coding agent"
timeout_ms  = 60000

[[agents]]
name        = "secondary"
kind        = "acp"
command     = ["acp-agent-b"]
roles       = ["plan", "code", "review"]
weight      = 0.8
description = "secondary opinion — slower, sometimes catches things primary misses"
timeout_ms  = 90000

# Optional: route certain prompts to one agent only, bypassing broadcast.
[routes]
"^/quick"  = ["primary"]
"^/review" = ["secondary"]
```

### coder-loop - wire `[coder.roles]` for the `!agent` loop

```toml
# Coder loop — assign agents to the planner / coder / reviewer roles
# used by `!agent <utterance>`. Walkthrough: docs/guides/coder.md.
#
# The loop:
#   1. planner decomposes the utterance into a plan card
#   2. coder generates a diff per step (gated by `!apply`)
#   3. test command runs (with retry-on-fail per [coder.iteration])
#   4. reviewer leaves advisory notes
#
# All four blocks are needed: the three agents AND the [coder] config.

[coder.roles]
planner  = "claude-plan"
coder    = "aider-edit"
reviewer = "claude-review"

[coder.test]
command    = ["cargo", "test", "--lib"]
timeout_ms = 180000

[coder.iteration]
max_steps_total      = 12
max_retries_per_step = 2
fail_open            = false   # stop the loop on a step that fails after retries

[[agents]]
name        = "claude-plan"
kind        = "acp"
command     = ["claude-code-acp", "--profile", "plan"]
roles       = ["plan", "long-context"]
weight      = 1.0
description = "decomposes utterances into structured plans"
system_prompt = "Always wrap your plan in <plan>...</plan> JSON at the end."

[[agents]]
name        = "aider-edit"
kind        = "acp"
command     = ["aider-acp"]
roles       = ["code", "edit"]
weight      = 1.0
description = "produces unified diffs that apply cleanly"

[[agents]]
name        = "claude-review"
kind        = "acp"
command     = ["claude-code-acp", "--profile", "review"]
roles       = ["review"]
weight      = 1.0
description = "advisory review against the project's rules.toml"
```

## Routing

How prompts get sent to agents: `[router]` + `[router.embeddings]` +
`[routes]` in the `config` document.

How prompts get sent to agents. Lives inside the `config` document
under `[router]` + `[router.embeddings]` + `[routes]`.

Three modes are shown below. Pick one and paste it
into your config (`kludge config edit`) (replacing the existing `[router]` / `[routes]`
sections), then `!reload` in the chat pane.

### Inspect what the router decided

Above each turn in the transcript, kludge prints a one-line note:

```
router > claude (tab:files,ext:rs)
router > aider, claude (broadcast | embeddings | claude=0.78, aider=0.61)
router > echo (no rule matched | fallback)
```

That's the easiest way to confirm a routing change actually took
effect.

### Per-session overrides

You don't have to commit to a config change to try something:

| Command            | Effect                                        |
| ------------------ | --------------------------------------------- |
| `!route <name>`    | Pin every prompt to one agent                 |
| `!route auto`      | Revert to config-driven routing               |
| `!broadcast`       | Toggle one-shot fan-out for the next prompt   |
| `!strategy vote`   | Set merge strategy (`first-good`/`vote`/`none`) |

### Field reference

`[router]`:

| Key       | Type   | Default   | Notes                                                |
| --------- | ------ | --------- | ---------------------------------------------------- |
| `mode`    | string | `"rules"` | `"rules"` · `"embeddings"`                           |
| `fallback`| string | `"echo"`  | Agent to use on timeout / no-match. Must exist in `[[agents]]`. |

`[router.embeddings]` (only used when `mode = "embeddings"`):

| Key          | Type   | Default                    | Notes                                       |
| ------------ | ------ | -------------------------- | ------------------------------------------- |
| `endpoint`   | string | `"http://localhost:11434"` | Ollama HTTP endpoint                        |
| `model`      | string | `"nomic-embed-text"`       | Must be pulled in Ollama                    |
| `timeout_ms` | int    | `1500`                     | On miss → fall back to rules                |
| `top_k`      | int    | `1`                        | How many agents to pick per turn            |

`[routes]` (only used when `mode = "rules"`):

Each entry is `<rule key> = [agent names...]`. Rule keys are
comma-separated `<kind>:<value>` conditions — **all** must match. The
first matching rule wins. Conditions:

| Condition         | Matches when…                                              |
| ----------------- | ---------------------------------------------------------- |
| `tab:<name>`      | active tab's `ChatContext.kind` equals `name` (`files`, `http`, `git`, `editor`) |
| `ext:<ext>`       | any attachment file's extension equals `ext`               |
| `contains:<word>` | prompt (lowercased) contains `word`                        |
| `role:<name>`     | reserved tag-only condition (always matches today)         |

Full reference: [`config.md`](config.md) and [`chat.md`](chat.md).

### rules mode - regex-style patterns map prompts to agent lists

```toml
# Rules-based routing — predictable, no LLM needed for routing itself.
#
# Each [routes] entry maps a comma-separated condition key to a list
# of agent names. **All** conditions in a key must match; first
# matching rule wins. If nothing matches, the router falls back to a
# role heuristic (fix/bug → edit agents, explain/review → review/plan
# agents) and ultimately to [router] fallback.

[router]
mode     = "rules"
fallback = "echo"             # must exist in [[agents]]

# These agents are referenced by name in [routes] below. Make sure each
# name appears in your [[agents]] blocks (see ../agents/).

[routes]
# Per-tab routing
"tab:files"          = ["aider"]
"tab:http"           = ["claude"]
"tab:git"            = ["claude"]
"tab:editor"         = ["aider"]

# File-extension routing (matches on attached files)
"tab:files,ext:rs"   = ["aider", "claude"]
"tab:files,ext:ts"   = ["aider"]
"tab:files,ext:py"   = ["aider"]
"tab:files,ext:md"   = ["claude"]

# Keyword routing (matches lowercased prompt)
"contains:explain"   = ["claude"]
"contains:design"    = ["claude"]
"contains:review"    = ["claude"]
"contains:plan"      = ["claude"]
"contains:fix"       = ["aider"]
"contains:bug"       = ["aider"]
"contains:refactor"  = ["aider", "claude"]

# Catch-all combinations — first match wins, so order in TOML matters
# only as far as TOML preserves it (which most parsers do).
"contains:test"      = ["aider"]
"contains:docs"      = ["claude"]
```

### embeddings mode - the prompt is embedded and cosine-matched against agent descriptions

```toml
# Embeddings-based routing — let an embedding model pick the agent.
#
# kludge embeds the prompt + each agent's `description` field via a
# local Ollama instance, ranks by cosine similarity, picks `top_k`.
# Falls back to rules mode (and the [routes] table, if any) on any
# HTTP error or timeout.
#
# Setup:
#   ollama serve &                     # background it once
#   ollama pull nomic-embed-text       # default model
#
# Then `!reload` in chat.

[router]
mode     = "embeddings"
fallback = "echo"

[router.embeddings]
endpoint   = "http://localhost:11434"
model      = "nomic-embed-text"
timeout_ms = 1500
top_k      = 1                       # how many agents to dispatch per turn

# The router uses each agent's `description` as the document to embed.
# Make those blurbs specific — generic phrases like "AI assistant"
# blur the embedding-space distances and the router won't discriminate.
#
# Bad:  description = "general-purpose AI"
# Good: description = "long-context refactor specialist; great for
#       multi-file Rust diffs and architecture review"

[[agents]]
name        = "claude"
kind        = "acp"
command     = ["claude-code-acp"]
roles       = ["plan", "review"]
weight      = 1.0
description = "long-context plan/review specialist; multi-file refactors, architecture discussion, design docs"

[[agents]]
name        = "aider"
kind        = "acp"
command     = ["aider-acp"]
roles       = ["code", "edit"]
weight      = 1.0
description = "produces unified diffs that apply cleanly; surgical single-file edits, bug fixes, test stubs"

[[agents]]
name        = "local"
kind        = "acp"
command     = ["ollama-acp", "--model", "llama3.1"]
roles       = ["chat", "boilerplate"]
weight      = 0.6
description = "local LLM via ollama; quick boilerplate, format conversions, deterministic transformations, no network"
```

### tab-aware - routes that fire on the active tab + attachment extension

```toml
# Tab-aware routing — different agents depending on which tab the
# user is working in (Files / HTTP / Editor / Git) and what kind of
# files they have attached.
#
# This shape is great if you've configured agents with different
# strengths: e.g. a long-context model for design discussion in the
# Files tab, a fast local model for HTTP request fiddling, an
# edit-focused model for the Editor tab.

[router]
mode     = "rules"
fallback = "claude"

# Active-tab-based primary routing. The active tab's ChatContext.kind
# is one of: "files", "http", "git", "editor".

[routes]
# Editor tab → focused edit agent first, claude as second opinion on
# .rs files specifically (useful for type-system questions).
"tab:editor"             = ["aider"]
"tab:editor,ext:rs"      = ["aider", "claude"]

# Files tab → if the user is poking around a single file, route to the
# editor-style agent. If they're asking about something specific,
# rule-router falls through and the keyword routes below pick it up.
"tab:files,ext:rs"       = ["aider"]
"tab:files,ext:ts"       = ["aider"]
"tab:files,ext:tsx"      = ["aider"]
"tab:files,ext:py"       = ["aider"]
"tab:files,ext:go"       = ["aider"]
"tab:files,ext:md"       = ["claude"]
"tab:files,ext:toml"     = ["claude"]

# HTTP tab → claude for "what does this response mean", local model
# when the user just wants a payload generated.
"tab:http"               = ["claude"]
"tab:http,contains:gen"  = ["local"]

# Git tab — almost always wants a high-level explanation.
"tab:git"                = ["claude"]

# Cross-cutting keyword fallbacks (these fire when no tab-specific
# rule above matched).
"contains:explain"       = ["claude"]
"contains:design"        = ["claude"]
"contains:fix"           = ["aider"]
"contains:refactor"      = ["aider", "claude"]
```
