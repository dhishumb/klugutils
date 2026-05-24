# kludge-agent-azure-oauth — Azure OpenAI via APIM + OAuth

Addon **agent** crate (not a tab). Implements the
`kludge_agents::AgentFactory` trait so Azure OpenAI behind an
APIM gateway can be configured as a regular `[[agents]]` entry.
The reference shape for "addon agent crate" — copy this directory
when adding a new agent kind.

Compile gate `agent-azure` (default-OFF). Most users never need
it; the crate exists so work installs that go through corporate
APIM can be wired in without forking the binary.

## Registration

`AgentFactory::register` is called by the user's `kludge_agents`
init when the `agent-azure` feature is on; the factory then matches
on `[[agents]] kind = "azure_oauth"` rows in config and builds the
chat client. Built-in kinds (`echo` / `acp` / `ollama` /
`openai_compat`) register from inside `kludge-agents` directly so
they're always present.

## Config shape

```toml
[[agents]]
name        = "claude-azure"
kind        = "azure_oauth"
endpoint    = "https://apim.corp.example.com/openai"
deployment  = "claude-3-5-sonnet"
api_version = "2024-10-21"
roles       = ["plan", "review", "edit"]
weight      = 1.0
description = "Azure-hosted Claude via APIM + OAuth."

  [agents.0.policy]
  max_multiplier = 10.0
  daily_budget_usd = 25.0

  [[agents.0.models]]
  id         = "claude-3-5-sonnet"
  aliases    = ["sonnet"]
  multiplier = 3.0
  tier       = "premium"
```

## Token sourcing

Stage 2 (current) — `$AZURE_GW_TOKEN` env var, set out-of-band by
the user. Real OAuth device-code / authcode flows land behind a
`agent-azure-oauth-flows` sub-feature when work installs need them
wired in. Keeping the OAuth dance optional means the bare crate
compiles even without an OAuth crate dep.

## When to copy this crate

Any new addon agent (e.g. Bedrock, Vertex, on-prem vLLM with its
own auth) should mirror this layout:

1. `crates/kludge-agent-<kind>/` with `Cargo.toml` depending on
   `kludge-agents` + whatever protocol client.
2. Implement `kludge_agents::AgentKind` + register via
   `AgentFactory::register`.
3. Add an `agent-<kind>` feature flag on `kludge-core` that
   enables the optional dep.

Built-in kinds stay inside `kludge-agents` so they ship in the
slim build; addons go through this dance so users who don't need
them pay nothing in binary size.
