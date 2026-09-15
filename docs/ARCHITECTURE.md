# Architecture

`kludge` is a single binary that plays two roles: a **server** holding
the state, and a thin **client** per terminal. The shell owns the
screen, a vector of tabs, and a chat pane. Each tab is independent; the
chat pane can optionally dispatch typed commands to whichever tab is
focused.

## Process model

```
terminal 1 ──┐                    ┌─ Session A: App + Terminal<WireBackend> ─┐
terminal 2 ──┼─ unix socket ──────┼─ Session B: App + Terminal<WireBackend> ─┼─ Services
terminal N ──┘   (cell diffs ↓)   └─ Session N: ...                          ┘  (Arc'd)
                 (key events ↑)         shared: ChatPane (one transcript)
```

Rendering happens **on the server**. That works because no tab crate
touches the terminal directly — every tab draws into a ratatui `Frame`,
which the server points at a `WireBackend` (see `crates/kludge-ipc`).
The client paints the resulting cell diffs and forwards input back.

Each session is a thread owning its own `App`, so clients get
independent views — Emacs frames, not mirrored screens. Sessions outlive
their client: closing a terminal detaches, and `kludge --attach <id>`
resumes with tab state intact.

`Services` holds what is shared once per server: the LanceDB handle, the
tokio runtime, `LspManager`, the coder `Index` and its embedding model,
`SysMonitor`, and the shared `ChatPane`. `DapManager` is deliberately
per-session — a debug session is single-controller.

Work that needs a real tty (suspend-to-shell, `fzf`, DAP adapter
installers) can't run on the server, so it is sent to the client as a
`ClientOp` and performed there.

`kludge --standalone` runs the old single-process build. It goes through
the same session loop via the `Frontend` trait, so it can't drift from
the daemon path.

## Screen layout

```
┌────────────────────────────────────────────────────────────┐
│ [1 Files] [2 HTTP] [3 Editor] [4 Git] [5 DB]               │  TabBar (1 row)
├────────────────────────────────────────────────────────────┤
│                                                            │
│                                                            │
│                  Active tab body                           │  Tab area
│                                                            │
│                                                            │
│                                                            │
├────────────────────────────────────────────────────────────┤
│ assistant: opened ./README.md                              │
│ user: show me the http history                             │  Chat pane
│ > █                                                        │  (collapsible)
└────────────────────────────────────────────────────────────┘
```

Heights from top to bottom: tab bar = 1 line, chat pane = `Min(5)` when
expanded / `Length(1)` when collapsed, tab area = `Fill(1)`.

### Tab 1 — Files (yazi-style three-pane)

```
┌─────────────┬─────────────┬──────────────────────────────┐
│ ../         │ ./          │ preview                      │
│             │             │                              │
│  src/       │  Cargo.toml │  [package]                   │
│  docs/      │ ▸README.md  │  name = "kludge"            │
│ ▸kludge/   │  src/       │  version = "0.1.0"           │
│  target/    │  target/    │  ...                         │
│             │             │                              │
└─────────────┴─────────────┴──────────────────────────────┘
   parent       current        preview of selection
   (20%)         (30%)         (50%, Fill)
```

- **Left** — parent directory listing, with the current directory
  highlighted.
- **Middle** — current directory listing; this is the focused pane.
- **Right** — preview of the selected entry: file contents for text,
  metadata for binary, child listing for directories.
- `h` / `l` (or `←` / `→`) navigate up/into; `j` / `k` move the cursor.

### Tab 2 — HTTP (Bruno-style)

```
┌──────────────┬───────────────────────────────────────────┐
│ Collections  │ GET ▾  https://api.example.com/users   ⏎ │
│              ├───────────────────────────────────────────┤
│ ▾ users      │ [Params] [Headers] [Body] [Auth] [Vars]   │
│   ▸ list     │                                           │
│   ▸ create   │  key            value                     │
│ ▸ orders     │  limit          50                        │
│              │  cursor                                   │
│              │                                           │
│              ├───────────────────────────────────────────┤
│              │ 200 OK · 142ms · 4.1KB                    │
│              │ [Body] [Headers] [Cookies]                │
│              │ {                                         │
│ [Envs ▾ dev] │   "users": [...]                          │
└──────────────┴───────────────────────────────────────────┘
   sidebar (25%)        request + response (Fill)
```

- **Left sidebar** — collection tree (folders + requests), env selector at
  the bottom.
- **Top bar** — method dropdown, URL input, send button.
- **Middle** — tabbed request editor: Params · Headers · Body · Auth · Vars.
- **Bottom** — response viewer: status line + tabs for Body · Headers ·
  Cookies. Split is roughly 50/50, draggable later.

### Tab 3 — Editor (multi-buffer modal)

Recursive splits, vim-style modal editing via `edtui`, syntect
highlighting, line-number gutter, file-tree explorer sidebar, and a
full LSP integration: diagnostics, completion (auto-trigger in insert
mode), hover (`K`), go-to-definition (`<leader> d`), code actions
(`<leader> a`), signature help (auto on `(` / `,`). Per-pane modeline
with mode badge / path / dirty marker / cursor / git branch / LSP
counts. Workspaces (named buffer + split snapshots) persist in
LanceDB.

### Tab 4 — Git (lazygit-flavored)

Header with active repo + branch; three columns stacking
Branches + Log on the left, Status in the middle, Diff on the right
(read-only `editor::Buffer`). Stage/unstage/discard/commit on the
Status pane; `A` / `U` for stage-all / unstage-all; the Status title
shows live `staged N · unstaged M` counts and the rows render an
explicit `XY` glyph pair (left = index, right = working tree). `H`
opens a modal PR popup that shells out to `gh` (list / view / approve
/ comment / open-in-browser).

### Tab 5 — DB (LanceDB browser + vector search)

```
┌────────────────┬─────────────────────────┬───────────────────────────┐
│ Tables         │ coder/index/chunks      │ { "path": "src/app.rs",   │
│   coder/index  │ ▌ sha256:a3f…           │   "start_line": 42,       │
│     chunks     │   sha256:b91…           │   "embedding": [0.12, …], │
│     meta       │   …                     │   "content": "fn render…" │
│   chat         │                         │ }                         │
│     transcripts│                         │                           │
│   notes        │                         │                           │
│     items      │                         │                           │
│     images     │                         │                           │
└────────────────┴─────────────────────────┴───────────────────────────┘
   tables (22%)         entries (33%)             detail (Fill)
```

Read-only browser. Tables are discovered via the LanceDB store's
listing so anything new shows up automatically — no per-table
registration. Rows load lazily in batches of 200 (`M` to load
more). Values decode JSON-shaped → pretty-print, otherwise hex
preview. `v` opens an inline vector-search prompt (results
replace the entries column, `Enter` jumps to the chunk's file in
the Editor tab via `OpenInEditorTab` + the same `pending_jump`
plumbing the LSP go-to-definition uses). The vector search shares
the `Arc<Index>` with the chat pane, which delegates cosine ANN to
LanceDB's native indexer (no separate HNSW blob to keep warm).

### Tab 6 — Notes

Vector-searchable markdown notebook. Each note is a row in the
`notes/items` LanceDB vector table, carrying title / body_md /
tags / pinned / category / attachments. The body is edited in an
inline `kludge-buffer` popup with vim modes. Image attachments
go to a sibling `notes/images` KV table keyed by sha256; refs in
the body use a `kludge://image/<id>` URL scheme so the renderer
can stack `Text` / `ImageRef` segments inline. Categories are
slash-delimited free-form paths; the list pane sorts by
(pinned, category, updated_at) and surfaces a magenta
`[category]` prefix per row.

### Tab 7 — Yoink

Read-only viewer over a yoink password vault file (master-password
unlock, grouped browse + search, tap-to-copy with auto-clearing
clipboard). Compile-gated by the `tab-yoink` feature on
`kludge-core` (default on); hide per-user with
`[yoink] enabled = false`. The vault never lives in
`~/.kludge/lance/` — it stays in the yoink TUI's own location
(default `~/.yoink/vault.yoink`).

### Tab 8 — Toonsmith

Viewer over the toonsmith agent store (read-side over
`~/.toonsmith/store.redb`) plus a thin client over the toonsmith
desktop API. Triggers agent runs via
`POST /agents/<n>/run`; falls back to printing an equivalent
curl command when the API isn't reachable. Compile-gated by
`tab-toonsmith` (default on); hide with
`[toonsmith] enabled = false`.

## Module diagram

By v1.0.0 the monolithic crate was peeled apart into a workspace —
each tab is its own crate under `crates/kludge-tab-*`; shared
layers (storage, LSP, DAP, buffer, agents, config, tab-api) sit
alongside them. The binary is built from `kludge-core`.

```mermaid
flowchart TB
    main[kludge-core/main.rs<br/>terminal setup + run loop]
    app[kludge-core/app.rs<br/>App shell: tabs + chat + terminal + focus]
    runtime[kludge-core/runtime.rs<br/>tokio multi-thread runtime]
    config[kludge-config<br/>~/.kludge/config.toml]
    rules[kludge-core/rules.rs<br/>~/.kludge/rules.toml + project — incl. AST lints]
    storage[kludge-storage<br/>KvStore + VectorStore traits<br/>LanceStore impl + SledStore migrator]
    term[kludge-core/term.rs<br/>portable-pty + vt100 + tui-term]

    subgraph tabcrates[crates/kludge-tab-*]
        files[kludge-tab-explorer]
        http[kludge-tab-http]
        editor[kludge-tab-editor]
        git[kludge-tab-git]
        db[kludge-tab-db]
        notes[kludge-tab-notes]
        yoink[kludge-tab-yoink]
        toonsmith[kludge-tab-toonsmith]
    end

    subgraph chat[kludge-core/chat.rs]
        chatpane[ChatPane<br/>transcript + scroll<br/>!apply state machine<br/>!agent CoderRun + !resume]
    end

    subgraph agents[kludge-agents]
        manager[lib.rs<br/>AgentManager<br/>UserMsg / AgentEvent]
        acp[acp.rs / ollama.rs / echo.rs<br/>per-backend adapters]
        embeddings[embeddings.rs<br/>EmbeddingClient + router]
        index[index.rs<br/>LanceDB chunks + multi-hop]
        plan[plan.rs<br/>Plan / PlanStep / extract_plan]
        router[router.rs<br/>rules + role tiebreak]
        coder[coder/<br/>Coder + decomposer + step_dag + prompts]
    end

    lsp[kludge-lsp<br/>async-lsp wrapper + LangRegistry]
    dap[kludge-dap<br/>DAP client + session manager]
    buffer[kludge-buffer<br/>vim-modal Buffer<br/>shared by editor / git / notes]

    main --> app
    main --> runtime
    main --> storage
    main --> config
    app --> tabcrates
    app --> chat
    app --> term
    app --> index
    editor --> lsp
    editor --> dap
    editor --> buffer
    git --> buffer
    notes --> buffer
    chat --> agents
    chat --> rules
    chat --> storage
    chat --> runtime
    chat --> index
    db --> index
    tabcrates --> storage
    tabcrates --> runtime
    agents --> runtime
```

`Arc<Index>` is constructed once in `app.rs` and shared between the
chat pane (writes via `!index`, reads for `!search` / `!agent` —
including the multi-hop layer) and the DB tab (read-only browser
+ vector search). LanceDB handles ANN indexing natively, so the
"warm cache" concern from the old HNSW design is gone.

## Data flow: a key press

```mermaid
sequenceDiagram
    participant Term as crossterm
    participant App as App shell
    participant Chat as Chat pane
    participant Tab as Active tab
    participant Worker as Worker task

    Term->>App: KeyEvent
    alt chat focused
        App->>Chat: handle_event
        Chat->>Worker: spawn (LLM / HTTP / …)
        Worker-->>Chat: Result via mpsc
        Chat->>Tab: ChatCommand (optional)
        Tab-->>Chat: ChatReply (optional)
    else tab focused
        App->>Tab: handle_event
        Tab->>Worker: spawn (HTTP / disk / …)
        Worker-->>Tab: Result via mpsc
    end
    App->>App: redraw
```

The render loop never blocks on I/O. Long work is spawned onto a worker;
results land on an `mpsc::Receiver` that the shell polls each tick (with a
short `crossterm::event::poll` timeout so a quiet UI still advances).

## Persistence

All tables live in a single LanceDB store at `~/.kludge/lance/`
(override with `KLUDGE_LANCE_PATH`). The store exposes two trait
surfaces — `KvStore` (binary key → binary value) and `VectorStore`
(id + embedding + payload_json) — backed by the same underlying
LanceDB connection.

| Subsystem     | Table                     | Kind   | Notes                                              |
| ------------- | ------------------------- | ------ | -------------------------------------------------- |
| HTTP client   | `http/collections`        | KV     | One blob per collection (vars + requests)          |
|               | `http/envs`               | KV     | Named variable sets + per-env cookie jar           |
|               | `http/history`            | KV     | Per-send log keyed by epoch micros (cap 1024)      |
|               | `http/meta`               | KV     | `active_env` pointer                               |
| Editor tab    | `editor/workspaces`       | KV     | Named buffer + split + explorer snapshots          |
|               | `editor/breakpoints`      | KV     | DAP breakpoints per file                           |
| Chat          | `chat/transcripts`        | KV     | `!save <name>` snapshots                           |
| Coder index   | `coder/index/chunks`      | vector | One row per chunk (id · embedding · payload_json)  |
|               | `coder/index/meta`        | KV     | Per-file mtime + chunk-id list (incremental re-embed) and the `dir_map` snapshot captured during `!index` |
| Coder runs    | `coder/runs`              | KV     | Persisted `PersistedRun` records (incl. in-flight resume payload) for `!runs` / `!resume` |
| Notes         | `notes/items`             | vector | One row per note (title · body_md · tags · pinned · category · attachments) |
|               | `notes/images`            | KV     | Raw image bytes keyed by sha256 (referenced from `notes/items` via `kludge://image/<id>`) |
| Yoink         | (read-only over the standalone vault file — not in `~/.kludge/lance/`) | — | — |
| Toonsmith     | (read-only over the toonsmith store at `~/.toonsmith/store.redb`)      | — | — |

The DB tab (tab 5) discovers all of the above via the store's
generic listing and renders them with a JSON / hex-preview decoder,
so anything new persistence-wise shows up automatically without
code changes there.

See `.claude/agents/sled-db-expert.md` for the legacy sled migrator
schema (sled is read-only via `kludge migrate-sled`).

Config files live next to the DB:

| Path                                  | Purpose                            |
| ------------------------------------- | ---------------------------------- |
| `~/.kludge/config.toml`               | App config (chat / router / agents) |
| `~/.kludge/rules.toml`                | User rules (system prompt + lints)  |
| `<repo>/.kludge/rules.toml`           | Project rules (override user)      |

## Threading model

- **Main thread** drives the render loop and owns all UI state.
- **Tokio runtime** (multi-thread) hosts worker tasks for HTTP, LLM, and any
  disk I/O that might block.
- **Communication is one-way per channel**: shell → worker via owned message
  or function call; worker → shell via `mpsc::UnboundedSender<Msg>`. The
  shell drains the receiver each tick.

## Why these choices

- **Ratatui over cursive/tui-rs forks** — actively maintained, idiomatic
  immediate-mode model fits a chat-driven app well.
- **LanceDB over sled or sqlite** — single embedded store backs both
  KV-shaped tables (small JSON blobs per row) and vector-shaped
  tables (cosine ANN over embedding columns). No schema migrations
  needed up front; native ANN replaces the v0-era `instant-distance`
  HNSW + brute-force fallback. (sled is kept around for the
  `kludge migrate-sled` import path; not used at runtime.)
- **Chat as a sibling, not a tab** — the chat pane has to be reachable while
  any tab is focused; making it a tab would force the user to leave their
  work to talk to it.
