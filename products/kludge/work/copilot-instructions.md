# Copilot instructions — kludge × Tauri OAuth integration

Drop this file into the kludge repo at work as
`.github/copilot-instructions.md`. GitHub Copilot reads it
automatically and applies it as system context to every chat /
inline suggestion in that workspace.

## What kludge is

Terminal UI workbench built in Rust (edition 2024). Cargo workspace
under `crates/`. The binary crate is `kludge-core`. Persistent chat
agent at the bottom of the TUI routes prompts to one or more
configured "agents". Top-level guide: `CLAUDE.md` at the repo root.

## The crate you're working in

`crates/kludge-agent-azure-oauth/` — addon agent crate that lets
kludge talk to Azure OpenAI behind an APIM gateway. Built only when
`kludge-core` is compiled with `--features agent-azure`.

Three files matter:

- `crates/kludge-agent-azure-oauth/Cargo.toml` — deps. Currently
  pulls `kludge-agents`, `kludge-config`, `tokio`, `reqwest` (rustls),
  `serde`, `serde_json`. Do **not** add `tauri-*` deps; this crate
  must stay headless.
- `crates/kludge-agent-azure-oauth/src/lib.rs` — `AzureOAuthFactory`
  implementing `kludge_agents::AgentFactory`. The only entry point.
- `crates/kludge-agent-azure-oauth/CLAUDE.md` — the contract /
  registration story.

## What the crate does today (Stage 2)

`AzureOAuthFactory::spawn(cfg, rt)` returns a `Session` that:

1. Reads `cfg.endpoint`, `cfg.model` (= Azure deployment name),
   plus `cfg.env["AZURE_*"]` keys.
2. Loops on `UserMsg`. For each `UserMsg::Prompt`:
   - Calls `std::env::var(token_env)` to fetch the bearer fresh
     (line ~155). `token_env` defaults to `AZURE_GW_TOKEN`.
   - POSTs to `{endpoint}/deployments/{deployment}/chat/completions?api-version={v}`.
   - Sends `Authorization: Bearer {token}` (or `api-key: {token}` if
     `AZURE_AUTH_HEADER = "api_key"`).
   - Forwards any `AZURE_HEADER_*` config entry as a literal HTTP header.
3. Hard-errors at construction if `AZURE_AUTH_METHOD` is anything
   other than `"env_token"`. The comment at line ~104 is explicit:
   Stage 3 will add real OAuth flows.

The crate is intentionally non-streaming today. SSE streaming is
deferred to the same milestone as real OAuth.

## What we want to add (Stage 3)

Replace the inline `std::env::var(&token_env)` call with a
`TokenSource` trait abstraction:

```rust
#[async_trait]
trait TokenSource: Send + Sync {
    async fn fetch(&self) -> Result<String, String>;
}
```

Implementations:

- `EnvTokenSource { var: String }` — current behavior. Default.
- `OAuthTokenSource { ... }` — new. Built from the Tauri app's
  OAuth code (see `azure-oauth-integration.instructions.md`).
  Must handle: initial token acquisition, in-memory caching with
  expiry, refresh on expiry. **No `tauri::*` dependency.**

Selection is driven by `AZURE_AUTH_METHOD`:
- `"env_token"` (default) → `EnvTokenSource`
- `"oauth_device"` / `"oauth_authcode"` / etc. → `OAuthTokenSource`
  variants.

Gate the OAuth implementations behind a sub-feature on this crate:
`agent-azure-oauth-flows` (mentioned in `CLAUDE.md` already as the
planned name). When the sub-feature is off, selecting an
oauth_* method should fail at `spawn()` time with a clear message.

## Conventions to follow

These mirror the top-level `CLAUDE.md`:

- Rust 2024 edition. Workspace deps in the root `Cargo.toml` use
  `workspace = true`.
- **No `unwrap()` / `panic!()` in production paths.** Errors return
  `Result<_, String>` to match `AgentFactory::spawn`'s signature.
- Runtime failures inside the spawned task emit
  `AgentEvent::Error(String)` then `AgentEvent::Done { usage: None }`.
  Never crash the chat loop.
- One-line doc comments on public items. Private helpers get no
  comment unless the *why* is non-obvious. Do not narrate what the
  code does — naming should carry that.
- Tests live next to the code (`#[cfg(test)] mod tests`).
- HTTP calls go through `reqwest` with `rustls-tls`. Do not pull in
  `native-tls` / `openssl-sys`.
- No `Ctrl-*` keybinds anywhere (kludge runs inside zellij).
- Don't add deps without flagging them — every new dep is binary
  size on the slim build.

## How agents reach this crate

Users wire it in via `~/.kludge/config.toml`:

```toml
[[agents]]
name        = "gen-ai"
kind        = "azure-oauth"
endpoint    = "https://apim.corp.example.com/openai"
model       = "gpt-4o-prod"     # Azure deployment name
roles       = ["chat", "plan", "review", "edit", "long-context"]

[agents.env]
AZURE_API_VERSION = "2024-10-21"
AZURE_AUTH_METHOD = "env_token"     # → "oauth_device" once Stage 3 lands
AZURE_TOKEN_ENV   = "AZURE_GW_TOKEN"
AZURE_AUTH_HEADER = "bearer"
```

A working work-profile config lives at `work/config.toml` in this
repo — use it as the test fixture.

## When you suggest code

Prefer small focused diffs to one file at a time. Don't refactor
adjacent code for style. Don't introduce new abstractions until the
second concrete caller exists. If a change spans both kludge and
the Tauri code, sketch the Tauri-side extraction in comments rather
than guessing at file paths.

## Pointers for deeper context

- `crates/kludge-agents/src/lib.rs` — `AgentFactory`, `Session`,
  `AgentEvent`, `UserMsg`, `Usage`, `render_context_block`,
  `estimate_tokens`.
- `crates/kludge-config/src/lib.rs` — `AgentConfig` shape
  (fields the factory reads via `cfg.*`).
- `crates/kludge-core/src/chat.rs` — where factories register;
  `#[cfg(feature = "agent-azure")]` gate.
- `docs/guides/config.md` — full config schema (deploy targets,
  embedder backends, model catalog).
