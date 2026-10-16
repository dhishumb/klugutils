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

`Services` holds what is shared once per server: the store (one SQLite
file: KV, vectors, full text), the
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
│ [1 Editor] [2 Git] [3 HTTP] [4 Cloud] [5 Notes] ...        │  TabBar (1 row, [ui] tabs order)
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
│ Collections  │ GET v  https://api.example.com/users   ⏎ │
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
mode), hover (`K`), go-to-definition (`<leader> r d`), code actions
(`<leader> a`), signature help (auto on `(` / `,`). Per-pane modeline
with mode badge / path / dirty marker / cursor / git branch / LSP
counts. Workspaces (named buffer + split snapshots) persist in
the store.

### Tab 4 — Git (lazygit-flavored)

Header with active repo + branch; three columns stacking
Branches + Log on the left, Status in the middle, Diff on the right
(read-only `editor::Buffer`). Stage/unstage/discard/commit on the
Status pane; `A` / `U` for stage-all / unstage-all; the Status title
shows live `staged N | unstaged M` counts and the rows render an
explicit `XY` glyph pair (left = index, right = working tree). `H`
opens a modal PR popup that shells out to `gh` (list / view / approve
/ comment / open-in-browser).

### Tab 5 — DB (store browser + vector search; the Notes tab's second view)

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

Read-only browser. Tables are discovered via the store's table
listing so anything new shows up automatically — no per-table
registration. Rows load lazily in batches of 200 (`M` to load
more). Values decode JSON-shaped → pretty-print, otherwise hex
preview. `v` opens an inline vector-search prompt (results
replace the entries column, `Enter` jumps to the chunk's file in
the Editor tab via `OpenInEditorTab` + the same `pending_jump`
plumbing the LSP go-to-definition uses). The vector search shares
the `Arc<Index>` with the chat pane, which delegates cosine KNN to
sqlite-vec (exact; no separate HNSW blob to keep warm). `/` on
`notes/items` is the store's full-text search.

### Tab 6 — Notes

Vector- and full-text-searchable markdown notebook. Each note is a row
in the `notes/items` vector table (and the store's `fts_notes` index),
carrying title / body_md /
tags / pinned / category / attachments. The body is edited in an
inline `kludge-buffer` popup with vim modes. Image attachments
go to a sibling `notes/images` KV table keyed by sha256; refs in
the body use a `kludge://image/<id>` URL scheme so the renderer
can stack `Text` / `ImageRef` segments inline. Categories are
slash-delimited free-form paths; the list pane sorts by
(pinned, category, updated_at) and surfaces a magenta
`[category]` prefix per row.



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
    config[kludge-config<br/>the config document]
    rules[kludge-core/rules.rs<br/>rules document + project file — incl. AST lints]
    storage[kludge-storage<br/>KvStore + VectorStore + TextSearch<br/>SqliteStore: sqlite-vec + FTS5<br/>3.x migrator + SledStore]
    term[kludge-core/term.rs<br/>portable-pty + vt100 + tui-term]

    subgraph tabcrates[crates/kludge-tab-*]
        files[kludge-tab-explorer]
        http[kludge-tab-http]
        editor[kludge-tab-editor]
        git[kludge-tab-git]
        db[kludge-tab-db]
        notes[kludge-tab-notes]
        settings[kludge-tab-settings]
        cloud[kludge-tab-cloud<br/>Valkey / S3 / DynamoDB]
    end

    subgraph chat[kludge-core/chat.rs]
        chatpane[ChatPane<br/>transcript + scroll<br/>!apply state machine<br/>!agent CoderRun + !resume]
    end

    subgraph kg[kludge-kg]
        index[index.rs + hybrid.rs<br/>symbols, item chunks,<br/>vec0 + FTS5 hybrid search, uses edges]
    end

    subgraph agents[kludge-agents]
        manager[lib.rs<br/>AgentManager<br/>UserMsg / AgentEvent]
        acp[acp.rs / ollama.rs / echo.rs<br/>per-backend adapters]
        embeddings[embeddings.rs<br/>EmbeddingClient + router]
        kgemb[embeddings::KgEmbedder<br/>EmbeddingClient as kludge_kg::Embedder]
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
    settings --> buffer
    settings --> storage
    cloud --> storage
    chat --> agents
    chat --> rules
    chat --> storage
    chat --> runtime
    chat --> index
    db --> index
    tabcrates --> storage
    tabcrates --> runtime
    agents --> runtime
    agents --> kg
    kgemb --> index
    kg --> storage
```

`Arc<Index>` (`kludge-kg`, re-exported as `kludge_agents::index`) is
constructed once in `app.rs` over the store and a `KgEmbedder` (the
shared `EmbeddingClient`), and shared between the chat pane (writes via
`!index`, reads for `!search` / `!agent` / chat RAG), the search
modal's Semantic / Ask, Notes' Related code, the DB view (read-only
browser + vector search) and the server's `KgIndex` handler (`kludge kg
index` with a server running). Search is hybrid: the vector list and
the full-text list (`fts_kg_chunks`) fused by reciprocal rank, the
chunks of a symbol the query names first. sqlite-vec answers the cosine KNN exactly from the
file, so the "warm cache" concern from the old HNSW design is gone.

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

All tables live in one SQLite file, `~/.kludge/kludge.db` (override
with `KLUDGE_DB_PATH`; WAL journal, one writer connection and a few
readers). The store exposes three trait surfaces — `KvStore` (binary
key → binary value: rows of one `kv(tbl, key, value)` table),
`VectorStore` (id + embedding + payload JSON: a sqlite-vec `vec0` table
per vector table, exact cosine KNN) and `TextSearch` (FTS5 indexes the
store keeps in step with `notes/items`, `http/history` +
`http/history_body` and `kg/symbols`, plus `fts_kg_chunks`, which the
code index feeds itself). Schema and details: `crates/kludge-storage/CLAUDE.md`.

4.0 replaced the LanceDB directory (`~/.kludge/lance/`) with this file:
the first 4.0 start copies every table, verifies every row and 20
vector searches per table, and keeps the old directory as
`~/.kludge/lance.bak-<time>/` (`kludge migrate-lance` by hand, `kludge
db restore-lance` to put a backup back). The old reader is the cargo
feature `lance-migrate`, default-on in 4.0.x only.

| Subsystem     | Table                     | Kind   | Notes                                              |
| ------------- | ------------------------- | ------ | -------------------------------------------------- |
| HTTP client   | `http/collections`        | KV     | One blob per collection (vars + requests)          |
|               | `http/envs`               | KV     | Named variable sets + per-env cookie jar           |
|               | `http/history`            | KV     | Per-send log keyed by epoch micros (cap 1024); full-text indexed with `http/history_body` |
|               | `http/meta`               | KV     | `active_env` pointer                               |
| Editor tab    | `editor/workspaces`       | KV     | Named buffer + split + explorer snapshots          |
|               | `editor/breakpoints`      | KV     | DAP breakpoints per file                           |
| Chat          | `chat/transcripts`        | KV     | `!save <name>` snapshots                           |
| Coder index   | `coder/index/chunks`      | vector | One row per chunk (id · embedding · payload_json)  |
|               | `coder/index/meta`        | KV     | Per-file mtime + chunk-id list (incremental re-embed) and the `dir_map` snapshot captured during `!index` |
|               | `kg/symbols`              | KV     | One row per declaration (`repo \0 path \0 qualname` -> JSON); full-text indexed (`fts_kg_symbols`) |
|               | `kg/names`                | KV     | Exact name / qualname lookup rows for the hybrid search's name lift and `kludge kg symbol` |
|               | `kg/edges`                | KV     | `uses` edges, both directions (`out` / `in` prefixes) |
|               | `kg/meta`                 | KV     | The index version (`5`), overall and per root |
| Coder runs    | `coder/runs`              | KV     | Persisted `PersistedRun` records (incl. in-flight resume payload) for `!runs` / `!resume` |
| Notes         | `notes/items`             | vector | One row per note (title · body_md · tags · pinned · category · attachments); full-text indexed (`fts_notes`) |
|               | `notes/images`            | KV     | Raw image bytes keyed by sha256 (referenced from `notes/items` via `kludge://image/<id>`) |

The DB tab (tab 5) discovers all of the above via the store's
generic listing and renders them with a JSON / hex-preview decoder,
so anything new persistence-wise shows up automatically without
code changes there.

See `.claude/agents/sled-db-expert.md` for the legacy sled migrator
schema (sled is read-only via `kludge migrate-sled`).

Config files live next to the DB:

| Path                                  | Purpose                            |
| ------------------------------------- | ---------------------------------- |
| `~/.kludge/kludge.db` `config/docs`   | Config documents: config / keymaps / debug / rules / profile:<name> (+ `config/history`) |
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
- **SQLite (+ sqlite-vec + FTS5) over LanceDB** (4.0) — kludge's store
  is a few dozen small KV tables and two vector tables read and written
  a row at a time. LanceDB, built for columnar bulk scans, cost the
  longest builds and the biggest dependency set, an async API behind a
  sync trait, and a compaction story (every write a new version). One
  SQLite file answers row-at-a-time calls in microseconds, sqlite-vec
  gives exact cosine KNN for the index sizes kludge has, and FTS5 adds
  the full-text search the Notes and HTTP history `/` use. (sled is
  kept for the `kludge migrate-sled` import path; not used at runtime.)
- **Chat as a sibling, not a tab** — the chat pane has to be reachable while
  any tab is focused; making it a tab would force the user to leave their
  work to talk to it.
