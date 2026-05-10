# Chat agent samples

Drop-in `[[agents]]` blocks for `~/.kludge/config.toml`. Each file is a
self-contained TOML snippet — copy what you want into your config and
run `!reload` in the chat pane to pick up the changes.

After a paste, in chat:

```
!reload          # re-read ~/.kludge/config.toml
!agents          # confirm the new agent shows up
!route <name>    # pin routing for the rest of the session
```

For the full chat / routing / broadcast / coder-loop documentation see
[`docs/guides/chat.md`](../../docs/guides/chat.md) and
[`docs/guides/coder.md`](../../docs/guides/coder.md).

## Files

| File                          | What it shows                                     |
| ----------------------------- | ------------------------------------------------- |
| [echo.toml](echo.toml)        | The bundled in-process agent (default).           |
| [acp-agent.toml](acp-agent.toml) | Generic ACP agent template (claude / aider / opencode / copilot — any binary that speaks ACP over stdio). |
| [ollama-local.toml](ollama-local.toml) | Local Ollama via an ACP shim.            |
| [broadcast.toml](broadcast.toml) | Two agents + broadcast strategy + routes.      |
| [coder-loop.toml](coder-loop.toml) | Wire `[coder.roles]` for the `!agent` loop.  |

## Field reference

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

## Routes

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
