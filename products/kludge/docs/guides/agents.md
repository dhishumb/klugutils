# Chat agents and routing - sample config

Reference snippets for the `[[agents]]`, `[router]` and `[routes]` parts
of the `config` document. To use one: run `kludge config edit`, paste the
block, save; then in the chat run `!agents` to confirm the agent is
listed and `!route <name>` to pin it. The chat itself is described in
[chat.md](chat.md), the coder loop in [coder.md](coder.md), every
setting in [config.md](config.md).

## Agents

### Add an agent

You want another model in the chat. Paste an `[[agents]]` block (samples
below) into the config and save. A save reloads every session; `!reload`
in the chat re-reads it by hand. `!agents` lists the agent, `!route
<name>` sends every prompt to it, and `!route auto` gives the choice back
to the router.

### Field reference

| Setting | What it does |
| --- | --- |
| `name` | Unique handle that `!route`, `!<name>` and `[routes]` use |
| `kind` | `"acp"` (a child process over stdio), `"ollama"` (the Ollama HTTP API), `"local"` (the in-process model, see [local-model.md](local-model.md)) or `"echo"` (bounces input back, for debugging) |
| `command` | `acp` only: the binary and its arguments; the first must be on `$PATH` |
| `endpoint`, `model` | `ollama` only: the server URL (default `http://localhost:11434`) and the model tag. On a `local` agent, `model` names a model directory or a `.gguf` |
| `roles` | Free-form tags: the router's role heuristic, the commit / PR drafts and the help chat look agents up by them |
| `weight` | Orders agents that match the same role; also multiplies embedding scores |
| `description` | What the agent is good at; the `embeddings` router ranks on it, so make it specific |
| `system_prompt` | Prepended to every prompt |
| `timeout_ms` | Per-turn timeout; `0` disables. On expiry the `[router] fallback` agent is asked once |
| `env` | Extra environment variables for the child process, passed exactly as written |
| `models`, `default_model`, `fallback_model`, `policy` | A catalogue of models the agent serves, with aliases, cost multipliers and caps (`[[agents.models]]`, `[agents.policy]`); `!<agent> <alias> <prompt>` picks one |
| `help` | How a `help`-role agent gets the key reference: `"full"`, `"retrieved"` or `"search"` |

The default config ships live agents `ollama`, `claude` and `copilot`,
and an `echo` agent holding only the `debug` role. Only the agents in
`[[agents]]` exist.

### ollama - the shipped default

```toml
[[agents]]
name        = "ollama"
kind        = "ollama"
endpoint    = "http://localhost:11434"
model       = "llama3.1:8b"
roles       = ["chat", "help", "explain", "commit", "pr_comment", "fallback"]
description = "local Ollama model - general questions, kludge usage help"
```

The agent talks to Ollama directly: no shim. Run `ollama serve` and `ollama
pull <model>` first.

### acp-agent - any binary that speaks ACP over stdio

```toml
[[agents]]
name        = "claude"
kind        = "acp"
command     = ["claude-code-acp"]
roles       = ["plan", "review", "long-context"]
weight      = 1.0
description = "long-context plan and review specialist"
timeout_ms  = 60000
system_prompt = "When you return a plan, wrap it in <plan>{...}</plan> at the end."

[agents.env]
SOME_FLAG = "literal value"
```

kludge starts the binary and speaks JSON-RPC 2.0 over stdio (the Agent
Client Protocol). `[agents.env]` values are passed as written: `${VAR}`
is not expanded there, so export a secret in the environment the server
runs in instead.

### echo - for testing the plumbing

```toml
[[agents]]
name   = "echo"
kind   = "echo"
roles  = ["debug"]
weight = 0.1
```

Keep an agent that exists in `[router] fallback`; the default is
`"ollama"`, so removing `echo` is fine.

### broadcast - two agents answer, one is picked

```toml
[chat]
default_routing     = "broadcast"
broadcast_strategy  = "vote"       # "first-good" | "vote" | "none"
broadcast_threshold = 0.7

[[agents]]
name  = "primary"
kind  = "acp"
command = ["acp-agent-a"]
roles = ["plan", "code"]

[[agents]]
name  = "secondary"
kind  = "acp"
command = ["acp-agent-b"]
roles = ["plan", "code", "review"]
weight = 0.8
```

Per session, `!broadcast` fans out the next prompt and `!strategy vote`
sets the merge.

### coder-loop - agents for `!agent`

```toml
[coder.roles]
planner  = "claude-plan"
coder    = "aider-edit"
reviewer = "claude-review"

[coder.test]
command    = ["cargo", "test", "--lib"]
timeout_ms = 180000

[coder.iteration]
max_retries_per_step = 2
fail_open            = false
```

Define the three agents as `acp` blocks with those names. A role you
leave out uses the chat's default agent. See [coder.md](coder.md).

## Routing

How prompts get to agents: `[router]`, `[router.embeddings]` and
`[routes]` in the `config` document.

### Inspect what the router decided

Above each answer the chat prints a one-line note. Use it to confirm a
change took effect:

```
router > claude (rule `tab:files,ext:rs`)
router > aider (role match ["edit"])
router > ollama (fallback)
router > claude, aider (broadcast | embeddings | claude=0.78, aider=0.61)
```

### Per-session overrides

You can try a routing without changing the config. `!route <name>` pins
every prompt to one agent, `!route auto` reverts, `!broadcast` fans out
the next prompt, `!strategy vote` sets the merge, and `!<agent> <prompt>`
sends one prompt to one agent.

### Router settings

| Setting | Default | What it does |
| --- | --- | --- |
| `[router] mode` | `"rules"` | `"rules"` or `"embeddings"` |
| `[router] fallback` | `"ollama"` | Agent used when nothing matches, and after a timeout; must exist in `[[agents]]` |
| `[router.embeddings]` | | The embedder for routing, search, notes and the index: `backend`, `endpoint`, `model`, `timeout_ms`, `top_k`. See [config.md](config.md#routerembeddings) |

### Routes

You want a prompt to go to a particular agent. In `rules` mode each
`[routes]` entry is `<key> = [agent names]`. A key is one or more
conditions joined by commas, written `kind:value`, and **all** must
match. A key with a condition that has no `kind:` never matches.

| Condition | Matches when |
| --- | --- |
| `tab:<name>` | the active tab's context kind is `name` (`files`, `http`, `git`, `editor`) |
| `ext:<ext>` | an attached file's extension is `ext` |
| `contains:<word>` | the lowercased prompt contains `word` |
| `role:<name>` | always (a tag only) |

Keys are tried in alphabetical order and the first rule with an agent
that exists wins. Conditions can be in any order, so write the more
specific key to sort first: `ext:rs,tab:files` is tried before
`tab:files`, while `tab:files,ext:rs` never is. With no match the router
uses the role heuristic, then `[router] fallback`, then the first agent.

### rules mode

```toml
[router]
mode     = "rules"
fallback = "ollama"

[routes]
"ext:rs,tab:files"  = ["aider", "claude"]
"tab:files"         = ["aider"]
"tab:http"          = ["claude"]
"contains:explain"  = ["claude"]
"contains:fix"      = ["aider"]
"contains:refactor" = ["aider", "claude"]
```

### embeddings mode

```toml
[router]
mode     = "embeddings"
fallback = "ollama"

[router.embeddings]
top_k = 1               # how many agents to dispatch per turn
```

The router embeds the prompt and each agent's `description` with the
embedder `[router.embeddings]` selects (Ollama, an OpenAI-compatible
service or the bundled model) and picks the closest. On an error or
timeout it falls back to rules and tags the note `embeddings unavailable
-> ...`. Make descriptions specific: "long-context refactor specialist,
multi-file Rust diffs" discriminates, "general-purpose AI" does not.

### tab-aware routes

```toml
[routes]
"ext:rs,tab:editor" = ["aider", "claude"]
"tab:editor"        = ["aider"]
"tab:files"         = ["claude"]
"tab:git"           = ["claude"]
"contains:explain"  = ["claude"]
```

The active tab's context kind is `files`, `http`, `git` or `editor`.
