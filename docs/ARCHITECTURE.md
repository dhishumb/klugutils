# Architecture

`kludge` is a single-binary terminal app. The shell owns the screen, a
vector of tabs, and a chat pane. Each tab is independent; the chat pane can
optionally dispatch typed commands to whichever tab is focused.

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
counts. Workspaces (named buffer + split snapshots) persist in sled.

### Tab 4 — Git (lazygit-flavored)

Header with active repo + branch; three columns stacking
Branches + Log on the left, Status in the middle, Diff on the right
(read-only `editor::Buffer`). Stage/unstage/discard/commit on the
Status pane; `A` / `U` for stage-all / unstage-all; the Status title
shows live `staged N · unstaged M` counts and the rows render an
explicit `XY` glyph pair (left = index, right = working tree). `H`
opens a modal PR popup that shells out to `gh` (list / view / approve
/ comment / open-in-browser).

### Tab 5 — DB (sled browser + vector search)

```
┌────────────────┬─────────────────────────┬───────────────────────────┐
│ Trees          │ coder/index/chunks      │ { "path": "src/app.rs",   │
│   coder/index  │ ▌ sha256:a3f…           │   "start_line": 42,       │
│     chunks (12)│   sha256:b91…           │   "embedding": [0.12, …], │
│     meta (2)   │   …                     │   "content": "fn render…" │
│     hnsw (1)   │                         │ }                         │
│   chat         │                         │                           │
│     transcripts│                         │                           │
└────────────────┴─────────────────────────┴───────────────────────────┘
   trees (22%)         entries (33%)              detail (Fill)
```

Read-only browser. Trees are discovered from `db.tree_names()` so
anything new shows up automatically — no per-tree registration. Keys
load lazily in batches of 200 (`M` to load more). Values decode
JSON-shaped → pretty-print, otherwise hex preview. `v` opens an
inline vector-search prompt (results replace the entries column,
`Enter` jumps to the chunk's file in the Editor tab via
`OpenInEditorTab` + the same `pending_jump` plumbing the LSP
go-to-definition uses). The vector search shares the `Arc<Index>`
with the chat pane so its HNSW cache is warm.

## Module diagram

```mermaid
flowchart TB
    main[main.rs<br/>terminal setup + run loop]
    app[app.rs<br/>App shell: tabs + chat + terminal + focus]
    runtime[runtime.rs<br/>tokio multi-thread runtime]
    config[config.rs<br/>~/.kludge/config.toml]
    rules[rules.rs<br/>~/.kludge/rules.toml + project]
    store[store.rs<br/>shared sled::Db at ~/.kludge/db]
    term[term.rs<br/>portable-pty + vt100 + tui-term]

    subgraph tabs[src/tabs/]
        files[files.rs<br/>file explorer + inline editor]
        http[http.rs<br/>HTTP client]
        editor[editor.rs<br/>multi-buffer modal editor + LSP]
        git[git.rs<br/>repo browser + gh PRs]
        db[db.rs<br/>sled browser + vector search]
    end

    subgraph chat[src/chat.rs]
        chatpane[ChatPane<br/>transcript + scroll<br/>!apply state machine<br/>!agent CoderRun]
    end

    subgraph agents[src/agents/]
        manager[mod.rs<br/>AgentManager<br/>UserMsg / AgentEvent]
        acp[acp.rs<br/>JSON-RPC over stdio]
        echo[echo.rs<br/>in-process stub]
        embeddings[embeddings.rs<br/>EmbeddingClient + router]
        index[index.rs<br/>HNSW + sled chunks]
        plan[plan.rs<br/>Plan / PlanStep / extract_plan]
        router[router.rs<br/>rules + role tiebreak]
        coder[coder/<br/>Coder + decomposer + prompts]
    end

    main --> app
    main --> runtime
    main --> store
    main --> config
    app --> tabs
    app --> chat
    app --> term
    app --> index
    chat --> agents
    chat --> rules
    chat --> store
    chat --> runtime
    chat --> index
    db --> index
    tabs --> store
    tabs --> runtime
    agents --> runtime
```

`Arc<Index>` is constructed once in `app.rs` and shared between the
chat pane (writes via `!index`, reads for `!search` / `!agent`) and
the DB tab (read-only browser + vector search) — keeps the HNSW cache
in one place.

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

All trees live in a single sled DB at `~/.kludge/db/` (override with
`KLUDGE_DB_PATH`).

| Subsystem     | Tree namespace            | Notes                                              |
| ------------- | ------------------------- | -------------------------------------------------- |
| Files tab     | (none today)              | May add `files/bookmarks` later                    |
| HTTP client   | `http/collections`        | One blob per collection (vars + requests)          |
|               | `http/envs`               | Named variable sets + per-env cookie jar           |
|               | `http/history`            | Per-send log keyed by epoch micros (cap 1024)      |
|               | `http/meta`               | `active_env` pointer                               |
| Editor tab    | `editor/workspaces`       | Named buffer + split + explorer snapshots          |
| Chat          | `chat/transcripts`        | `!save <name>` snapshots                           |
| Coder index   | `coder/index/chunks`      | One JSON blob per chunk (path + content + embedding) |
|               | `coder/index/meta`        | Per-file mtime + chunk-id list (incremental re-embed) and the `dir_map` snapshot captured during `!index` |
|               | `coder/index/hnsw`        | Single bincoded `instant-distance` HnswMap blob   |

The DB tab (tab 5) discovers all of the above via `db.tree_names()`
and renders them with a generic JSON / hex-preview decoder, so anything
new persistence-wise shows up automatically without code changes there.

See `.claude/agents/sled-db-expert.md` for schema rules.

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
- **sled over sqlite** — zero-config embedded KV, no schema migrations
  needed up front, fast for the small datasets these tabs produce. Tradeoff:
  sled is single-process and the on-disk format isn't as portable.
- **Chat as a sibling, not a tab** — the chat pane has to be reachable while
  any tab is focused; making it a tab would force the user to leave their
  work to talk to it.
