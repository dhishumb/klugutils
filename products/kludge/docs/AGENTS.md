# kludge — multi-agent chat plan

Status: design doc. Phases 0–8 are implemented; the chat infrastructure
described here is shipping. The **coding-agent layer** built on top of
this foundation lives in [`docs/CODER.md`](CODER.md) — see that for
the `!agent` / `!index` / `!rules` design.

## Goal

Replace the static "(not wired up yet)" chat with a routing layer that can talk
to multiple coding agents (claude, aider, opencode, copilot, ollama) over ACP,
pick one (or several) per turn, and surface a structured plan back to the user.

The chat pane is a sibling of the tabs, not a tab. It can attach files for
extra context; by default it captures the active tab's `ChatContext`.

## Architecture

```
┌──────────────────────────── chat pane ──────────────────────────┐
│  user: refactor render_kv_table to take a focused row pointer   │
│                                                                 │
│  router ▸ aider (rust + multi-file edits, 0.92)                 │
│  plan   ▸ 4 steps · 3 files · ~120 LOC                          │
│  > █                                                            │
└─────────────────────────────────────────────────────────────────┘
```

Pieces:

- `src/chat.rs` — UI, transcript, attachments, command parsing.
- `src/agents/` — Agent trait, ACP transport, registry, router.
- `src/config.rs` — loads `~/.kludge/config.toml`.
- `src/runtime.rs` — already exists; agent IO runs on this tokio runtime.

Per-turn data flow:

```
chat input ─┐
            │
context ────┼─► Router ─► picks N agents ─► spawn ACP sessions in parallel
attachments─┤              │
            │              ├─► stream tokens back via mpsc → chat UI
            │              │
            │              └─► first-good-plan / vote / merge → final Plan
            │
            └─► default context = active Tab::chat_context()
```

## Decisions (locked in)

1. **ACP wire format** — shim per agent that translates to a kludge-internal
   `AgentEvent` stream. Generic ACP transport (newline-delimited JSON-RPC
   2.0 over stdio: one compact JSON value per line, not LSP's
   `Content-Length` framing) lives in `agents::acp`; per-agent shims live
   alongside (`agents::shims::*`).
2. **Router default** — `mode = "rules"` with `default_routing = "auto"`.
   Broadcast (`!broadcast`, or `default_routing = "broadcast"`) is wired but
   off by default until rules feel cramped.
3. **Plan execution location** — chat writes diffs to disk; the Files tab
   refreshes naturally on the next listing read. The Files-tab editor stays
   independent: chat doesn't drive it.
4. **Cost / quota visibility** — both. Per-agent token usage shows in the
   transcript line under the response (`tokens: 1.2k in / 380 out`) and a
   running session-total in the chat pane footer (next to the goal blurb).
5. **Multi-turn memory** — per-agent persistent ACP session. Each agent owns
   its own conversation; we send only the new user message. `!reset` tears
   down the session; `!reset all` tears down every session.

## `~/.kludge/config.toml`

Lives next to the store (`~/.kludge/kludge.db`). Loaded at
startup, default-written if missing. `!reload` re-reads from disk.

```toml
[chat]
default_routing  = "auto"   # "auto" | "broadcast" | "<agent name>"
attach_active_tab = true
max_tokens       = 4096
plan_temperature = 0.2

[router]
mode     = "rules"          # phase 2: "rules"; phase 5: "embeddings" | "llm"
fallback = "echo"

[[agents]]
name    = "echo"
kind    = "echo"            # phase 0 stub — always present
roles   = ["debug", "fallback"]

[[agents]]
name    = "claude"
kind    = "acp"
command = ["claude-code-acp"]
roles   = ["plan", "review", "long-context"]

[[agents]]
name    = "aider"
kind    = "acp"
command = ["aider", "--acp"]
roles   = ["edit", "rust", "python", "multi-file"]

[[agents]]
name    = "opencode"
kind    = "acp"
command = ["opencode", "serve", "--acp"]
roles   = ["edit", "node", "ts"]

[[agents]]
name    = "copilot"
kind    = "acp"
command = ["gh-copilot-acp"]
roles   = ["snippet", "completion"]

[[agents]]
name    = "ollama-local"
kind    = "acp"
command = ["ollama-acp", "--model", "qwen2.5-coder:14b"]
roles   = ["fast", "offline", "snippet"]

[routes]
"tab:files,ext:rs"   = ["aider", "claude"]
"tab:http"           = ["claude"]
"contains:explain"   = ["claude"]
"contains:fix"       = ["aider", "ollama-local"]
```

## Tab context contract

```rust
pub trait Tab {
    fn chat_context(&self) -> Option<ChatContext> { None }
}

pub struct ChatContext {
    pub kind: &'static str,        // "files" | "http" | future tabs
    pub summary: String,           // human-friendly one-liner
    pub attachments: Vec<Attachment>,
}

pub enum Attachment {
    File { path: PathBuf, range: Option<(usize, usize)> },
    Text { label: String, body: String },
    Json { label: String, value: serde_json::Value },
}
```

Each tab implements `chat_context()` cheaply (no I/O during render). New tabs
get a working chat context for free if they implement it.

- **Files tab** — current cwd, selected entry, dirty editor buffer when open.
- **HTTP tab** — current request (method/url/headers/params/body), env name,
  most recent response status if any.

## Chat commands

All commands start with `!`. Anything else is a prompt to the current agent.

| Command            | Effect                                                    |
| ------------------ | --------------------------------------------------------- |
| `!agents`          | List configured agents and their session state.           |
| `!route <name>`    | Pin routing to one agent until changed.                   |
| `!route auto`      | Restore the configured default routing.                   |
| `!broadcast`       | One-shot fan-out to every primary on next prompt.         |
| `!attach <path>`   | Add a file attachment for the next turn.                  |
| `!detach`          | Clear all queued attachments.                             |
| `!ctx`             | Print the current tab's `ChatContext`.                    |
| `!reload`          | Re-read `~/.kludge/config.toml`.                          |
| `!reset`           | Tear down the current agent's session.                    |
| `!reset all`       | Tear down every cached session.                           |
| `!save <name>`     | Persist the current transcript to the store (`chat/transcripts`). |

## Agent layer (Rust)

```rust
// src/agents/mod.rs
pub trait Agent: Send + Sync {
    fn name(&self) -> &str;
    fn capabilities(&self) -> &[Role];
    fn start_session(&self, rt: &Handle, tx: mpsc::Sender<AgentEvent>) -> Result<Session>;
}

pub enum AgentEvent {
    Token(String),
    System(String),
    PlanStep(PlanStep),
    ToolCall { name: String, args: Value },
    Done { plan: Option<Plan>, usage: Option<Usage> },
    Error(String),
}

pub struct Session {
    pub agent_name: String,
    pub user_tx: tokio::sync::mpsc::UnboundedSender<UserMsg>,
}

pub enum UserMsg {
    Prompt { text: String, ctx: Option<ChatContext>, attachments: Vec<Attachment> },
    Reset,
}
```

ACP transport (newline-delimited JSON-RPC 2.0: one JSON value per `\n`-ended
line, no embedded newline) lives in
`agents::acp::AcpClient`. Per-agent shims map kludge events to whatever the
specific agent emits.

## Plan object (phase 3+)

```rust
pub struct Plan {
    pub summary: String,
    pub steps: Vec<PlanStep>,     // Read | Edit | Run | Test | Question
    pub touches: Vec<PathBuf>,
    pub risks: Vec<String>,
    pub confidence: f32,
    pub author: String,
}
```

Plans never auto-execute. `!apply` parses but is a no-op until phase 6.

## Phased rollout

### Phase 0 — config + scaffolding (DONE)
- `~/.kludge/config.toml` load + default-write.
- `Tab::chat_context()` plumbed; Files + HTTP wired.
- Chat commands above all parse and route to a stub `echo` agent.
- Echo agent runs in-process on the runtime; each chunk of the prompt is
  echoed back so we exercise the streaming path end-to-end.

### Phase 1 — single ACP agent (DONE)
- Generic `AcpClient` (newline-delimited JSON-RPC 2.0; the first cut used
  LSP's `Content-Length` framing, which ACP agents do not speak - fixed after 5.5.0).
- Lazy session spawn; cached; killed on app exit (`Drop` on Session).
- Streaming `session/update` notifications routed to `AgentEvent::Token`.
- One configured ACP agent (`claude` by default) selectable via `!route`.

### Phase 2 — multi-agent + rules router (DONE)
- Rules router (`agents/router.rs`) matches `tab:`, `ext:`, `contains:` and
  `role:` conditions against the prompt + active tab. First matching rule
  in `BTreeMap` order wins; falls back to a role heuristic, then to
  `router.fallback`.
- `!broadcast` toggles one-shot fan-out for the next turn. With
  `chat.default_routing = "broadcast"`, every turn fans out by default.
- Per-agent transcript lanes: streamed tokens from N agents flow into
  their own assistant blocks; a `router > a, b (rule ...)` system note
  prefixes the turn so it's clear who answered.
- Capability tags (`roles` on `[[agents]]`) are used as the tie-breaker
  when no rule matches.

### Phase 3 — plan extraction (DONE)
- `agents/plan.rs` parses `<plan>{...}</plan>` JSON blocks first; falls back
  to a tiny heuristic that reads numbered/bulleted lists with optional
  `[kind path]` step tags so plain prose still gets a card.
- Each finalized assistant block carries an optional `Plan`; the chat pane
  renders a card under the response with summary, numbered steps (kind +
  target + description), `touches:` line, and any `risks`.
- The card tags itself `json` vs `heuristic` so it's obvious whether the
  agent emitted structured output or we fell back.
- `!apply` finds the most recent finalized plan and prints a dry-run
  rundown (`apply (dry run) > 4 step(s) from claude (phase 6 will execute)`).
  Real execution is gated until phase 6.

### Phase 4 — fan-out + merge (DONE)
- Broadcast turns pre-create per-agent assistant lanes tagged
  `BroadcastRole::Pending`; tokens land deterministically and the user
  sees who's still in flight.
- Three strategies, picked from `chat.broadcast_strategy` or overridden
  per-session via `!strategy`:
  - `first-good` — declare a winner the moment any agent finishes with a
    plan whose confidence ≥ `chat.broadcast_threshold`. Losers are
    immediately tagged and muted (further tokens dropped). If nobody
    crosses the threshold, falls back to `vote` over the finished set.
  - `vote` — wait for every expected agent to finish, then score each on
    `0.5·confidence + 0.2·(steps/8) + 0.1·(touches/5) + 0.2·(body_len/4k)`,
    pick the highest. Losers tagged and collapsed.
  - `none` — no merge; every response stays expanded side by side.
- Loser entries render collapsed: a one-line preview with a
  `(collapsed · N chars hidden)` marker, or `(suppressed — winner picked
  before any tokens arrived)` when a fast first-good cuts them off.
- `!apply` skips loser entries when picking the most-recent plan.
- Real ACP `session/cancel` for muted losers is deferred to phase 8;
  for now we drop their tokens silently and let them finish in the
  background.

### Phase 5 — embeddings router (optional · DONE)
- `agents/embeddings.rs` posts to a local Ollama `/api/embeddings`,
  embedding the prompt and each agent's `description + roles`. Cosine
  similarity ranks agents; top-k by `router.embeddings.top_k` win.
- Per-call timeout is `router.embeddings.timeout_ms` (1500 ms default).
  Any HTTP error or timeout returns `None` and the router falls back to
  the rules path with the explanation `embeddings unavailable → ...`.
- Agent embeddings are cached per-name within `EmbeddingsRouter`; `!reload`
  recreates the router, dropping the cache so description edits take
  effect.
- Behind `router.mode = "embeddings"`. Default stays on `"rules"` until
  this is genuinely better in practice.
- Each agent gains an optional `description = "..."` field used as the
  embedding text; falls back to `roles` if empty.

### Phase 6 — apply (DONE)
- `PlanStep` gained `command: Option<String>` (Run/Test) and
  `content: Option<String>` (Edit — full-file replacement; patch /
  range editing is a follow-up).
- `!apply` (or `!apply --yolo`) drives a small state machine on the chat
  pane: BeforeStep → AwaitConfirm → Running → BeforeStep, ending in
  `apply complete > N ok | M skipped | K failed`.
- Each step's preview prints into the transcript:
  - Edit: unified diff (via `similar`) between the file on disk and the
    proposed `content`, indented under the step header.
  - Run / Test: the literal `$ <command>`.
  - Read / Question / Other: just the description.
- `y` runs · `n` skips · `a` switches the rest of the plan to yolo · `q`
  / Esc aborts.
- Run/Test steps spawn `sh -c <command>` on the runtime; stdout / stderr
  / exit code stream into the transcript when the child finishes
  (drained every render tick — UI stays responsive).
- Edit steps `fs::write` after creating any missing parent directories.
- Loser entries from broadcast turns are still skipped when picking the
  most recent plan.

### Phase 7 — context tools (DONE)
- `!file <path>[:start[-end]]` reads the file (with optional 1-indexed
  line range) and queues an `Attachment::Text` for the next turn. Sync —
  the chat pane stays responsive because the read is cheap.
- `!grep <pattern>` shells out to `rg` (or `grep -rn` if rg isn't on
  `$PATH`) async on the runtime; stdout captured, output truncated to
  32 KB, queued as a `chat/transcripts`-shaped attachment.
- `!sh <cmd>` runs `sh -c <cmd>` async; stdout/stderr/exit-code stitched
  into the attachment body. Both `!grep` and `!sh` print
  `running: <label> …` immediately and `<label>: N bytes · ok|failed`
  when the child finishes (drained every render tick).
- `!save <name>` serialises the current transcript (skips in-flight
  assistant turns) into the `chat/transcripts` KV table.
  `!load <name>` appends a saved transcript back into the live pane.
  `!transcripts` lists everything saved.
- All four context commands queue an `Attachment::Text` (not File) so
  the agent receives the actual content alongside the next prompt.

### Phase 8 — polish (DONE)
- `AgentEvent::Done { usage: Option<Usage> }`. ACP shim parses
  `result.usage` (input_tokens / inputTokens / prompt_tokens /
  promptTokens, mirrored for output); falls back to a whitespace-word
  estimate (~1.3 tokens/word) for the prompt half. Echo emits estimates
  for both halves.
- Each finalized assistant entry shows
  `tokens: 1.2k in · 380 out · 1.6k total`. Chat title bar shows
  session totals as `| sum 12.3k in / 4.2k out`. Per-agent totals are
  collected in `usage_by_agent` for future per-agent footers.
- `[[agents]] timeout_ms = N` arms a per-agent timeout. On expiry the
  chat sends `session/cancel`, mutes that agent's lane, finalises the
  partial entry, and — if `router.fallback` is set, exists, and isn't
  the same agent — re-prompts the fallback once. Status flow:
  `<agent>: timed out after N ms · → falling back to <fallback>`.
- `!cancel` sends `UserMsg::Cancel` to every live session; ACP turns
  that into a `session/cancel` JSON-RPC notification; echo flips an
  atomic flag so the streaming loop bails out at the next chunk.
- `[[agents]] system_prompt = "..."` is prepended to every prompt the
  chat sends; ACP slots it as `[system]` in the first text content
  block, echo prefixes it before the echoed body. Token estimate
  includes the system prompt so accounting stays honest.

## Skills (`.claude/skills/`)

Dev-time scaffolding that lives in this repo:

- `add-tab` — already present, untouched.
- `add-agent` — adds an agent block to config + creates a shim stub +
  documents capability tags.
- `add-route-rule` — appends a `[routes]` line with the right key syntax.
- `debug-acp` — runs an agent in stdio-tee mode and dumps frames to a log so
  the user can read the raw JSON.

These come online as the phases that need them land.

## Out of scope (intentional)

- **MCP** — explicitly excluded per the brief. Agents that themselves talk to
  MCP servers are fine; kludge does not.
- **A second runtime** — reuse `runtime::Runtime`; ACP children are tokio
  child processes.
- **Per-tab transcript persistence** — start global; revisit in phase 7.
- **Auth / secrets** — agents handle their own auth. Kludge passes only what's
  in the env when spawning.

## See also

- [`docs/CODER.md`](CODER.md) — the coding-agent layer (`!agent`,
  `!index`, `!search`, `!rules`) built on top of this chat foundation.
  Phases A–F.
- [`docs/guides/coder.md`](guides/coder.md) — user walkthrough.
- [`docs/guides/indexing.md`](guides/indexing.md) — `!index` /
  `!search` reference (Phase A — live).
- [`docs/guides/rules.md`](guides/rules.md) — rules schema reference.
