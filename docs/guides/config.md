# Config file (`~/.kludge/config.toml`)

Loaded on startup; reload at runtime with **`!reload`** in chat.

Override the path with the `KLUDGE_CONFIG_PATH` env var.

## Top-level structure

```toml
[chat]    # chat-pane behavior
[router]  # how prompts get routed to agents
[router.embeddings]   # only used when router.mode = "embeddings"
[[agents]]            # one block per agent
[routes]  # rule-router patterns → agent name lists
```

## `[chat]`

| Key                  | Type   | Default        | Effect                                                  |
| -------------------- | ------ | -------------- | ------------------------------------------------------- |
| `default_routing`    | string | `"auto"`       | `"auto"` · `"broadcast"` · `"<agent name>"`             |
| `attach_active_tab`  | bool   | `true`         | Attach the active tab's `ChatContext` to each prompt    |
| `max_tokens`         | int    | `4096`         | Suggested ceiling for agent replies (advisory)          |
| `plan_temperature`   | float  | `0.2`          | Suggested temperature when extracting plans (advisory)  |
| `broadcast_strategy` | string | `"first-good"` | `"first-good"` · `"vote"` · `"none"`                    |
| `broadcast_threshold`| float  | `0.5`          | Minimum plan confidence for first-good                  |

`max_tokens` and `plan_temperature` are forwarded to the agent shim
when the protocol supports them; they're intentionally generic.

## `[router]`

| Key       | Type   | Default   | Effect                                                |
| --------- | ------ | --------- | ----------------------------------------------------- |
| `mode`    | string | `"rules"` | `"rules"` · `"embeddings"` (LLM-based mode TBD)       |
| `fallback`| string | `"echo"`  | Agent to fall back to on timeout / no-match           |

## `[router.embeddings]`

Used only when `router.mode = "embeddings"`.

| Key          | Type   | Default                    | Effect                                            |
| ------------ | ------ | -------------------------- | ------------------------------------------------- |
| `endpoint`   | string | `"http://localhost:11434"` | Ollama HTTP endpoint                              |
| `model`      | string | `"nomic-embed-text"`       | Embedding model (must be pulled in Ollama)        |
| `timeout_ms` | int    | `1500`                     | Per-call timeout; on miss the router falls back   |
| `top_k`      | int    | `1`                        | Number of agents to pick                          |

Run `ollama serve` separately and `ollama pull nomic-embed-text` (or
your preferred model). On any HTTP error or timeout the router falls
back to `rules` and tags the explanation `embeddings unavailable → ...`.

## `[[agents]]`

Each `[[agents]]` block declares one agent. Order matters only as a
fallback when the router can't decide.

| Key             | Type     | Default    | Effect                                                       |
| --------------- | -------- | ---------- | ------------------------------------------------------------ |
| `name`          | string   | (required) | Unique identifier; what `!route` and rules reference         |
| `kind`          | string   | `"echo"`   | `"echo"` (in-process) or `"acp"` (spawn child, JSON-RPC)     |
| `command`       | array    | `[]`       | Argv for `kind = "acp"`. First entry is the binary           |
| `roles`         | array    | `[]`       | Free-form tags used by the rule + role tiebreakers           |
| `weight`        | float    | `1.0`      | Multiplied into embedding similarity scores                  |
| `description`   | string   | `""`       | Free-form blurb embedded by the embeddings router            |
| `system_prompt` | string?  | (none)     | Prepended to every outgoing prompt                           |
| `timeout_ms`    | int      | `0`        | Per-turn timeout in ms; 0 disables. On expiry: cancel + try `router.fallback` once |
| `env`           | table    | `{}`       | Extra env vars passed to the spawned child                   |
| `shim`          | string?  | (none)     | Reserved for per-agent ACP shims                             |

### Built-in `echo`

Useful for testing the chat plumbing without a real backend.

```toml
[[agents]]
name   = "echo"
kind   = "echo"
roles  = ["debug", "fallback"]
weight = 0.1
```

Removing the echo block is fine; just make sure `[router] fallback`
points at something that exists.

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

The `command` binary must speak ACP (JSON-RPC 2.0 over stdio with
LSP-style `Content-Length` framing) and accept `initialize` /
`session/new` / `session/prompt` / `session/cancel`.

## `[routes]`

Used by `router.mode = "rules"`. Each entry is `<rule key> = [agent
names...]`. Rule keys are comma-separated `<kind>:<value>` conditions —
**all** must match for the rule to fire. The first matching rule (in
TOML map order) wins, agents that don't exist in `[[agents]]` are
skipped.

| Condition kind       | Matches if…                                                |
| -------------------- | ---------------------------------------------------------- |
| `tab:<name>`         | active tab's `ChatContext.kind` == name (`files`, `http`, …) |
| `ext:<ext>`          | any attachment's file extension equals `ext`               |
| `contains:<word>`    | prompt (lowercased) contains the word                      |
| `role:<name>`        | reserved tag-only condition (always matches today)         |

```toml
[routes]
"tab:files,ext:rs"   = ["aider", "claude"]
"tab:http"           = ["claude"]
"contains:explain"   = ["claude"]
"contains:fix"       = ["aider", "ollama-local"]
```

If no rule matches, the router falls back to a role heuristic
(`fix`/`bug` → `edit` agents, `explain`/`review` → `review/plan`, …),
then to `[router] fallback`, then the first agent in the list.

## Env var overrides

| Variable               | Effect                                                |
| ---------------------- | ----------------------------------------------------- |
| `KLUDGE_CONFIG_PATH`   | Path to use instead of `~/.kludge/config.toml`        |
| `KLUDGE_DB_PATH`       | Path to the sled DB instead of `~/.kludge/db`         |
| `EDITOR` / `VISUAL`    | Used by Files tab `e` / `:open` to launch your editor |
| `SHELL`                | Used by `!` (suspend) and the inline pty terminal     |

## Tips

- **Recover from a broken config**: kludge prints `config: <error>` in
  the chat transcript on bad TOML and falls back to defaults. Fix the
  file and `!reload`.
- **Try a new agent without changing the default**: leave
  `default_routing = "auto"` and use `!route <name>` for one session.
- **Quiet down a noisy embedded preview**: set `attach_active_tab =
  false` to stop sending tab context with every prompt.
