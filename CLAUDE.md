# kludge — agent instructions

A terminal UI workbench built with [Ratatui]. Tabs across the top each host an
independent tool; a persistent chat agent at the bottom can drive any tab.

kludge runs Emacs-style: a long-lived **server** owns the state, and each
terminal runs a thin **client** attached over a Unix socket. Ten terminals
share one LanceDB handle, one language server per project, one embedding
model and one chat conversation — and a session outlives the terminal it
was launched from, so a crashed terminal reattaches instead of starting
over.

This file is the durable contract between contributors (human or AI) and the
project. Update it when architecture, conventions, or planned tabs change.

## Goal

Build a single binary that bundles a growing set of terminal utilities behind
one consistent interface:

- **Tab 1 — File explorer.** Three-pane [yazi]-style layout: parent
  directory · current directory · preview of the selection (file contents
  for text, metadata for binary, child listing for directories). Browse,
  preview, open, move/copy/delete files.
- **Tab 2 — HTTP client.** [Bruno]-style layout: left sidebar with the
  collection tree, top bar with method + URL + send, tabbed middle pane for
  request params/headers/body/auth, and a response pane underneath showing
  status/headers/body. Collections, history, and environments persisted in
  the embedded [LanceDB].
- **Tab 3 — Editor.** Vim-modal text editor (powered by `edtui`) with
  syntect highlighting, an LSP bridge for diagnostics, and a DAP bridge
  for step-debugging. Multi-buffer with arbitrary recursive splits.
  Inherits the host terminal's palette — no painted background.
- **Tab 4 — Git.** lazygit-flavored browser: repo dropdown from
  `[git] repos`, panes for branches / status / log / diff, inline
  commit + push/pull + `gh` PR integration.
- **Tab 5 — DB.** Read-only browser over the embedded LanceDB plus
  vector-search over the coder index.
- **Tab 6 — Notes (addon).** Markdown notes persisted as rows in the
  `notes/items` vector table. Inline editor, vector search.
- **Tab 7 — Yoink (addon).** Read-only viewer over a yoink password
  vault. Master-password unlock, grouped browse + search, tap to copy.
  Edits happen in the standalone yoink TUI binary; kludge never writes
  the vault. Compile with `tab-yoink` feature (default-on); hide
  per-user with `[yoink] enabled = false`.
- **Tab 8 — Toonsmith (addon).** Read viewer over the cross-repo
  toonsmith agent store (redb at `~/.toonsmith/store.redb`) + remote-
  control runner backed by the toonsmith desktop API. Compile with
  `tab-toonsmith` feature (default-on); hide per-user with
  `[toonsmith] enabled = false`.
- **Bottom chat pane.** Always-on chat agent that routes to ollama /
  ACP-backed agents (claude / aider / copilot). Can dispatch typed
  commands to the active tab.
- **Future tabs.** Add as needed — see `.claude/skills/add-tab`.

## Tech stack

| Concern              | Crate                       | Notes                                  |
| -------------------- | --------------------------- | -------------------------------------- |
| TUI framework        | `ratatui` 0.30              |                                         |
| Terminal backend     | `crossterm` 0.29            |                                         |
| Error reporting      | `color-eyre` 0.6            |                                         |
| Storage (KV + vec)   | `lancedb` 0.27 + `arrow` 57 | All persistence. KV tables = 2-col binary; vector tables = id + embedding + payload_json |
| HTTP                 | `reqwest` 0.12 (rustls)     | HTTP client tab + ollama / openai-compat / azure-oauth chat + embeddings |
| In-process embeddings | `fastembed` 4 (+ ORT)      | `[router.embeddings] backend = "bundled"` — air-gap-friendly. Behind feature `bundled-embeddings` (default-on), drop with `--no-default-features` |
| Bundled tarball       | `flate2` 1 + `tar` 0.4      | `kludge fetch-models` extracts the bundled-embedder release asset. Both transitively from lance — zero added bytes. |
| Async runtime        | `tokio` 1                   | Worker thread for HTTP / LSP / DAP / pty / coder loop; LanceDB calls `block_on` against this |
| Serialization        | `serde` + `serde_json`      | Request/response models, payloads      |
| TOML config          | `toml` 0.8                  | `~/.kludge/config.toml`, `keymaps.toml`, `debug.toml`, `rules.toml` |
| Syntax highlighting  | `syntect` 5                 | Files-tab text preview                  |
| Inline images        | `ratatui-image` 10 + `image`| Files-tab image preview                 |
| SVG rasterization    | `resvg` 0.47                | Files-tab SVG preview                   |
| Modal text editor    | `edtui` 0.11                | Editor tab + Git commit / PR / Notes inline editors |
| LSP client           | `async-lsp` 0.2 + `lsp-types` 0.95 + `tower` 0.5 + `tokio-util` | Editor LSP integration + tokio↔futures bridge |
| DAP client           | hand-rolled (`kludge-dap`)  | Same `Content-Length:` framing as LSP, but JSON-RPC-style messages with `type:` discriminator |
| Inline pty terminal  | `portable-pty` 0.9 + `vt100` 0.16 + `tui-term` 0.3 | Backtick-toggle terminal in chat slot |
| Diff rendering       | `similar` 2                 | `!apply` step previews                  |
| Clipboard            | `arboard` 3                 | Files-tab `Y` copy-path                  |
| Repo walker          | `ignore` 0.4                | gitignore-aware walk for `!index`       |
| Hashing              | `sha2` 0.10                 | Chunk-id derivation + note-id derivation |
| Lint-rule engine     | `regex` 1 + `globset` 0.4   | `[[lints]]` deny / require regexes      |
| Client/server IPC    | `bincode` 1 + `std::os::unix::net` | Length-prefixed frames over a Unix socket. bincode already ships via the lance stack — zero added bytes. |
| Legacy sled (migrator only) | `sled` 0.34          | Read-side only for `kludge migrate-sled` |

Add dependencies only when a tab actually needs them — keep the binary lean.

## Workspace layout

Cargo workspace; each tab + the shared layers live in their own crate
under `crates/`. The binary is built from `kludge-core`.

```
kludge-core/             # bin crate — app shell, main, chat, runtime, sysmon, term
kludge-tab-api/          # Tab trait, TabAction, ChatContext, Attachment, HelpSection, TabRole
kludge-ipc/              # server<->client wire protocol + WireBackend (cell-diff streaming)
kludge-storage/          # KvStore + VectorStore traits + LanceStore impl + (legacy) SledStore for the migrator
kludge-buffer/           # vim-modal Buffer (shared by editor / git / notes inline edits)
kludge-lsp/              # async-lsp wrapper, server actor, lang registry
kludge-dap/              # DAP client — protocol, framing, manager actor, config
kludge-config/           # ~/.kludge/config.toml parsing
kludge-agents/           # ACP/ollama/echo/copilot/aider router + EmbeddingClient + coder Index
kludge-tab-explorer/     # core (files / yazi-style)
kludge-tab-editor/       # core (multi-buffer + splits + LSP + breakpoints)
kludge-tab-git/          # core (lazygit-flavored + gh PRs)
kludge-tab-http/         # addon, feature `tab-http` (default-on)
kludge-tab-db/           # addon, feature `tab-db` (default-on)
kludge-tab-notes/        # addon, feature `tab-notes` (default-on)
kludge-tab-yoink/        # addon, feature `tab-yoink` (default-on) — depends on cross-repo yoink-core
kludge-tab-toonsmith/    # addon, feature `tab-toonsmith` (default-on) — depends on cross-repo toonsmith-{schema,storage-redb,contracts,api-client}
kludge-agent-azure-oauth/ # addon, feature `agent-azure` (default-OFF) — Azure OpenAI via APIM + OAuth
```

Addon tab crates are pulled in via `optional = true` deps on `kludge-core`,
gated by `tab-http` / `tab-db` / `tab-notes` features. `cargo check
-p kludge-core --no-default-features` produces a slim build of just the
core tabs (Explorer / Editor / Git). No tab crate depends on another
tab crate — cross-tab communication routes through `TabAction` only.

Addon **agent** crates follow the same pattern but go through
`kludge_agents::AgentFactory` registration instead of the `Tab` trait.
`crates/kludge-agent-azure-oauth/` is the reference shape; build with
`cargo build --features agent-azure` at work. Built-in kinds
(`echo` / `acp` / `ollama`) register from inside `kludge-agents` so
they're always available.

## Per-crate guides

Detailed prose / keybinding tables / integration notes live in
`crates/<name>/CLAUDE.md`, auto-loaded when files in that subtree
are touched:

- [`kludge-core`](crates/kludge-core/CLAUDE.md) — chat `@`-picker,
  `~` process popup, runtime threading, command palette, session restore,
  `kludge init` wizard
- [`kludge-ipc`](crates/kludge-ipc/CLAUDE.md) — server/client wire
  protocol, `WireBackend`, why ratatui cells are mirrored
- [`kludge-storage`](crates/kludge-storage/CLAUDE.md) — KV/vector
  traits, LanceDB backend, table-name sanitization
- [`kludge-agents`](crates/kludge-agents/CLAUDE.md) — router rules,
  coder index, RAG (planned)
- [`kludge-lsp`](crates/kludge-lsp/CLAUDE.md) — diagnostics,
  completion, hover, go-to-def, code actions, signature help
- [`kludge-dap`](crates/kludge-dap/CLAUDE.md) — adapter discovery,
  pre_launch, vscode-js-debug parent/child sessions
- [`kludge-buffer`](crates/kludge-buffer/CLAUDE.md) — vim-modal Buffer
  shared by editor / git / notes / PR inline editors
- [`kludge-config`](crates/kludge-config/CLAUDE.md) — `~/.kludge/config.toml`
  schema, profile overlay, `DEFAULT_TOML`
- [`kludge-tab-api`](crates/kludge-tab-api/CLAUDE.md) — Tab trait,
  TabAction, ChatContext, Attachment, HelpSection, TabRole
- [`kludge-tab-explorer`](crates/kludge-tab-explorer/CLAUDE.md) —
  Files tab + `f`/`/` fuzzy search
- [`kludge-tab-editor`](crates/kludge-tab-editor/CLAUDE.md) —
  Editor tab keybindings / splits / workspaces / `:grep`
- [`kludge-tab-git`](crates/kludge-tab-git/CLAUDE.md) — Git tab +
  `gh` PR flow
- [`kludge-tab-http`](crates/kludge-tab-http/CLAUDE.md) — HTTP tab,
  GraphQL, WebSocket, collections / envs / OAuth
- [`kludge-tab-db`](crates/kludge-tab-db/CLAUDE.md) — DB tab +
  vector search
- [`kludge-tab-notes`](crates/kludge-tab-notes/CLAUDE.md) — Notes
  tab, backlinks, image attachments
- [`kludge-tab-yoink`](crates/kludge-tab-yoink/CLAUDE.md) — read-only
  yoink password vault viewer
- [`kludge-tab-toonsmith`](crates/kludge-tab-toonsmith/CLAUDE.md) —
  toonsmith agent store viewer + desktop-API runner
- [`kludge-agent-azure-oauth`](crates/kludge-agent-azure-oauth/CLAUDE.md) —
  Azure OpenAI via APIM + OAuth (reference addon-agent shape)

See `docs/ARCHITECTURE.md` for the module diagram and data flow.

## Layout

```
+--------------------------------------------------------+
| [1 Files] [2 HTTP] [3 Editor] [4 Git] [5 DB] [6 Notes] |  tab bar
+--------------------------------------------------------+
|                                                        |
|             active tab body                            |
|                                                        |
+--------------------------------------------------------+
| > chat input                                           |  chat agent
| assistant: ...                                         |  (collapsible)
+--------------------------------------------------------+
```

## Client / server

`kludge` with no arguments behaves like `emacsclient -a ''`: it attaches
to the server, spawning a detached one first if nothing is listening.

| Command                  | Does                                            |
| ------------------------ | ----------------------------------------------- |
| `kludge`                 | Attach a new session (auto-starts the server)   |
| `kludge --list`          | List running sessions                           |
| `kludge --attach <id>`   | Re-attach to a detached session                 |
| `kludge --standalone`    | Single-process, no server (escape hatch)        |
| `kludge server start\|stop\|status\|restart` | Manage the daemon             |

Socket lives at `$XDG_RUNTIME_DIR/kludge/server.sock`, falling back to
`~/.kludge/run/server.sock` (mode 0600 — an attached session reaches the
whole filesystem, agent credentials and the vault viewer). The server
logs to `~/.kludge/server.log`.

### What is shared, and what is not

| Shared (one per server) | Per session |
| ----------------------- | ----------- |
| `LanceStore`, tokio runtime | `App` and every tab instance |
| `LspManager` — one server per (lang, root) | tty size, `Picker`, cwd, `$SHELL` |
| `Index` + `EmbeddingClient` (the ONNX model) | chat input line, scroll, `@`-picker |
| `SysMonitor`, `Config` | editor buffers/splits, explorer cwd, git cursors |
| `ChatPane` — one transcript, one set of agents | `ChatView` — see below |

`DapManager` is deliberately **per session**: a debug session is
single-controller, so two clients launching one would collide.

### Rules for working on this

- **Tabs must never touch the terminal.** Every tab draws into a ratatui
  `Frame`; that is the only reason server-side rendering works at all.
  A tab that writes to stdout breaks every attached client.
- **Never read the process cwd or `$SHELL`.** Under the daemon they are
  the server's, not the user's. Take a `SessionCtx` (in `kludge-tab-api`)
  and read `ctx.cwd()` / `ctx.shell()` instead.
- **Split shared state from view state.** `ChatPane` holds the
  conversation; `ChatView` holds the half-typed input, the scroll
  position and the context queued for the turn this session is about to
  send. Anything that would look wrong mirrored into ten terminals at
  once belongs in the view.
- **Don't hold the chat lock across blocking I/O.** Every attached
  client renders through it.
- **Work needing a real tty goes through `ClientOp`**, never done
  in-process on the server — see `kludge-ipc`.

## Code conventions

- **One crate per tab** under `crates/kludge-tab-<name>/`. Each tab owns
  its state, rendering, and key handling. Cross-tab plumbing goes through
  `kludge-tab-api`'s `TabAction` — tab crates never depend on each other.
- **`Tab` trait** (in `kludge-tab-api`) defines the surface every tab
  exposes to the app shell: `name()`, `render()`, `handle_event()`,
  `role()`, optional `captures_input()` / `chat_context()` / `hints()` /
  `help_sections()`.
- **`TabRole`** tags the role-y tabs (`Editor`, `Explorer`, `Git`) so the
  app shell can route actions like `OpenInEditorTab` by role lookup
  instead of by hardcoded index. Addon tabs return `TabRole::Other`.
- **Chat agent lives in `crates/kludge-core/src/chat.rs`** and is a
  sibling of the tabs, not a tab itself.
- **No blocking work in the render loop.** HTTP requests, large file
  reads, LLM calls, LanceDB ops, DAP responses all run on worker tasks;
  results come back through a channel and are merged into state on the
  next tick.
- **Storage trait surface is sync** even though LanceDB is async-first
  — the Lance backend `block_on`s internally. Keeps call sites untouched.
- **Keep `main.rs` thin** — wire up the terminal, construct the app, run
  the loop. All real logic lives in modules.

## Global keybindings

Avoid `Ctrl-*` shortcuts — kludge runs inside zellij and Ctrl combos
collide with the multiplexer's keymap.

| Key            | Action                                  |
| -------------- | --------------------------------------- |
| `?`            | Toggle help overlay                     |
| `q`            | Quit (when chat not focused)            |
| `Tab` / `S-Tab`| Cycle tabs (when active tab doesn't capture input) |
| `Alt+Tab` / `Alt+S-Tab` | Cycle tabs — works even from input-capturing tabs |
| `1`..`9`       | Jump to tab N (when active tab doesn't capture input) |
| `Alt+1`..`Alt+9` | Jump to tab N from anywhere                |
| `Alt+P`        | Open the cross-app command palette (works from anywhere) |
| `i`            | Focus chat input                        |
| `<leader> i` (editor) | Focus chat input from inside a buffer    |
| `Esc`          | Defocus chat input → return to tab      |
| `\`            | Collapse / expand chat pane             |
| `!`            | Suspend to `$SHELL` (exit shell to return) |
| `~`            | Toggle the system / process popup overlay |

Per-tab keys (vim motions, ex commands, fold chords, …) live in each
tab's `CLAUDE.md` and source.

User-keymap additions go in `~/.kludge/keymaps.toml` — additive only;
built-ins always win for plain letters/digits. Globals with a modifier
(Alt/Ctrl) or F-key fire even from input-capturing tabs, so F2 →
`chat.focus` works from inside an editor buffer. See the file's
in-line comments for the full action list.

A persistent hint bar sits between the active tab body and the chat
pane. The full reference lives in the `?` overlay.

## Adding a new tab

See `.claude/skills/add-tab/SKILL.md` for the step-by-step. Short form:

1. `crates/kludge-tab-<name>/` with a `Cargo.toml` depending on
   `kludge-tab-api` + whichever shared layers you need
   (`kludge-storage`, `kludge-buffer`, `kludge-lsp`, etc.).
2. Implement `Tab` on your struct. Override `role()` if the tab
   fills a `TabRole` slot; default is `Other`.
3. Add the crate as a workspace member (already covered by
   `members = ["crates/*"]`), then as a dep on `kludge-core`. For
   core tabs, dep is mandatory; for addons, make it `optional = true`
   and add a `tab-<name>` feature flag.
4. Register the tab in `crates/kludge-core/src/app.rs::App::new`,
   wrapped in `#[cfg(feature = "tab-<name>")]` if it's an addon.

## Working agreements for AI contributors

- Prefer small, focused PRs that touch one crate at a time.
- Don't add a dependency without flagging it in the PR description.
- When adding a dep that the LanceDB-via-arrow stack already pulls in
  (anything in the `arrow-*` / `tokio` / `serde` families), check the
  version actually used by lancedb first — mismatched arrow versions
  silently break `Scannable` blanket impls.
- New public functions get a one-line doc comment; private helpers do
  not need comments unless the *why* is non-obvious.
- Tests live next to the code they cover (`#[cfg(test)] mod tests`).
- Cross-tab tests don't belong anywhere — keep tests per-crate and
  small, exercise integration by running the binary.
- Before claiming a UI change works, run the binary (`cargo run`) —
  type checks and unit tests do not catch layout regressions.
- `cargo test --workspace` is the smoke check. `cargo check
  --no-default-features -p kludge-core` covers the slim-build matrix
  (no addon tabs); add that before touching feature gating.

[Ratatui]: https://ratatui.rs
[LanceDB]: https://lancedb.github.io/lancedb/
[yazi]: https://github.com/sxyazi/yazi
[Bruno]: https://github.com/usebruno/bruno
