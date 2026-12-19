# kludge — agent instructions

A terminal UI workbench built with [Ratatui]. Each tab hosts an independent
tool (reached by `<leader> <leader> <letter>` or a digit, built on first
visit); a persistent chat agent at the bottom can drive any tab.

kludge runs Emacs-style: a long-lived **server** owns the state, and each
terminal runs a thin **client** attached over a Unix socket. Ten terminals
share one database handle, one language server per project, one embedding
model and one chat conversation — and a session outlives the terminal it
was launched from, so a crashed terminal reattaches instead of starting
over.

This file is the durable contract between contributors (human or AI) and the
project. Update it when architecture, conventions, or planned tabs change.

## Goal

Build a single binary that bundles a growing set of terminal utilities behind
one consistent interface:

- **Tab 1 — Editor.** Vim-modal text editor (powered by a vendored `edtui`) with code folding,
  syntect highlighting, an LSP bridge for diagnostics, and a DAP bridge
  for step-debugging. Multi-buffer with arbitrary recursive splits.
  Inherits the host terminal's palette — no painted background.
- **Tab 2 — Git.** lazygit-flavored browser: repo dropdown from
  `[git] repos`, panes for branches / status / log, with PRs / stashes /
  a diff preview on the right; inline commit + push/pull + `gh` PR
  integration. `Enter` on a file, commit, PR or stash opens the
  full-tab review view (file list + collapsible in-process diffs,
  viewed marks, hunk / line staging).
- **Tab 3 — HTTP client.** [Bruno]-style layout: left sidebar with the
  collection tree, top bar with method + URL + send, tabbed middle pane for
  request params/headers/body/auth, and a response pane underneath showing
  status/headers/body. Collections, history (full-text searchable,
  response bodies included), and environments persisted in the embedded
  [SQLite] store. **Entries** (8.1): named sets of vars / body / headers
  per collection, picked at send time (`n` in a request tab, `--entry`),
  made by `kludge http import --curl` or the tab's `I` (the curl
  import form, 8.6) when the curl matches a request;
  `kludge http export` writes Postman / curl / hurl with no secret value.
- **Tab 4 — Cloud (addon).** Valkey / S3 / DynamoDB / Vault / Lambda
  browser (`1 Valkey  2 S3  3 DynamoDB  4 Vault  5 Lambda`; Adapt, with
  no digit, opens with `A` on a Valkey key in the keys pane) over the
  active profile's credentials (static keys, or an account login: Ping
  SSO or a `CLOUD_LOGIN_CMD`), cached in memory per session. Valkey
  connections are managed in the app (`cloud/valkey`: `n` / `e` / `d`,
  `Enter` connects; `kludge cloud valkey`). The Vault view reads
  HashiCorp Vault KV v2 through Vault's AWS IAM auth (`VAULT_ADDRESS`;
  values masked until revealed; strictly read-only, no export; the
  token in memory only). No AWS SDK:
  SigV4 and RESP in-crate; clients behind traits with mocks. Read-only
  unless `[cloud] allow_writes`; writes confirm.
- **Tab 5 — Notes (addon).** Markdown notes persisted as rows in the
  `notes/items` vector table. Inline editor, vector search; Obsidian-
  style links (`[[Title#Heading|alias]]`, code links `[[file.rs#fn]]`),
  backlinks with lines, Related (embeddings), a link graph, trash,
  templates and a daily note; `kludge notes import` / `I` from a folder,
  and `[notes] vault` keeps every note as a file too, synced both ways.
  Its second view is the **DB browser** (`1 Notes | 2 DB` across the
  top; `1` / `2` pick a view and `]` / `[` cycle, the Cloud tab's pattern,
  while nothing is typed - `3`..`9` still jump tabs): a read-only-by-default browser over the embedded
  store (rows, sizes, `e` edit a text row through its owner's store,
  delete / drop / compact) plus vector-search over
  the coder index - the `kludge-tab-db` crate, embedded behind
  `tab-db`; it is no longer a tab of its own.
- **Tab 6 — Settings (addon).** The config documents (`config`,
  `keymaps`, `debug`, `rules`, and the config overlays stored as
  `profile:<name>`, shown as `overlay:<name>`) as a property grid over
  `toml_edit` (comments survive), a raw-TOML mode validated by the real
  parsers, and history with restore. A save reloads every session. Also
  the **profiles** - `KEY=value` sets with an `[http]` part (`{{KEY}}`)
  and an `[env]` part (exported to what the session spawns) - in the
  shared profile grid (`kludge_tab_api::profile_grid`), which the HTTP
  tab's sidebar uses too. "Profile" means only these; config overlays
  are "overlays".
- **Tab 7 — File explorer.** Three-pane [yazi]-style layout: parent
  directory · current directory · preview of the selection (file contents
  for text, metadata for binary, child listing for directories). Browse,
  preview, open, move/copy/trash/delete files (marks drive every bulk op,
  bulk rename in a vim buffer); filter, sort, bookmarks, sizes.
- **Tab order.** The default above is `[ui] tabs` (`editor git http
  cloud notes settings files`); a config can reorder it, unlisted tabs
  follow. Nothing may route by position: role-y routes go through the
  `TabRole` map, the rest by name (`App::activate_named`).
- **Lazy tabs.** A session builds only the tab it starts on; every other
  tab is built the first time anything reaches it (a chord, a digit, the
  palette, a role route like Files opening a file in the Editor) -
  `App::ensure_built`. `kludge server status` lists each session's built
  tabs.
- **Bottom chat pane.** Always-on chat agent that routes to ollama /
  ACP-backed agents (claude / aider / copilot) / the in-process local
  model (`kind = "local"`). Can dispatch typed commands to the active tab.
- **Future tabs.** Add as needed — see `.claude/skills/add-tab`.

## Tech stack

| Concern              | Crate                       | Notes                                  |
| -------------------- | --------------------------- | -------------------------------------- |
| TUI framework        | `ratatui` 0.30              |                                         |
| Terminal backend     | `crossterm` 0.29            |                                         |
| Error reporting      | `color-eyre` 0.6            |                                         |
| Storage (KV + vec + text) | `rusqlite` 0.41 (`bundled-sqlcipher`: SQLCipher 4.19.0 / SQLite 3.53.4 over CommonCrypto on macOS, `bundled-sqlcipher-vendored-openssl` elsewhere) + `security-framework` 3.7 | All persistence: one encrypted file, `~/.kludge/kludge.db` (WAL; 7.0), keyed by a raw 32-byte key in the macOS Keychain (service `dev.dhishumb.kludge`, account `db-key`; any other data dir `db-key-<12 hex>`) - on Linux (8.10.0) the Secret Service under the same names, through `keyring` 3 (`sync-secret-service`, as Ply and Yoink); a plaintext 6.x (or older: Linux's 5.5.0) file is converted on the first open. KV tables are `tbl` values of one `kv(tbl, key, value)` table; see `crates/kludge-storage/CLAUDE.md` |
| Vector search        | `sqlite-vec` 0.1.10-alpha.4, **vendored** in `vendor/sqlite-vec` | One `vec0` table per vector table (`distance_metric=cosine`, exact KNN). Vendored because the crates.io package misses two of its C files; built with DiskANN / rescore off |
| Full-text search     | SQLite FTS5 (in the bundled SQLite) | `fts_notes` (Notes `/`, the DB view's `/` on `notes/items`), `fts_http_history` (HTTP history `/`, bodies included), `fts_kg_symbols` (the code index's symbols); kept in step by the store itself. `fts_kg_chunks` (the code chunks' text, the full-text half of the hybrid search) is fed by the index run, dropped with its vector by the store |
| HTTP                 | `reqwest` 0.12 (rustls)     | HTTP client tab + ollama / openai-compat / azure-oauth chat + embeddings |
| In-process embeddings | `fastembed` 4 (+ ORT)      | `[router.embeddings] backend = "bundled"` — air-gap-friendly. Behind feature `bundled-embeddings` (default-on), drop with `--no-default-features` |
| In-process LLM        | `aalpaca-lite`, **vendored** in `vendor/aalpaca-lite` (aalpaca 6252f9b, MIT, the owner's) | `kind = "local"` agents: GGUF, llama 3 / qwen chat templates, the JSON-schema sampler, Metal kernels on macOS (`objc2-metal` 0.3, the only new crate), the portable CPU path elsewhere. Feature `bundled-llm` (default-on); built at `opt-level = 3`. Loads on the first local turn, drops after `[router.local] idle_unload_minutes`. See `vendor/aalpaca-lite/VENDORED.md` |
| Bundled tarball       | `flate2` 1 + `tar` 0.4      | `kludge fetch-models` extracts the bundled-embedder release asset (small crates of their own since the 4.0 store change; `flate2` also comes with reqwest's gzip). |
| Async runtime        | `tokio` 1                   | Worker thread for HTTP / LSP / DAP / pty / coder loop and the embedder; storage needs none |
| Serialization        | `serde` + `serde_json`      | Request/response models, payloads      |
| TOML config          | `toml` 0.8                  | The `config` / `keymaps` / `debug` / `rules` / `profile:<name>` documents, stored as TOML text in the database (`kludge_storage::ConfigStore`); `<repo>/.kludge/rules.toml` stays a file |
| TOML editing         | `toml_edit` 0.22            | The Settings tab's property grid (comments and order survive an edit). Already in the tree via `toml` — zero added bytes. |
| Syntax highlighting  | `syntect` 5                 | Files-tab text preview                  |
| Inline images        | `ratatui-image` 10 + `image`| Files-tab image preview                 |
| SVG rasterization    | `resvg` 0.47                | Files-tab SVG preview                   |
| Modal text editor    | `edtui` 0.11.3, **vendored** in `vendor/edtui` | Editor tab + Git commit / PR / Notes inline editors. Patched in-tree (`[patch.crates-io]` in the root `Cargo.toml`): hidden rows for folding, extra vim actions. Every hunk is tagged `KLUDGE-PATCH:`; upgrade by rebasing those hunks — see `crates/kludge-buffer/CLAUDE.md` |
| LSP client           | `async-lsp` 0.2 + `lsp-types` 0.95 + `tower` 0.5 + `tokio-util` | Editor LSP integration + tokio↔futures bridge |
| DAP client           | hand-rolled (`kludge-dap`)  | Same `Content-Length:` framing as LSP, but JSON-RPC-style messages with `type:` discriminator |
| Inline pty terminal  | `portable-pty` 0.9 + `vt100` 0.16 + `tui-term` 0.3 | Backtick-toggle terminal in chat slot |
| Diff rendering       | `similar` 2                 | `!apply` step previews                  |
| Clipboard            | `arboard` 3                 | Every copy (vim yanks, `Y`, the tabs' copies). On Linux the server holds one handle for its life (`clipboard_hold.rs`, 8.10.0) so an X11 copy outlives its handle |
| Repo walker          | `ignore` 0.4                | gitignore-aware walk for `!index`       |
| Hashing              | `sha2` 0.10 (+ `md-5` 0.10) | Chunk-id derivation + note-id derivation; `md-5` is the HTTP tab's Digest / NTLM MD5 - MD4 is in-crate |
| Recovery key         | `age` 0.11.5 (no default features) | 7.1: the store key sealed to the user's X25519 recovery recipient (`db-key.age`), opened by `kludge db recover`; kludge-storage `recovery.rs` |
| Lint-rule engine     | `regex` 1 + `globset` 0.4   | `[[lints]]` deny / require regexes      |
| Client/server IPC    | `bincode` 1 + `std::os::unix::net` | Length-prefixed frames over a Unix socket. |
| Help retrieval       | in-crate BM25 + the shared embedder | `kludge-core` `help_corpus.rs` (6.3): the key reference (`docs/guides/keys.md`, generated from the tabs' `HelpTable`s and checked by a test) and the other `docs/guides/*.md` shipped with `include_str!`, chunked, ranked (BM25 fused with the vectors), packed for `help = "retrieved"` agents (the local model), each answer ending with a `sources:` line; a question index (`docs/slm/help-queries.jsonl`, users' words per section) is extra retrieval text; vectors cached in KV `chat/help_vectors`; `kludge slm recall` measures it. **The key search** (7.6, `help_keys.rs`): one entry per key line of the same corpus (`- `key` - what` lines, backticked table rows, commented `kludge ...` lines of fenced blocks) plus every CLI verb of the areas' `VERBS` tables, the question index on each entry of its section; BM25 fused with the cosine of the entry texts and of the questions (BGE query prefix for a BGE model), an exact key first; the vectors in the vector table `help/keys` (one row per distinct text, its model in `vec/meta`, the corpus hash in KV `help/meta`), built on first use - by the server on a `kludge-help-keys` thread (text only meanwhile), by `kludge keys` in its own process - and rebuilt by the re-embed pass for another model. It answers `kludge keys` and every help question to a `help = "search"` agent (the `kind = "local"` default), with no model; `measure_key_search` (`#[ignore]`) scores it on `chat-eval.jsonl`. No new crate |
| Fuzzy matching       | `nucleo-matcher` 0.3        | `?` help modal only — returns match indices for highlighting. The palette keeps its hand-rolled scorer. |

Add dependencies only when a tab actually needs them — keep the binary lean.

## Workspace layout

Cargo workspace; each tab + the shared layers live in their own crate
under `crates/`. The binary is built from `kludge-core`.

```
kludge-core/             # bin crate — app shell, main, chat, runtime, sysmon, term
kludge-tab-api/          # Tab trait, TabAction, ChatContext, SessionCtx (+ child env), shared UI: overlay, whichkey, form, profile_grid
kludge-profiles/         # the pure profile model: EnvProfile (http + env parts), .env parse / write, the secret-key rule
kludge-ipc/              # server<->client wire protocol + WireBackend (cell-diff streaming)
kludge-storage/          # KvStore + VectorStore + TextSearch traits, SqliteStore (sqlite-vec, FTS5), the key, the recovery blob
kludge-log/              # log lines: the stamp, the writers' lock, the one-hour retention trim (std only)
kludge-idle/             # the memory rule's parts: a last-used stamp (IdleMap), the hourly Sweeper, an injectable Clock (std only)
kludge-scenario/         # dev-only: the scenario harness (a pty + vt100 screen, scratch homes, a fake Issei / debug adapter); docs/TESTING.md
vendor/sqlite-vec/       # sqlite-vec 0.1.10-alpha.4 (MIT), vendored: the published package misses two C files
kludge-buffer/           # vim-modal Buffer (shared by editor / git / notes inline edits)
kludge-lsp/              # async-lsp wrapper, server actor, lang registry
kludge-dap/              # DAP client — protocol, framing, manager actor, config
kludge-config/           # `config` document schema + parsing (text in, `Config` out)
kludge-agents/           # ACP/ollama/echo/copilot/aider router + EmbeddingClient (+ KgEmbedder) + the coder layer; re-exports kludge-kg's index
kludge-kg/               # the code index: symbol scanner, item-shaped chunks, hybrid search (vectors + FTS5 + exact names), `uses` edges, `kludge kg`'s backend
kludge-oauth/            # OAuth token presets: the preset table (the overlay file), profile-key resolution, cache key. Pure: no HTTP, no storage
kludge-sigv4/            # AWS Signature Version 4 over sha2 (the Cloud tab's S3 / DynamoDB / ElastiCache IAM, the HTTP tab's SigV4 auth); only built with one of those two addons
kludge-tab-explorer/     # core (files / yazi-style)
kludge-tab-editor/       # core (multi-buffer + splits + LSP + breakpoints)
kludge-tab-git/          # core (lazygit-flavored + gh PRs)
kludge-tab-http/         # addon, feature `tab-http` (default-on)
kludge-tab-db/           # addon, feature `tab-db` (default-on; implies `tab-notes`) — the Notes tab's DB view
kludge-tab-notes/        # addon, feature `tab-notes` (default-on)
kludge-tab-settings/     # addon, feature `tab-settings` (default-on)
kludge-tab-cloud/        # addon, feature `tab-cloud` (default-on) — Valkey / S3 / DynamoDB / Vault / Lambda
kludge-agent-azure-oauth/ # addon, feature `agent-azure` (default-OFF) — Azure OpenAI via APIM + OAuth
vendor/edtui/            # edtui 0.11.3 (MIT) with KLUDGE-PATCH hunks — a workspace member, so its tests run too
vendor/aalpaca-lite/     # the in-process LLM: aalpaca 6252f9b's engine + leaf crates (crates/*), a sync `Model` front; VENDORED.md lists every cut
```

Addon tab crates are pulled in via `optional = true` deps on `kludge-core`,
gated by `tab-http` / `tab-db` / `tab-notes` / `tab-settings` / `tab-cloud` features
(`tab-db` is the Notes tab's DB view: core hands a `DbTab` to
`NotesTab::with_db_view` as a `Box<dyn Tab>`, so the Notes crate still
never depends on the DB crate). Every crate lives
in this repo, except one (8.8.0): `klug-paths` (`shared/klug-paths` of
the klugutils monorepo, a path dependency of kludge-storage, -config,
-core and -dap), the one copy of where every product keeps its data, its
socket and its Keychain account; so kludge builds from a klugutils
checkout. `cargo check
-p kludge-core --no-default-features` produces a slim build of just the
core tabs (Explorer / Editor / Git). No tab crate depends on another
tab crate — cross-tab communication routes through `TabAction` only.

Addon **agent** crates follow the same pattern but go through
`kludge_agents::AgentFactory` registration instead of the `Tab` trait.
`crates/kludge-agent-azure-oauth/` is the reference shape; it is
default-off and no install needs it (the work build is the default
one). `scripts/install.sh` builds the checkout it runs from with the
features `--features` / `KLUDGE_FEATURES` name, else the ones the last
install recorded in `~/.kludge/install.json`, else the defaults (7.1.1;
`scripts/install-lib.sh`, tested by `scripts/test-install-lib.sh`), and
refuses a binary whose `--version` is not the workspace version. Built-in kinds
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
  / full-text traits, the SQLite schema, opening the store
- [`kludge-agents`](crates/kludge-agents/CLAUDE.md) — router rules,
  the embedder (`KgEmbedder`), the coder layer
- [`kludge-kg`](crates/kludge-kg/CLAUDE.md) — the code index: symbols,
  item chunks, hybrid search, `uses` edges, the `kg/*` tables
- [`kludge-lsp`](crates/kludge-lsp/CLAUDE.md) — diagnostics,
  completion, hover, go-to-def, code actions, signature help
- [`kludge-dap`](crates/kludge-dap/CLAUDE.md) — adapter discovery,
  pre_launch, vscode-js-debug parent/child sessions
- [`kludge-buffer`](crates/kludge-buffer/CLAUDE.md) — vim-modal Buffer
  shared by editor / git / notes / PR inline editors
- [`kludge-config`](crates/kludge-config/CLAUDE.md) — the `config` document
  schema, profile overlay, `DEFAULT_TOML`
- [`kludge-profiles`](crates/kludge-profiles/CLAUDE.md) — the pure
  profile model (`http` + `env` parts), `.env` text, the secret rule
- [`kludge-oauth`](crates/kludge-oauth/CLAUDE.md) — OAuth token
  presets: the overlay table, `PresetConfig`, the cache key
- [`kludge-tab-api`](crates/kludge-tab-api/CLAUDE.md) — Tab trait,
  TabAction, ChatContext, Attachment, HelpSection, TabRole, the compact
  form and the shared profile grid
- [`kludge-tab-explorer`](crates/kludge-tab-explorer/CLAUDE.md) —
  Files tab + `f`/`/` fuzzy search
- [`kludge-tab-editor`](crates/kludge-tab-editor/CLAUDE.md) —
  Editor tab keybindings / splits / workspaces / `:grep`
- [`kludge-tab-git`](crates/kludge-tab-git/CLAUDE.md) — Git tab +
  `gh` PR flow
- [`kludge-tab-http`](crates/kludge-tab-http/CLAUDE.md) — HTTP tab,
  GraphQL, WebSocket, collections / envs / OAuth
- [`kludge-tab-db`](crates/kludge-tab-db/CLAUDE.md) — the DB view
  (inside Notes) + vector search
- [`kludge-tab-notes`](crates/kludge-tab-notes/CLAUDE.md) — Notes
  tab, backlinks, image attachments
- [`kludge-tab-settings`](crates/kludge-tab-settings/CLAUDE.md) —
  Settings tab: config property grid, raw mode, history, profiles
- [`kludge-tab-cloud`](crates/kludge-tab-cloud/CLAUDE.md) — Cloud
  tab: credentials + cache, SigV4, RESP / S3 / DynamoDB / Lambda
  clients behind traits with mocks, the Vault KV v2 reader
- [`kludge-agent-azure-oauth`](crates/kludge-agent-azure-oauth/CLAUDE.md) —
  Azure OpenAI via APIM + OAuth (reference addon-agent shape)

See `docs/ARCHITECTURE.md` for the module diagram and data flow.

## Layout

```
+-------------------------------------------------------------------------------+
|                                                                               |
|             active tab body (from the first row: no tab bar)                  |
|                                                                               |
+-------------------------------------------------------------------------------+
| > chat input                                                                  |  chat agent
| assistant: ...                                                                |  (collapsible)
+-------------------------------------------------------------------------------+
| Space ? keys                                       profile:local  1 Editor  |  status row
+-------------------------------------------------------------------------------+
```

The status row is the shell's (the tab's own status line stays inside
the tab): the help chord (`Space ? keys`) left - the tab group's letters
are on the which-key sheet after `<leader> <leader>`, no longer on the
row - `profile:<name>` (plus a tab's note,
`http:<name>`) and the tab in front as `N name` right. The which-key
sheet and the `?` modal titles carry the tab and the profile too.
`[ui] tab_bar = true` restores the old top bar (`[1 Editor] [2 Git]
...`, profile, wordmark) and drops the status row.

## Client / server

`kludge` with no arguments behaves like `emacsclient -a ''`: it attaches
to the server, spawning a detached one first if nothing is listening.

| Command                  | Does                                            |
| ------------------------ | ----------------------------------------------- |
| `kludge`                 | Attach a new session (auto-starts the server)   |
| `kludge --tab <tab>` / `-t` | The same, the new session landing on that tab: a `<leader> <leader>` letter or a `[ui] tabs` name (`kludge_tab_api::tab_for_arg`); a bad one names the choices, a tab the build lacks is refused. The client sends `ClientMsg::OpenTab` with the tab's key |
| `kludge --tab http --request <collection/folder/name> [--profile <p>]` / `kl http open <path> [--profile <p>]` | The same with a saved request open (7.4; Pluck's "Open in Kludge"): the path resolved as `kl http show` resolves it (a name may hold `/`), selected in the tree and opened in its request tab as `Enter` does; `--profile` pins the tab's HTTP profile (the palette's "Set HTTP profile..."). Nothing is sent or saved. A miss is the tab's status line, ``open: no request `x` in api (there are: ...)`` / ``open: no profile `x` (there are: ...) - nothing pinned`` (several join with ` \| `; found: `opened api/users/list`, `http:qa for {{KEY}} here`); the tab opens anyway. `--request` / `--profile` with another tab, an empty value, a stray word or flag: one line `kludge: ...`, exit 2 (every `--tab` usage error is exit 2 since 7.4); `kl http open` without a path: `http open: missing an argument` + its usage, exit 2. Carried as `ClientMsg::OpenTab { name, targets }` (`pin:<p>`, then `request:<path>`; protocol 20) to the tab's `Tab::open_target` (`kludge-core` `tab_open.rs`, `kludge-tab-http` `open_target.rs`); completions offer the request paths and profiles |
| `kludge <file>[:line[:col]] ...` | An **edit session** (kludge as `$EDITOR` / `$GIT_EDITOR`): a new session with the Editor on exactly those files (`+LINE <file>` too; paths resolved in the client's cwd, a new file needs a `/` or `.`), no session restore, no auto-workspace saved, nothing indexed; it ends when the last of them closes (`:q`, `:wq`, `ZZ`, `:bd`, `:close`...) and the client exits 0, `:cq` exits 1 so the commit aborts (`ClientMsg::OpenFiles`, `ServerMsg::Quit { code }`; `edit_args.rs`) |
| `kl [tab]`               | The same binary under a second name (`scripts/install.sh` links `kl -> kludge`): `kl` attaches like `kludge`; `kl e` / `kl http` land the new session on that tab (letters as in `<leader> <leader>`); one arg that is a tab wins over a subcommand under `kl` only (`kl notes` is the Notes tab, `kludge notes` the subcommand) - unless a file of that name is in the cwd, which is then edited; anything else is `kludge`'s dispatch (`kl --list`, `kl server status`) |
| `kludge --list`          | List running sessions                           |
| `kludge --attach <id>`   | Re-attach to a detached session                 |
| `kludge --standalone`    | Single-process, no server (escape hatch)        |
| `kludge --end <id>`      | End a session for good (not just detach)        |
| `kludge --end-detached`  | End every session with no client attached       |
| `kludge --check-update`  | Ask the install checkout's remote for a newer `vX.Y.Z` tag now (the server does it daily, `[ui] update_check`, and shows the upgrade line on the status row) |
| `kludge server start\|stop\|status [--json]\|restart` | Manage the daemon; `status` prints sessions, the embedder (`embeddings: bundled bge-small-en-v1.5 (384-dim), resident \| unloaded \| failed: <why> \| disabled: <why>`) with one line per vector table under it (rows, dim, the model that wrote it, `ok` / `MISMATCH - queued` / `re-embedding n/m` while a pass converts it or the code index rebuilds - rows written of the rows there were, `-` for the dimension while dropped / `MISMATCH - waiting: <why>`), thread count, the store (path and size), the index (`index: re-embedding (1/1 repos, 75/302 chunks)` during a re-embed, the same line `kg search` prints). `--json`: `{server: {pid, version, protocol}, sessions: {attached, detached, list}, embeddings: {backend, model, dim, state, last_used_secs}, tables: [{table, rows, dim, model, backend, verdict, detail, state, progress: {done, total} \| null}], reembed: {running, table, model, done, total, state} \| null, index: {state, roots, detail, progress}, llm: {state, model, bytes, compute, error, line}, help_docs, store: {path, bytes}, threads}` (`verdict` `ok` / `empty` / `unknown` / `mismatch` / `reembedding`); no server: `{"server": null}`, exit 1; an unknown flag: exit 2 (`cli_out`; `ServerStatus::json`, protocol 19) |
| `kludge config edit`     | A new session with the Settings tab in front (`ClientMsg::OpenTab`); `$EDITOR` when no server runs |
| `kludge config list` / `export [doc]` / `import <doc> <file\|->` | The documents (name, last saved, size, history); one document's text (default `config`; a never-saved one prints its built-in default) - read as the server loads it: with `$KLUDGE_CONFIG_PATH` / `$KLUDGE_DEBUG_CONFIG` / `$KLUDGE_RULES_PATH` set, that file's text for `config` / `debug` / `rules` (a missing one: the default) and one stderr line `config: from $KLUDGE_CONFIG_PATH <path>` (`config_cmd::export_with`, `Overrides::for_doc`; an unreadable one is an error); `import` validates with the real parser and saves through the server when one runs (`ClientMsg::ConfigPut`) |
| `kludge profile list\|import <name> <file\|-> [--http\|--env]\|export <name> [--http\|--env\|--all]` / `show <name> [--http\|--env\|--all] [--reveal] [--json]` / `set <name> <KEY> [--http\|--env] [--secret\|--plain] [--json]` / `unset <name> <KEY>... [--http\|--env] [--json]` | Profiles (`EnvStore`); a key `set` / `import` (or the profile grid) creates in one profile is added, empty, as a **placeholder** (same part, same secret flag) to every other profile but `shared` (`EnvStore::save_edit`; stderr `also added KEY (empty) to dev, qa`) - a placeholder is no value anywhere (`EnvVar::is_unset`: no `{{KEY}}`, no unset of an inherited variable) until any edit fills it, empty included; `show --json` adds `"placeholder": true` to its row only, `export` writes it `# KEY=`; `import` goes through the server (`ClientMsg::EnvPut`) when one runs. `show`: `part  KEY  value` rows (http first, the profile's order), secrets `********` unless `--reveal` (the `http show` rule: flagged or `is_secret_key`), JSON `[{part, key, value, secret, masked}]`. `set`: the value from **stdin only** (one trailing newline dropped; a terminal stdin is refused, exit 2), the part from the flag or the one part holding the key (both / none: exit 2), creates or overwrites, never a profile; `--secret` / `--plain` set the flag. `unset`: all or nothing (a missing or two-part key: exit 1, nothing removed). Both save through the server when one runs (`ClientMsg::EnvEdit`, protocol 17) and never print the value; `cli_out` contract (exit 0 / 1 / 2). `kludge env ...` is a hidden alias for one release |
| `kludge config bundle export <file\|-> [--http]` / `import <file\|-> [--merge\|--replace] [--only config\|profiles\|http]` | Every config document, overlay and profile (secrets in plain text) and optionally the HTTP collections in one TOML file; import validates all first, goes through the server (`ClientMsg::BundleImport`) when one runs |
| `kludge cloud check [profile]` | Resolve a profile's cloud credentials (source + expiry, never values; `stored, 54m left` when a stored set is used) and probe S3 / DynamoDB - the first bucket / table the profile names (`S3_BUCKETS` / `AWS_S3_BUCKET_PREFIXES`, `DYNAMODB_TABLES` / `AWS_DYNAMODB_TABLES`; never listed then), else ListBuckets / ListTables - and Valkey PING + INFO server; exit 1 on a failure. Opens the store directly; a fresh login's set is stored in `cloud/creds`, nothing else written (feature `tab-cloud`) |
| `kludge cloud login [profile] [--vault] [--json]` | Resolve the profile's credentials only, as `cloud check` does (a stored set while valid, else the login, stored); no AWS call. `logged in: static keys` / `login, 59m left` / `stored, 54m left`; JSON `{profile, source, expires_at}`. `--vault` adds Vault's IAM login (`vault: ok, lease 3600s`; the token never printed or stored). A failing, prompting or timed-out login command is one stderr line (its redacted stderr kept), exit 1. Runs captured, no tty needed (Pluck's Login calls it) (feature `tab-cloud`) |
| `kludge cloud logout [profile\|--all]` | Remove stored temporary cloud credentials (`cloud/creds`) of the profile (default: the active one) or every profile, then compact the table; through the server (`ClientMsg::DbOp`) when one runs, so sessions drop their in-memory copies |
| `kl cloud s3 ls [bucket[/prefix]] [--all]` / `s3 get <bucket/key> [-o file]` / `ddb ls` / `ddb scan <table> [-n 50] [--raw]` / `ddb get <table> '<key json>' [--raw]` / `valkey keys [pattern] [-n 200] [--conn <c>]` / `valkey get <key> [--conn <c>]` / `vault ls [path]` | Quick access to the Cloud tab's data (`kl cloud` alone is still the tab; `docs/plans/cli-quick-access.md` section 8): buckets or one page of keys (`size  modified  key`, `PRE` for a prefix; `--all` follows the continuation tokens); an object's bytes to stdout or a file (a binary one refused on a terminal; `--json` gives `body` or `body_base64`); tables; items as JSON lines (plain values, `--raw` DynamoDB JSON); one item by key; Valkey keys (`SCAN MATCH`, sorted, at most `-n`) and a value by type (type / TTL / size on stderr); Vault paths, **never a value** (`LIST` only). `--conn` is a stored `cloud/valkey` name, `aws:<cache>`, `profile` or a `redis[s]://` URL (password masked), default `[http.providers] valkey`, else `profile` - the providers reader's resolver (`valkey_reader::valkey_access`). Every verb: `--profile` / `--env` (default `[profiles] active`), `--json`, exit 0 / 1 / 2 (`cli_out`). Store read directly, credentials as `cloud check` resolves them (a fresh login's set stored, the only write); a profile that names its buckets / tables (those four keys) is never listed; no verb writes to a service, whatever `[cloud] allow_writes` says (feature `tab-cloud`) |
| `kludge notes import <dir> [--category-from-path] [--dry-run]` | A folder of markdown into the Notes tab (front matter, folder categories, relative images, `[[links]]` kept); a re-import updates, never duplicates; per-file report. Writes the store directly (feature `tab-notes`) |
| `kl notes ls [--category c] [-n 20]` / `show <title\|id> [--raw]` / `search <query\|-> [--related]` / `daily` / `links <title>` | Read-only peeks at the notes (`kl notes` alone is the tab): the list newest first, a note rendered (80 columns piped; `--raw` the markdown; title exact, id, any case, unique prefix - ambiguous exits 1 with the candidates), full text or vector search (embeds in the CLI; when the vector side fails - no model, another dimension, a table busy re-embedding - the full-text hits for any word of the query, `"vectors": false` on each JSON row and `kludge: vectors unavailable: <reason>; text matches only` on stderr, exit 0), today's daily note or its template, backlinks and code links. `--json`, exit 0 / 1 / 2 (`cli_out`); reads the store directly (feature `tab-notes`) |
| `kludge kg search <query\|-> [--repo <root>] [--k n] [--json]` / `symbol <name\|path#name\|->` / `show <name\|repo:path#sym\|-> [--notes]` / `neighbourhood` / `why` / `index [<path>\|--all] [--reset]` / `roots` / `hub [<root>\|--all]` / `deps` / `links <repo:path#sym>` | The code index from the shell: hybrid search, where a symbol is declared, its source (`show`: exactly the indexed lines, read from disk; `--notes` adds the linking notes' titles), index roots (through the server when one runs, `ClientMsg::KgIndex`), what `--all` covers, a repo's hub (languages, layout, entry points, deps, who depends on it), every `depends` edge, the notes linking to a symbol (`notes/code_links`). Everything but `index` reads the store directly; `search` embeds in the CLI process. The server upgrades an older build's index by itself (`index_upgrade.rs`) and re-indexes a root whose branch moved (`[coder.index] watch_git`) |
| `kludge ask <question\|-> [--agent <name>] [--profile <p>] [--repo <root>] [--k n] [--budget <tokens>] [--dry-run] [--json]` | A one-shot answer from what the store holds - the search modal's Ask from the shell (Pluck calls it): the code and notes around the question (the kg neighbourhood, every root or `--repo`; text matches only when the embed fails, with the `vectors unavailable` line) plus the HTTP history's best rows, secret files dropped (`*password*` `*secret*` `*credential*` `.env*` `*.pem` `*.key`) and every text masked (`kludge_storage::mask_text` / `mask_value`) before packing to `--budget` (default `[search] rag_budget_tokens`); `--k` caps each source (code 8, notes 6, http 3). The modal's prompt to `--agent` (else `[search] ask_agent`, else the chat's default), spawned here with `--profile`'s `[env]` part; tokens stream to stdout, then `sources:` (`  note  <title>` / `  code  <repo>:<path>:<a>-<b>  <symbol>` / `  http  <METHOD> <url>  #<id>`); `--json` is JSONL (`text`* `source`* `done`, or `error` last; a code `source` adds `root`, the absolute root, after `ref`). `-` reads the question from stdin; nothing matched still asks (a stderr line says so). `--dry-run` (the question optional, stdin never read) prints the plan with no retrieval and no agent call: the agent (name, kind, chosen by `--agent` / `[search] ask_agent` / `chat default`), the embedder (`[router.embeddings]` backend and model), the budget and the k per source; `--json` one `{"type":"plan","agent":{name,kind,source},"embedder":{backend,model},"budget":N,"k":{code,notes,http}}`; no agent is exit 1 with the reason. Store opened read-only, nothing written; `cli_out` contract (exit 0 / 1 / 2) (`ask_cmd.rs`) |
| `kludge keys [<query\|->] [--tab <t>] [-n 8] [--json\|--tsv]` / `kl keys` | **No query** (8.16): every key of `docs/guides/keys.md`, in its order (`keys_cmd::every_key` -> `klug_help::Help`), no store opened: rows `key  what  (topic)`; `--tsv` the same rows (`Help::to_tsv`); `--json` `{"schema":1,"product":"kludge","keys":[{keys, what, topic, section}]}` - `topic` the section title, `section` `type` for the Global keys, else `product`; `--tab` narrows it; `--tsv` with a query or with `--json` is exit 2. With a query: find a keybinding or command by what it does (7.6, `keys_cmd.rs` over `help_keys.rs`): rows `key  what  (tab > section)` best first, from the key reference, the guides and the CLI's `VERBS` - no model. `--tab` a tab's name or letter, `global` or `cli`; `--json` `[{key, what, tab, section, source, score}]`; `-` the query on stdin (`stdin_query.rs`). The store opened directly (writable): a missing or stale `help/keys` vector table is embedded here once (a stderr line says so); no embedder: words only and `kludge: vectors unavailable: <reason>; text matches only`. `cli_out` contract (0 / 1 nothing matches / 2 usage); completions offer `--tab`'s tabs |
| `kludge notes search -` / `kludge kg search -` / `kg symbol -` / `kg show -` / `kl http history -` | The query (or the target) on stdin instead of argv (7.1; argv is visible to every process through `ps`, and a query can be the secret looked for): all of stdin, one trailing newline dropped, trimmed; `-` must stand alone (`` `-` (the query on stdin) stands alone ``, exit 2); empty is `kludge: the query is empty` (exit 2); a terminal stdin is refused, never waited on: `kludge: - reads the query from stdin, which is a terminal` (exit 2). Output, `--json` and exit codes otherwise unchanged; completions offer `-`. One parser for all (`kludge-core` `stdin_query.rs`); `kludge ask -` keeps its own (the same rules, worded for a question) |
| `kludge completions zsh\|bash\|fish` | A completion script for both names, `kludge` and `kl`: `source <(kludge completions zsh)` (bash the same; fish `kludge completions fish \| source`). Subcommands, verbs and flags from the areas' `VERBS` tables; live names (request and folder paths, saved providers, note titles and categories, profiles, Valkey connections, the profile's `S3_BUCKETS` / `DYNAMODB_TABLES`, `kg` symbols and roots) from the hidden `kludge __complete <word>...`, which opens the store read-only (`SqliteStore::open_read_only`) and never the network (`completions.rs`) |
| `kludge slm dataset (--repo <root>... \| --all) [--since d] [--author e] [--holdout 30] [--max-chars 12000] [--seed 7]` / `dataset --set chat [--n 800] [--guides <file>] [--absent-train <file>] [--tools-train <file>] [--no-refuse-answerable\|--refuse-answerable] [--gold <file>] [--emit-prompts <file>]` / `dataset --set pr (--repo <root>... \| --all) [--holdout 20] [--no-releases] [--catch-releases 3] [--eval-ranges <file>] [--gold <file>] [--emit-prompts <file>]` / `eval --set commits\|chat\|tools\|absent\|tests\|pr --agent <name>... [--repo <root>] [--data <dir>] [--items <file>] [--gold <file>] [--n 30] [--no-rate]` / `bench --model <gguf> [--set commits\|chat\|tests] [--commits <repo>] [--n 20] [--runs 3] [--compute both\|auto\|metal\|cpu] [--budgets 800,400,200]` / `recall [--set dev\|eval] [--budget 700]` | The in-process local model (`docs/guides/local-model.md`): the user's own commits as mlx-lm chat lines built with the Git tab's exact prompt at the local budget (skips counted, trailers and secret paths stripped, the newest held back; `~/.kludge/slm/data/<stamp>/`, 0700 / 0600); `--set chat` the chat lines a live retrieved turn sends (key items generated from the shipped reference, `docs/slm/chat-train-guides.jsonl`, the tools' `chat-train-tools.jsonl` with `[[chat.help_docs]]`, `--absent-train` refusals, `--gold` targets checked against their excerpts, the eval held out; `--n` counts every item - the key items are what the file items leave, and an `--n` the files fill says so on stderr; `<stamp>-chat/`); `--set pr` PR descriptions and review comments over release and 3-15 commit ranges with the Git tab's builders (small / mid held out per kind, large routing-only, later fixes as catches; `<stamp>-pr/`); a blind 1-3 rating of every `--agent`'s drafts on the tab's own path, or of chat / tests answers through the chat's own turn, headless (`docs/slm/{chat,tools,absent,tests}-eval.jsonl`) (`A` / `B` / `C`, never names; `~/.kludge/slm/evals/`), the help sets also scored automatically (`correct` / `wrong_key` / `invented` / `refused` per agent and tool), the PR set by grounding and catches (`reference` = the `--gold` drafts); a GGUF's runtime rows in this process, Metal vs portable (`--set chat \| tests`: the chat turn's timings per `--budgets` excerpt budget); how often the help retrieval packs the section holding an item's answer (recall@budget, MRR@20, items with no excerpt, the misses; `dev` to tune on, `eval` held out; no `--set`: both). `kludge fetch-models --llm` downloads `[router.local]`'s release (default `llama3.2-3b-v3`, `models-v3`; parts joined, one sha256; until it is installed an installed `llama3.2-3b-v2` answers and the status line says so) into `~/.kludge/models/llm/<model>/model.gguf`, then every published model (`kludge_config::PUBLISHED_LOCAL`: v3, and `llama3.2-3b-v4` on `models-v4`, the PR model) a `kind = "local"` agent names as its `model` and has not installed (another name: one line, skipped), `--llm --model <name>` that one published model only (unknown: exit 2), `--llm --from <file>...` installs the same from files on disk (a published asset's name installs that model with its sha; the private repo's route: `gh release download` first; a 404 / 401 / 403 says so, naming each model's tag and asset; the files kept); `kludge server status` names it (`llm: <model> resident (metal), 2.4 GB`) |
| `kludge debug --project <slug> [--apps a,b] [--env e] [--debug-apps a,b] [--env-policy p]` / `kludge debug --profile <name> [--env e] [--debug-apps a,b] [--env-policy p]` | **8.19** (`docs/plans/kludge-debug-one-tab.md`, the contract Pluck's Kludge route builds on): a new session on the Editor that runs `issei launch` itself (no pane; `--events <file>` under `<data dir>/run/debug`, 0600) and debugs the apps in one tab - see kludge-tab-editor "Debug a project". Parsed in `debug_cmd::parse_project` (exactly one of `--project` / `--profile`; `--apps` needs `--project`; every value one word, not `-`-led, no control character; a flag twice, a stray word: exit 2, one line `kludge: debug: ...`); then `issei` on `PATH` and `issei --version` >= 5.0.0, else exit 1 with one line naming `kludge debug --set <name> --app <app>=<root>:<port>:<adapter>`. Carried as `ClientMsg::OpenTab { name: "editor", targets: ["debug-project:<json>"] }` (`kludge_tab_api::TARGET_DEBUG_PROJECT`, `DebugProjectOpen { project, profile, env, apps, debug_apps, env_policy, issei, client_env }`, `issei` the absolute path; no protocol change); an empty target opens the picker (`<leader> d p`, keymap `debug.project`, palette "Debug a project..."). Completions offer the flags. **8.19.1**: `client_env` carries the client's `PATH`, `UV_PROJECT_ENVIRONMENT`, `ISSEI_HOME`, `KLUG_HOME` (`ClientEnv::capture`; unset ones as removals; never logged) onto Issei's command, under the profile's `[env]`; the last client's connection ending (pane closed, client killed or crashed) stops the launch - a switch to another session does not, but that client's later end does while nobody is on the session (`SessionInput::ClientGone` -> `Tab::client_gone`); only `<leader> d l` keeps it; the session's end and the server's stop wait for `down` (10 s). **`kludge debug (--project <slug> \| --profile <name>) [--env <env>] --stop`** (`debug_cmd::parse_project_cmd` -> `ProjectCmd::Stop(LaunchTarget)`; with `--apps` / `--debug-apps` / `--env-policy` or twice: exit 2): `ClientMsg::DebugProjectStop { profile, name, env }` (**protocol 28**) -> `server::debug_project_stop` -> `DebugSetBoard::stop_launches` (waits up to 2 s for the launch to appear, one SIGTERM each, up to 30 s for `down`) -> `ServerMsg::DebugProjectStopped { launches }`; stdout `debug project <slug>: stopped - every app down, .env files restored`, exit 0; nothing running for it / no server / not down in time / Issei gone without `down`: one line `kludge: debug: ...`, exit 1; mismatch exit 3. Works from the launch's start (before any `debug_ready`, and with no debuggable app); without `--env` every env of the target; a project and a profile of one name never match each other (a profile's debug set is `profile-<name>`). Never starts a server |
| `kludge debug --native-check [--json]` | **8.21** (Pluck's "python + rust" row): can the Rust (pyo3 / maturin) side of a Python app be debugged here? `kludge_dap::native::check` over this shell's `PATH` and the `debug` document's `[native]` (the store read-only; none or unreadable: the defaults, a stderr line), a remembered failed install (KV `editor/native`). One line, or `{ready, state, adapter, from, line, install, blocked}` (`state` `ready` / `off` / `blocked` / `will-install` / `ask-install` / `not-installed` / `install-failed` / `bad-config`; `install` the `brew install lldb` it would run; `blocked` `developer-mode` / `developer-group` / `ptrace-scope` / `protected-python` / `unsupported`). Exit 0 ready, 1 not, 2 usage. Reads only: `DevToolsSecurity -status`, `id -Gn`, `xcode-select -p` (then `xcrun -f lldb-dap` only with a developer dir) - no install, no attach, no dialog, no server (`debug_cmd::native_check_out`, scenario `native`) |
| `kludge debug vscode [dir]` | A project's `.vscode/launch.json` (default `.`) as `[[launch]]` TOML for the `debug` document - the same conversion the editor's `F5` picker runs - with the configurations it leaves out as `#` comments; exit 1 when the file is missing or does not parse. Reads only |
| `kludge debug --set <name> [--app <app>=<root>:<port>:<adapter>]... [--entry <app>=<file>]... [--native <app>[=<crate dir>]]...` / `kludge debug --set <name> --ended <app> [--reason <text> \| --reason -]` | **8.21**: `--native <app>[=<crate dir>]` (repeatable; also `--relaunch` / `--join`; refused with `--close` / `--ended`): the app (a debugpy `--app`, else exit 2) gets the Rust side as `--project` gives it (`DebugAppArg::native`, the crate dir absolute or relative to that app's root, deduplicated; bare = no crate known); Pluck 3.56.0 passes it from Issei's `debug_ready`. **8.15**: `--entry` (repeatable; absolute, or relative to that app's root; an app no `--app` names is exit 2, one line) - the front app opens on its entry file (`open_or_focus`, the `:e` path: same grammar and colours), the keys on it; a missing file is not an error (`debug set <s>: entry file <f> not found - open a file ...` on the status line); no entry: the explorer at the root (with the keys), the debug panel in its waiting state, and `no file open: open a file (l / Enter in the explorer, or :e <path>), then F9 (<leader> d b) sets a breakpoint on the cursor line` - never the gray `no buffer open`. The entry is remembered with the app (same root). `--ended` (with `--set`, no `--app` / `--entry`) hands the RUNNING session holding the set the word that an app ended: `--reason -` reads stdin (64 KiB read, one ASCII line kept, 300 chars; a terminal stdin refused, exit 2), never a session or a window; `ClientMsg::DebugSetEnded` over the control connection (**protocol 27**; the server waits up to 2 s for the set to appear, `Services::debug_sets` = `kludge_tab_editor::DebugSetBoard`); stdout `debug set <s>: <app> ended - told session N`, exit 0; no server or no session holding the set or no such app: one stderr line `kludge: debug: ...`, exit 1; usage exit 2. The app's link becomes `Ended(reason)`: header `1 api [ended: <reason cut to 32>]`, the panel `debug | api ended: <reason>`, the status line `debug set: api ended: <reason> - <leader> d d twice attaches again after a new launch`; no reattach retry for it until `<leader> d d` twice. `--relaunch --app ... [--entry ...]` (8.15) hands the session holding the set the apps' new specs (port may differ; ended / failed cleared, attached when it listens; `ClientMsg::DebugSetRelaunch`, stdout `debug set <s>: relaunched in session N`) and `--close` ends every session holding it, debuggers disconnected first, clients exit (`ClientMsg::DebugSetClose`, stdout `debug set <s>: ended session N`): control calls, exit 1 none holds it, 2 usage, 3 protocol mismatch (`--ended` too; the mismatch is the one line `kludge: the running server is X and this is Y; run: kludge server restart` on every entry point, interactive exit 1 - `client::Mismatch`, `main`). A set's debug connections are disconnected and closed on `terminated`, `--ended`, `--close` and the session's end - a detached session too; the last client's detach lets nothing go (K5: the set stays attached, so `--attach` or a new pane on it finds it attached with its breakpoints) (`DapManager` holds only a weak handle; the actor shuts its socket). `--join [--app ...] [--entry ...]` (8.15, E-1: a launcher putting a closed pane back) asks the server which sessions hold the set (`ClientMsg::DebugSetJoin` -> `ServerMsg::DebugSetHolders { detached, attached }`): a detached one is attached here as `--attach` does; only an attached one: one line naming it, exit 1; none (or no server): opens the set as `--set` does. 8.0: a **debug set** (8.0; the contract Pluck builds on, `docs/plans/debug-sets.md`): a new session with the Editor in front, one workspace (`<set>/<app>`, explorer at the app's root) and one debugger attached per app to a program already listening on `127.0.0.1:<port>` (`debugpy`: `python -m debugpy --listen`, connected to directly; `node`: `--inspect`, through vscode-js-debug). `--app` parsed from the right (the root may hold `:`; relative to the client's cwd, canonical, a directory; `<app>` `[a-z0-9_-]+` lowercased, unique; port 1..65535); any of it wrong, or no `--app` and no remembered set: one line `kludge: debug: <why>` (`no debug set `x` (there are: ...)`), exit 2. No `--app`: the remembered apps (KV `editor/debug_sets`); with them: those apps, a remembered one's `enabled` kept, the others dropped from the run (their workspace rows stay). A stop switches to its app's workspace (`also stopped: <app> at <file>:<line> - <leader> d g goes there` when the front is stopped too); `<leader> w N` switches, `<leader> d d` turns one off (`disconnect`, `terminateDebuggee: false`) / on; a dropped connection waits and reattaches (1 s backing off to 5 s). Carried as `ClientMsg::OpenTab { name: "editor", targets: ["debug-set:<json>"] }` (protocol 22); completions offer the sets and their apps (`debug_cmd.rs`, `kludge-tab-editor` `debug_set.rs`) |
| `kludge http import <path> [--link]` / `import <url> [--preset <PREFIX> \| --token -] [--profile <p>] [--json]` / `import --curl <cmd\|-> [--collection <name>] [--folder <a/b>] [--name <n> \| --entry <name>] [--profile <p>] [--replace] [--dry-run] [--json]` / `run <collection[/folder]> [--data f] [--env p] [--report out.xml\|.json] [--iterations n] [--delay ms] [--bail]` | Import a collection (Bruno / Postman / OpenAPI / Insomnia / HAR / curl; through the server when one runs; a kludge Postman export's `_kludge` examples come back as entries, 8.1) - `--curl` (8.3.1: never a credential - `Authorization` / `Proxy-Authorization` headers, `-u`, `--oauth2-bearer`, `-U`, a URL's `user:pass@` left out of the request or entry and named in `dropped`; Bruno's `--url <URL>` / `--url=` and the other clients' long forms read; 8.1: matched against `--collection`'s requests first - a match is an **entry**, see the `http entries` row; the JSON grows `kind`, `matched`, `entry`, `vars`, `headers`, `dropped`, `created`, `updated`): no match, one request into `--collection` (default `curl`) / `--folder` (both made when missing) as `--name` (default `METHOD /path`; a taken `--name` exit 1 unless `--replace`), the command over the wire (`ClientMsg::HttpCurlImport`, protocol 18) and saved before the reply; `--dry-run` parses only, secrets masked (`mask_value`'s rule); `--json` `{collection, folder, name, path, created_collection}`; `<url>` (7.7, `http://` / `https://`; Pluck): an OpenAPI 3 definition fetched **in the CLI** over `--profile`'s connection keys - the link itself (JSON, else YAML), else the address its Swagger UI (`SwaggerUIBundle({url})` / `urls[0]`) or ReDoc (`spec-url` / `Redoc.init`) page names, else the origin's `/openapi.json`, `/v3/api-docs`, `/swagger.json`; Swagger 2.0 refused, nothing found names every URL tried (exit 1); a **401 / 403 is exit 3** (`kludge: http import: <url> answered 401 - retry with --preset <PREFIX> or --token -`); `--preset`'s token (`token_preset_headless`'s path) or `--token -`'s (one stdin line; argv / a terminal refused, exit 2) as `Bearer` to the given origin only, never saved / logged / in a `Debug`. Collection `info.title` (made unique), var `BASE` = `servers[0].url` resolved against the definition URL (else its origin; a profile `BASE` wins), `{{BASE}}<path>`, a folder per first tag; `Collection::source_url` = the definition URL: importing it again updates that collection - each operation (method + path template, kept in `source_path` / `source_hash`) updated when its spec changed, added, removed; requests made in kludge, an unchanged operation's edits, vars, auth, headers, folder settings kept, `BASE` refreshed only while it still equals the last import's server (`source_base`). Stored through the server when one runs (`ClientMsg::HttpUrlImport`, protocol 21; the text crosses, the token does not). Stdout `imported <c> from <definition>: N requests (+a ~u -r, k kept)`; `--json` `{collection, source, definition, created, requests, added, updated, removed, kept, paths}` (`paths` = `kl http ls --json`'s); `import --help` / run one headless like the HTTP tab's runner: a line per step, the JUnit or JSON report, exit 1 when a step failed; read-only (feature `tab-http`) |
| `kl http ls [collection[/folder]]` / `show <path> [--entry <name>] [--reveal]` / `send <path> [-i] [--fail] [--provider <name> \| --entry <name>] [--edit -]` / `token <path>` / `token --preset <PREFIX>` / `presets` / `curl <path>` / `code <path> --lang py\|js\|go\|rust\|httpie` / `history [-n 20] [query\|-] [--reveal]` / `history show <id> [--reveal]` / `providers [filter]` / `providers show <name>` / `providers save <name> -` | Quick access (`kl http` alone is still the tab, `kl http open <path>` a session on it - the `--tab http --request` row; `docs/plans/cli-quick-access.md`): the tree as `METHOD  collection/folder/name  url` (`--json` rows add `collection`, `folder`, `name`: a name may hold `/`, never split `path`); a request as it goes on the wire (`{{KEY}}` resolved, secrets masked unless `--reveal`; `--json` adds `edit`: `{method, url, headers: [{name, value, enabled}], body, body_kind, auth: {type, preset, from, token}}` (`auth` output only, 7.7: `type` `none bearer basic api_key oauth2 digest ntlm awsv4` with `Inherit` resolved, `from` `request` / `folder <path>` / `collection <name>`, `token` `********` when a literal one is stored, else null - never the value) unresolved and masked, the form `--edit` reads back); a send through the tab's own pipeline (status to stderr, body to stdout - pretty on a terminal, as received when piped; exit 1 on a failed check, or a non-2xx with `--fail`; recorded in the history); `send --edit -` (7.3): one JSON object on **stdin only** (`{"method", "url", "headers": {"Name": "value" \| null}, "body": "..." \| null, "body_kind", "auth": {"preset": "<PREFIX>"} \| {"bearer": "<token>"} \| null}`, omitted = saved; a terminal stdin refused; `auth` (7.7) replaces the effective auth and every `Authorization` header for that send - an unknown preset, both keys, an empty value or a masked bearer is exit 2 - the history row recording the preset or `Bearer ********`) changes the request for that send, saving nothing (after `--provider`'s fill, before `{{KEY}}` resolves); a value equal to `********` or to its masked form in `edit` keeps the saved one, a stray `********` is refused; a bad edit is exit 2 with one line `kludge: http send --edit: <problem>` and nothing sent (`kludge_tab_http::request_edit`); the bearer token its preset / OAuth / Bearer auth gives (cached like a send; `--preset` a preset's token with no request, the same cache); the profile's presets (`PREFIX  grant  host  expiry`, never fetches); the tab's `yc` / `yC`; the history (a query reaches response bodies through `fts_http_history`), masked as `show` masks unless `--reveal` - credential and secret-named request / response headers (`Authorization: Bearer ********`, `Cookie`, `Set-Cookie`, `is_secret_key`: `kludge_storage::is_secret_header`), secret query values, a JSON body's secret fields by `mask_value`'s rule (in place, layout kept), other bodies and the list's snippet by `mask_text` - with `"masked": true\|false` in the JSON and a stderr note; the `[http.providers]` names from Valkey and the body the tab would fill (`(needs the Cloud addon)` without it); `providers save <name> -` (8.4, Pluck) the body on **stdin only** (one trailing newline dropped, `{{KEY}}` kept) saved as the provider's entry as the tab's `s` writes it, the old entry's header kept - the name a listed provider or one with an entry (else exit 1 `kludge: http providers save: provider x: not a provider`), an empty body / a terminal stdin exit 2 - through the server when one runs (`ClientMsg::HttpProviderSave`, protocol 25; every open tab marks it on its next poll), stdout `provider <name>: entry saved (N bytes)` / `entry replaced`, `--json` `{name, saved: true, replaced, bytes}`, never the body. Every verb: `--profile` / `--env` (default `[profiles] active`), `--var K=V` (in memory), `--json`, exit 0 / 1 / 2 (`kludge-core/src/cli_out.rs`, the shared contract). Store read directly, no server needed; writes only the token cache, the send's history row and `providers save`'s entry (feature `tab-http`) |
| `kl http hurl <path\|collection[/folder]> [-o file] [--run [-- hurl args]]` | The request(s) as a [hurl](https://hurl.dev) file: `{{KEY}}` kept, auth over variables (`Authorization: Bearer {{kludge_token}}`, `[BasicAuth]`, a literal credential as `{{kludge_password}}` / `{{kludge_api_key}}` / `{{kludge_secret}}`), checks as `[Asserts]`, `vars:post-response` as `[Captures]`; scripts, Digest / NTLM / SigV4 and checks hurl cannot say become `#` comments with one stderr warning each; the file holds no profile value. `--run` runs `hurl --test` on it with the profile's values and a fresh token in a 0600 variables file (removed afterwards, never argv) and the profile's `[env]` part; exit 1 when hurl fails or is missing (`hurl not on PATH (brew install hurl)`) (feature `tab-http`) |
| `kludge http export <collection> [--format postman\|curl\|hurl] [--out <path>\|-] [--force] [--profile p] [--json]` | 8.1 (`docs/plans/http-export-and-entries.md`, a contract with Pluck): the collection as a file to share with **no secret value** - written from the safe copy (`kludge_tab_http::export::safe`, the tab's `X` > Postman too): `{{KEY}}` kept (`${KEY}` in curl), a token preset `P` (the request's or inherited) as Bearer `{{P_TOKEN}}`, a literal Bearer / Basic / API key / Digest / NTLM / SigV4 credential as `{{KLUDGE_TOKEN}}` / `{{KLUDGE_PASSWORD}}` / `{{KLUDGE_API_KEY}}` / `{{KLUDGE_AWS_SECRET}}` / `{{KLUDGE_AWS_SESSION}}`, OAuth 2.0 as Bearer `{{KLUDGE_TOKEN}}`, a literal secret header / query / form value or JSON field (`mask_value`'s rule) as `{{NAME}}` upper-snaked, a secret collection / folder / request / profile / entry var with value `""`; the profile's vars go out only when the file reads them; scripts kept. `postman` (default): Postman v2.1, each entry that applies to a request a `response` example (`originalRequest` = the request with it applied, `code` 0, `"_kludge": {"entry", "vars"}`) that `kludge http import` reads back as an entry. `curl`: a POSIX `sh` script - `# Needs: <vars>`, renamed names listed (`flow-id -> flow_id`), `set -eu`, `[ -n "${BASE+x}" ] \|\| BASE='...'` defaults for the known non-secret values, a `# <collection>/<folder>/<name>` block per request in tree order then `# ... - entry <name>` per entry; values single-quoted with the variables outside (the URL double-quoted when it can be), `{{$uuid}}` -> `$(uuidgen)`, `{{$timestamp}}` -> `$(date +%s)`, another `{{$x}}` a `# unsupported:` comment; forms `--data-urlencode`, multipart `-F`, GraphQL its JSON, `--digest` / `--ntlm` / `--aws-sigv4`. `hurl` (unreleased): a hurl file from the same safe copy through `export/hurl.rs`'s entry writer in its safe mode (`write_blocks`: the copy's `{{NAME}}` credentials as they are, never a `kludge_token`-style variable) - `# kludge http export: <c> (hurl), <date UTC>`, `# Variables: hurl --variable BASE=<known plain value> ... --secret JWT_TOKEN=... file.hurl` (`--secret` for a `secrets_omitted` or `is_secret_key` name, `...` for an unknown value), `# warning:` lines for what has no hurl form, then per request in tree order `# <collection>/<folder>/<name>` and one `# ... - entry <name>` block per entry that applies (its body and headers applied, its non-secret vars renamed `<VAR>_<entry>` - `{{FLOW_ID_nightly}}` - and defined in that block's `[Options]` as `variable: FLOW_ID_nightly=1234`: hurl keeps an `[Options]` variable for every later request, so a plain `FLOW_ID` would leak into the blocks after it; a request's own `vars:pre-request` substituted in place for the same reason); bodies, `[FormParams]`, `[MultipartFormData]` (`file,<name>;`), GraphQL, `[BasicAuth]`, asserts / captures and script comments as `kl http hurl` writes them (`export/hurl_safe.rs`). `--out` default `-` (stdout); a file is `0644`, a temp file beside it renamed (`--force`) or hard-linked into place - an existing one is exit 1 `kludge: http export: <path> exists (--force overwrites)`, never clobbered, even racing; stderr `exported <c>: N requests, F folders, E entries -> <path>` (a file only); `--json` (needs `--out`, else exit 2) `{collection, format, path (absolute), requests, folders, entries, vars, secrets_omitted}`; an unknown collection exit 1 `kludge: http export: no collection `x` (there are: ...)`. Reads the store directly, writes nothing to it (`http_cmd::export_out`, `export::export_collection_headless`, `export/curl_sh.rs`, `export/hurl_safe.rs`) (feature `tab-http`) |
| `kludge http entries <collection\|path> [--reveal] [--json]` / `entries delete <collection> <name> [--json]` | 8.1: **entries** - a named set of `vars`, a `body` (+ `body_kind`) and `headers` for a collection's requests, KV `http/entries` (key `<collection>\x1f<name>`, `kludge_tab_http::entries`); one applies to a request whose URL (path or query) holds `{{K}}` for one of its vars, or to the request it was made from (`request`); applied (`send` / `show --entry`, the tab's picker): its vars over the profile's and the collection's (under `--var`, before `--edit`), its body when it has one, each header replacing the request's of that name (any case) or added; never `Authorization` / `Cookie` / `Host` / `Content-Length` (refused on save). A collection rename moves them, a delete removes them. `entries`: a request path (tried first) the ones that apply, a collection all of them, rows `name  VAR=value ...  (N headers, body)`, `--json` `[{name, collection, request, vars, body, body_kind, headers, saved_at, masked}]`; secrets (`is_secret_key` vars, `is_secret_header` headers, `mask_value` body fields) `********` unless `--reveal`; unknown target exit 1. `delete`: through the server when one runs (`ClientMsg::HttpEntryDelete`, protocol 23), `--json` `{collection, entry, deleted: true}`; a miss exit 1 `kludge: http entries: no entry `x` in flows (there are: ...)`. `kl http send\|show <path> --entry <name>` (with `--provider` exit 2; not the collection's / does not apply exit 1 `... does not apply to flows/x (it sets FLOW_ID)`; `show --json` adds `"entry"`). **`import --curl` matches first** (`import/curl_match.rs`): with `--collection` holding requests, a curl that is one of them - same method, URL resolved over the collection's and `--profile`'s vars, segments from the right (literal equal; `{{VAR}}` captures, also inside `previewFlow{{FLOW_ID}}`; a leading `{{VAR}}` absorbs the origin and leading segments whether or not the profile resolves it (8.5), an origin typed out must match), `{{VAR}}` query params captured, the most literal segments winning, then the one whose resolved origin is the curl's (still tied: exit 1) - is an entry: vars = the captures, the body when it differs, the headers minus the four and minus the request's own (`dropped`), named `--entry` else the first captured value (none: exit 2), a taken name exit 1 unless `--replace`, no request added; `--entry` with no match exit 1; `--dry-run` exit 0 for any match (`entry` null when there is no name; a taken name not checked). Stdout `added entry <n> to <c> (matches <path>; K=V; N headers, body)`; `--json` `{kind, collection, matched, entry, vars, headers, dropped, created, updated}` (+ `folder, name, path, created_collection` for a request). The curl's entry rides `ClientMsg::HttpCurlImport` (`entry`, `profile`; protocol 23) (feature `tab-http`) |
| `kludge http flows [filter] [--json]` / `flows show <collection> <name> [--reveal]` / `flows targets <collection> <name>` / `flows delete <collection> <name>` / `flows adopt [--dry-run]` | 8.9 (`docs/plans/kludge-flows-section.md`, a contract with Pluck 3.37.0): the entries above as **Flows**, a section of their own (storage unchanged: `http/entries`; `kludge_tab_http::flows`). A flow's **targets** are the requests of its collection it applies to (`Entry::applies_to`, URL vars; `flows::targets_of`, tree order). `flows`: every collection's, `name  collection  FLOWID  targets`; a filter matches name / collection / id (any case); `--json` `[{name, collection, flowid, targets, saved_at}]` (`flowid`: the `FLOWID` / `FLOW_ID` var, else the first; masked when its name says secret; null with no vars). `show`: `entries --json`'s object plus `flowid` and `targets`; a miss exit 1 `kludge: http flows: no flow `x` in c (there are: ...)`. `targets`: `[{path, name, method, url}]` (url saved, `{{VAR}}` kept). `delete`: as `entries delete` (through the server: `ClientMsg::HttpEntryDelete`), `--json` `{collection, flow, deleted}`. **A flow endpoint's curl is always a flow** (`import/curl_match.rs` `FLOW_TARGETS`: a path ending `executeFlow/<id>` / `previewWorkflow/<id>`, any case; `flow_of_curl`): into `--collection` when it holds a `<word>/{{VAR}}` request, else the only collection that does (several: exit 1 naming them; none: exit 1), matched as any curl among those templates, else put on the template (its method first) with `VAR` = the id - also through `http import <file>` (`add_curl_flow`; `ImportReport::flow`, summary `imported flow <n> into <c> (curl)`) and the server's import; `--name` still makes a request. **`adopt`** (`flows::adopt`): requests whose URL ends `<word>/<literal id>` in a collection that also has the `<word>/{{VAR}}` request become flows named the id (`VAR` = the id, body / headers by `what_a_flow_holds` - the curl import's rule - `request` = the template); a name already holding another flow (or claimed twice with different contents) is skipped with `why`; an identical one only deletes the request. Not a dry run and something to move: the store backup first (`http_cmd::flows_backup` = `kludge db backup`'s `upgrade::backup`, tag `flows-<unix secs>`, every older backup kept; a failure changes nothing), each flow saved, read back, compared, then its request deleted (one row write per collection). Through the server when one runs (`ClientMsg::HttpFlowsAdopt` / `ServerMsg::HttpFlowsAdopted(FlowsAdopted)`, **protocol 26**); `--dry-run` reads only, here. `--json` `{dry_run, backup, moved: [{request, collection, flow, flowid, target}], skipped: [{..., why}]}`; a second run moves nothing and takes no backup. `http entries` stays (Pluck 3.36.0 and older) (feature `tab-http`) |
| `kludge embeddings check [--json]` | Is the embedder working, and does every vector table hold its vectors? Builds the embedder from `[router.embeddings]` in this process (as `kg search`: the bundled model loads here), embeds one probe, prints the identity (`bundled bge-small-en-v1.5 (384-dim)`), the probe's time, one line per vector table (`notes/items  3 rows  768-dim  nomic-embed-text  MISMATCH - ...` / `... ok`; a table with no record of its model reads `unknown`) and a `verdict:` line; exit 1 on a failed probe or a mismatch with a `fix:` line (`kludge fetch-models`, a config edit, or the server's own re-embed). A running server is asked first (its `ServerStatus::json`): a table it converts reads `re-embedding n/m` (JSON `verdict: "reembedding"`, `progress: {done, total}`), and the verdict is `reembedding` - `verdict: re-embedding by the server: n/m`, `fix: null`, exit 0; with no server the same store is `mismatch` with the fix, exit 1. JSON `{embedder, probe, tables: [{table, rows, dim, model, backend, verdict, detail, state, progress}], verdict, fix, server}`. `cli_out` contract; read-only (`embeddings_cmd.rs`) |
| `kludge db list\|delete\|drop\|compact\|clear-history\|clear-index\|vacuum` | Clean the store (`compact` = free pages back, no table = `VACUUM`; `list` adds the full-text indexes, the file size, each vector table's dimension and model, and `store: encrypted (SQLCipher <ver>, key: Keychain dev.dhishumb.kludge/<account>)`); destructive ones print the plan and need `y` / `--yes` (a `drop` with rows: the name typed; `config/docs` / `env/profiles`: `--force`); writes go through the server (`ClientMsg::DbOp`) when one runs |
| `kludge db export <file> [--json]` / `import <file> [--replace] [--json]` | Move the store to a new Mac (7.0; Pluck's "Move to a new Mac"); the Keychain key never leaves this one. `export`: the store re-encrypted under a passphrase (SQLCipher passphrase mode, default KDF, the passphrase a bound parameter), `0600`, a temp file linked into place (an existing `<file>`: exit 1), reopened and checked (`integrity_check`, row counts); fine while a server runs; `exported: <file> (<N> tables, <M> rows)`, JSON `{file, tables, rows}`. `import`: refused while a server runs (`kludge: db import needs the server stopped; run: kludge server stop`); a wrong passphrase changes nothing (`kludge: db import: wrong passphrase or not a kludge export`); a store holding user data (notes, HTTP collections / history, filled or added profiles, saved config docs, Valkey connections, kg roots - not what a start writes) needs `--replace`, which keeps it as `kludge.db.before-import-<UTC stamp>` (`0600`, still under its key); re-encrypted under this Mac's key (minted, written, read back when there is none), counts checked, renamed in; `imported: <file> (<N> tables, <M> rows)`, JSON `{file, tables, rows, backup}`. The passphrase: `/dev/tty` with echo off when stdin is a terminal (twice for export), else one stdin line; 12+ characters (exit 2); never argv / env / output. Every line a pub const in `kludge_storage::transfer`; `cli_out` contract (`db_transfer.rs`) |
| `kludge db seal [--check] [--json]` / `recover [--json]` | The recovery key (7.1; Pluck section 2c): the store's 32-byte key sealed with age (X25519) to the recipient in `$DHISHUMB_RECOVERY_PUB`, else `~/.klugutils/recovery.pub`, as `<data dir>/db-key.age` + `db-key.age.recipient` (both `0600`, temp file + rename). Every opener (server or CLI) reseals when the blob is missing or sealed to another recipient (`recovery: key sealed to <recipient>` in the log; a failure is a warning, never a closed store); a new store, a migration and an import drop the old blob first. `seal`: seals now and prints one line - `recovery: sealed to <r>` / `recovery: sealed to an old recipient (<old>); current is <new>` / `recovery: not sealed (no recovery.pub)` (also the last line of `db list`); `--check` only reads the files, exit 0; no recovery.pub without `--check`: `kludge: db seal: no recovery key (put its public half in ~/.klugutils/recovery.pub)`, exit 1; JSON `{recovery: sealed\|stale\|none, recipient, sealed_to, blob}`. `recover`: refused while a server answers (`kludge: db recover needs the server stopped; run: kludge server stop`); the age secret (`AGE-SECRET-KEY-1...`) from `/dev/tty` with echo off on a terminal, else one stdin line - never argv or env; the key proved to open the store (cipher check + one read), then put in this Mac's Keychain under the account rule, replacing an item only when that item's key does not open the store: `recovered: the store key is in this Mac's Keychain (account <account>)` / `recovered: nothing to do, this Mac's Keychain key already opens the store`; JSON `{account, changed}`; errors `kludge: db recover: no sealed key at <path>` / `... that secret does not open db-key.age` / `... the sealed key does not open this store` (exit 1), `... not an age secret key (AGE-SECRET-KEY-1...)` (exit 2). To move: copy the data dir (`kludge.db` + `db-key.age`) to the new Mac and run `db recover`; `db export` never includes the blob (`kludge_storage::recovery`, kludge-core `db_recovery.rs`; proof: `scripts/recovery-proof.sh`) |
| `kludge db unlock [--dry-run\|--no-migrate\|--keep-rollback\|--drop-rollback] [--json]` / `kludge db backup --tag <t> [--keep 2] [--json]` | Read the store key in the foreground with Keychain prompts allowed (7.1): a self-signed build has no team ID, so the Keychain item's partition list names the binary's cdhash and every rebuild needs one prompt ("Always Allow" asks for the login password) - `scripts/install.sh` runs it after signing. A plaintext store migrates (the normal opener path); a missing one is a no-op that says so. `unlocked: this build reads the store key (account <account>)`, exit 0; JSON `{account, changed}` (`changed`: this open converted a plaintext store). The server, and any CLI opener whose stdin and stderr are both non-terminals (Pluck), read the Keychain with the UI off (`SecKeychainSetUserInteractionAllowed(false)`, at most 5 s on a `kludge-keychain` thread) and refuse with `kludge: this build cannot read the store key without a prompt (account <account>); run in a terminal: kludge db unlock` (exit 1), never minting a key; `kludge`, `server start` and `restart` resolve the key in the foreground and hand it to the daemon over a pipe (`server --daemonize --key-fd N`: 64 hex digits, the one fd that crosses, read once, zeroed, closed, proved to open the store; never argv or env - `key_handoff.rs`). Proof: `scripts/upgrade-proof.sh`. The safe upgrade's steps (`install.sh`, Pluck baseline section 2): `--dry-run` migrates a copy (SQLite backup API) under a throwaway key, no Keychain - `will encrypt <N> tables, <M> rows; will remove kludge.db-wal, kludge.db-shm and <K> lance.bak-* dirs (<size>)` / `nothing to migrate`; `--no-migrate` gets or mints the key with the prompt allowed and never migrates (an older server may run; plaintext: `unlocked: the key is ready; the store is encrypted when the new server starts`); `--keep-rollback` migrates keeping the checkpointed plaintext as `kludge.db.rollback-6x` (`0600`) and the `lance.bak-*` dirs; `--drop-rollback` removes both (`rollback copy removed`); a leftover copy is named by `db list` and the server log. `backup`: `kludge.db.pre-<t>` (`0600`, encrypted under the store key, a plaintext store's key minted first), one read snapshot, checked, the newest `--keep` kept: `backup: <path> (<N> tables, <M> rows)` (kludge-storage `upgrade.rs`) |
| `kludge db rows <table> [--prefix <key>] [-n 200] [--after <key>] [--json]` / `get <table> <key> [--reveal] [--json]` | Read-only peeks for scripts (Pluck): rows in key order as `key  bytes  preview` (one line, 120 chars, `...`), `next: <key>` while more follow (`--after` pages; JSON `{table, rows: [{key, bytes, preview, masked}], next}`); one value pretty (JSON, else text, else `(binary, N bytes)`; JSON `{table, key, value, masked, bytes}`). A non-text key reads / is typed `hex:<hex>`; a vector table's key is the id, its value the payload (no embedding); a full-text index is refused (`fts_notes is a full-text index, not a table`). Secrets masked by `kludge_storage::mask_value` - the DB view's rule too (`MASKED_TABLES` strings; any `{key, value}` object - profile vars, HTTP headers / params - by `kludge_profiles::is_masked_var`; any `is_secret_key` field; `env/profiles` cookie values) - unless `get --reveal`. `SqliteStore::open_read_only`, never the server; `cli_out` contract (exit 0 / 1 / 2) |

**The data dir** (8.8.0, `klug-paths`; `kludge_storage::default_data_dir`,
`kludge-core` `paths::data_dir`): `~/.klugutils/data/kludge`
(`$KLUG_HOME/data/kludge`), whether or not it exists yet; the old
`~/.kludge` is never looked at to decide where the files are. Moving the
one to the other (`scripts/install.sh --migrate`) ended with klugutils tag
`last-migrate`: `--migrate` now refuses at once, and every install mode
refuses, changing nothing, while `~/.kludge` is a real folder and the new
one is missing, printing `kludge: moving files from the old folder ended
with klugutils tag last-migrate. Check out that tag, run ./klug update
there, then come back to main.` (`KLUG_GUARD_ONLY=1` stops right after
that check; `scripts/test-migrate.sh` tests it). A machine whose files
never moved gets one line at start naming `~/.kludge`
(the server log, and the terminal that starts the server) and runs on the
new, empty folder. Everything below written `~/.kludge/...` lives in the
new folder (the store, `models/`, `run/`, `server.log`, `install.json`,
`slm/`, `dap/`). `$KLUDGE_DB_PATH` moves only the store. A config path under the
other folder (`[router.embeddings.bundled] model_dir`, `[router.local]
path`) is rewritten when the server starts (`kludge-core` `data_move.rs`).

Socket lives at `$XDG_RUNTIME_DIR/kludge/server.sock`, falling back to
`<data dir>/run/server.sock` (mode 0600 — an attached session reaches the
whole filesystem, agent credentials and the vault viewer). The server
logs to `<data dir>/server.log`.

### What is shared, and what is not

| Shared (one per server) | Per session |
| ----------------------- | ----------- |
| `SqliteStore` (one writer + reader connections), tokio runtime | `App` and every tab instance |
| `LspManager` — one server per (lang, root) | tty size, `Picker`, cwd, `$SHELL` |
| `Index` + `EmbeddingClient` (the ONNX model) | chat input line, scroll, `@`-picker |
| the in-process LLM (`kludge_agents::local`, one model, one `kludge-llm` worker, turns in order) | which agent a turn goes to |
| `SysMonitor`, `ConfigHub` (the config documents + parsed `Config`) | editor buffers/splits, explorer cwd, git cursors |
| `ChatPane` — one transcript, one set of agents | `ChatView` — see below |
| the profiles (`env/profiles` rows) | the **active** profile (`App::profile_active`, `profile:<name>` in the status row) and its `[env]` part as `SessionCtx::child_env` |
| the chat's key reference (`Services::tab_help`, grows as sessions build tabs) | which tabs are built (`App::tabs`, lazy slots) |
| `CloudHub` (`Services::cloud`) - creds, Valkey pool, HTTP client, table lists | the Cloud tab's active profile, connection pick, cursors, forms |

`DapManager` is deliberately **per session**: a debug session is
single-controller, so two clients launching one would collide. A debug
set's apps each get a `DapManager::sibling` of the session's - still
this session's, never shared.

### Config lives in the database

`~/.kludge/` holds no config file (v3.8+): `kludge.db` (4.0+, SQLCipher
since 7.0; a `lance.bak-<time>/` beside it was a 4.0..=6.0.1 start's
migration of the 3.x store, kept as a backup until 7.0's encryption
removes it - this build reads neither it nor a live
`lance/` or pre-v2 sled `db/`, and refuses to start over one with no
`kludge.db`: `kludge-core` `legacy_store.rs`), `models/`, `run/`, `server.log`, `imported/`. The documents `config`, `keymaps`, `debug`,
`rules` and `profile:<name>` are rows of `config/docs` (TOML text,
verbatim) with 20 versions of history in `config/history`, owned by
`ConfigStore` (`kludge-storage`) behind `Services::hub`
(`kludge-core/src/config_hub.rs`). The server reads them once at start
(after a one-time import of legacy `~/.kludge/*.toml`, moved to
`imported/`); nothing else reads a config file. The thin client gets
what it needs from `Welcome { client: ClientSettings }`; CLI commands
(`config`, `init`, `fetch-models`, `models`) open the store directly
and write through the server (`ClientMsg::ConfigPut`) when one runs.
`$KLUDGE_CONFIG_PATH` / `$KLUDGE_DEBUG_CONFIG` / `$KLUDGE_RULES_PATH`
are override *files* for tests and isolated daemons only.
The in-app editor is the Settings tab (`kludge-tab-settings`): it
saves through `ConfigStore::save` and posts `TabAction::ConfigChanged`,
which the session turns into `reload_config_now`.

Reload is pull, not push: `Services::reload_config()` swaps the hub's
snapshot and bumps `hub.generation()`; the `ChatPane` (on `tick`) and
every session's `App` (`sync_config` in `poll_async`) compare it and
apply, and tabs get `Tab::config_changed`. Store I/O runs in the
session loop, never under the chat lock — `!reload` only sets a flag
on the view.

### Rules for working on this

- **Tabs must never touch the terminal.** Every tab draws into a ratatui
  `Frame`; that is the only reason server-side rendering works at all.
  A tab that writes to stdout breaks every attached client.
- **Never read the process cwd or `$SHELL`.** Under the daemon they are
  the server's, not the user's. Take a `SessionCtx` (in `kludge-tab-api`)
  and read `ctx.cwd()` / `ctx.shell()` instead.
- **A process the session spawns gets `ctx.child_env()`.** The active
  profile's `[env]` part (`kludge_tab_api::apply_env`: a value overrides,
  empty unsets). New spawn sites for user-facing commands apply it; the
  shared ones (LSP servers, ACP agents) must not. Audit with
  `grep -rn "Command::new\|CommandBuilder" crates/*/src` - the list of
  covered / excluded sites is in `docs/guides/profiles.md`.
- **A secret value is never in argv, never printed without `--reveal`,
  never logged.** A CLI verb that takes one reads it from stdin (`kludge
  profile set`; a terminal stdin is refused, never prompted - the one
  exception is a passphrase: `kludge db export` / `import` prompt for it
  on `/dev/tty` with echo off; passphrases are prompted, values never);
  one that
  shows values masks secrets as `MASK` (`********`) by the `http show`
  rule - flagged or `is_secret_key`, an empty value hiding nothing -
  unless `--reveal`; output, server log lines and `Debug`s name keys
  only (`kludge_ipc::EnvEdit`'s `Debug` drops the value). Tests:
  `profile_cmd::tests::set_and_unset_never_print_the_value`,
  `kludge-ipc` `an_env_edit_debug_never_shows_the_value`.
- **What a model reads goes through one rule.** A secret file
  (`kludge_storage::is_secret_path`) never reaches a model, the index or
  a chat turn as content (`SECRET_FILE_WITHHELD`); a neighbourhood handed
  to a model is `Neighbourhood::for_a_model()`; other text a model reads
  goes through `mask_text` / `mask_value` (a tab's `chat_context`
  included). A type holding a secret gets a hand-written `Debug` and a
  test. A new network call, process, clipboard write, listener or file
  outside `~/.kludge` adds its row to `docs/security.md`;
  `scripts/secret-scan.sh` checks the history.
- **The store is SQLCipher; tests use the test key, never the
  Keychain.** Every connection's first statement is `PRAGMA key`
  (`kludge_storage::key`, `encrypt_migration`); a release binary keys
  from the Keychain only. Only `main` installs the Keychain provider
  (`store_key.rs`), so a test binary keeps the fixed debug test key; a
  test that runs a kludge binary passes `KLUDGE_TEST_DB_KEY`
  (`key::TEST_KEY_ENV` / `TEST_DB_KEY_HEX`; debug builds only) and an
  isolated `KLUDGE_DB_PATH` / `XDG_RUNTIME_DIR`. The test key never
  opens a store in the real `~/.kludge`, the Keychain code refuses
  inside a test binary, and `store_key::tests` fails on a provider
  installed anywhere else. A key is minted only for a missing or a
  plaintext store, never over an encrypted one. Anything that copies
  the database (`VACUUM`, an export) produces an encrypted file.
  Creating, importing or trusting a certificate, and any real-Keychain
  run (`scripts/keychain-proof.sh`), need the owner's OK. On Linux the
  provider is the Secret Service (`key::secret_service`), refused inside
  a test binary like the Keychain; `scripts/secret-service-proof.sh`
  proves it on a D-Bus bus and gnome-keyring of its own, never the
  user's.
- **Split shared state from view state.** `ChatPane` holds the
  conversation; `ChatView` holds the half-typed input, the scroll
  position and the context queued for the turn this session is about to
  send. Anything that would look wrong mirrored into ten terminals at
  once belongs in the view.
- **Don't hold the chat lock across blocking I/O.** Every attached
  client renders through it.
- **Work needing a real tty goes through `ClientOp`**, never done
  in-process on the server — see `kludge-ipc`.
- **The server never waits on a Keychain prompt** (7.1). A self-signed
  rebuild has a new cdhash, so its first read of the store key prompts;
  the daemon and headless CLI callers read with the UI off and refuse
  with `KEY_NEEDS_PROMPT` (`kludge db unlock` answers it), and the
  process that starts the daemon hands it the key over `--key-fd`
  (`key_handoff.rs`). Never mint a key because a read was refused.
  On Linux nothing but `kludge db unlock` at a terminal asks a locked or
  missing keyring (`kludge_storage::secret_gate`: the `Locked` property
  is read first; gnome-keyring's unlock dialog grabs the whole keyboard
  and pointer), and a process asks nothing more after one failed or
  unanswered request (`scripts/keyring-locked.sh`).
- **Every log line is dated; logs keep an hour, errors a day** (7.1,
  `kludge-log`). A new log file is written through `kludge_log::append`
  / `kludge_log::line` (stamped, `0600`, under the writers' lock), is
  plain text, and is listed in `server_log::Retention::for_server`; the
  daemon's own stderr is stamped by `server_log`'s stamper, so an
  `eprintln!` in the server needs nothing. No rotation (`*.log.1`).

## Code conventions

- **One crate per tab** under `crates/kludge-tab-<name>/`. Each tab owns
  its state, rendering, and key handling. Cross-tab plumbing goes through
  `kludge-tab-api`'s `TabAction` — tab crates never depend on each other.
- **Every editable buffer is a full vim buffer.** Any text a user can
  edit - an Editor file, the HTTP body / script editors, the Notes
  editor, the Git commit / PR editors, the Settings raw modes, the DB
  row editor, the Files inline edit - is a `kludge_buffer::Buffer` with
  `BufferOpts::vim_full()`: `%` on brackets and quotes, auto-pairs and
  auto-indent by the host's syntax, surround, text objects, `> < = gq
  J`, `.` and undo. The constructor path applies it, so a host cannot
  forget it; `host_vim_table` runs every host constructor through the
  same key table. Opt out only for single-line prompts and the `:` line.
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
  reads, LLM calls, bulk store work (vector search, index writes), DAP
  responses all run on worker tasks;
  results come back through a channel and are merged into state on the
  next tick.
- **Storage trait surface is sync** — SQLite answers a row-at-a-time
  call in microseconds, with no runtime underneath. A full-text search
  on a key press (Notes `/`, HTTP history `/`) is fine; a vector search
  or a bulk write still goes to a worker.
- **Keep `main.rs` thin** — wire up the terminal, construct the app, run
  the loop. All real logic lives in modules.
- **Every pane that shows text answers the same vim vocabulary** — a
  viewer as much as an editor, so anything shown (a filtered Cloud
  value, a diff, a response) can be selected and copied without an edit
  or a save. Editors are `kludge_buffer::Buffer`. Viewers are a
  read-only `Buffer` (`Buffer::readonly`) or drive the shared key machine
  `kludge_buffer::viewer::ViewerKeys` - `json_view::DocView` /
  `ViewerPane` is its stock host (Cloud detail incl. the `.` filtered
  doc, HTTP response, DB detail, Notes detail, Files preview); the Git
  Preview (`DiffView`) and review diff drive it over their own rows
  (`ViewLines`). The set every viewer answers: motions `h j k l w b e W
  B E 0 ^ $ gg G { } %`, counts, `PgUp` / `PgDn` / `zz`, `/` `?` `n`
  `N`, `v` (chars) / `V` (lines) + `y`, `yy`, `Y` (the whole text),
  `Esc` drops a selection. The edit keys (`i a o d c x p u`) never
  change the shown text - inert, or a host action that is not a text
  edit (HTTP `o` opens a scratch, Git `s` / `u` / `d` stage / discard),
  documented in the pane's Here table; the mode reads `read-only`
  (`VISUAL read-only` / `V-LINE read-only` while selecting). A focused
  viewer claims digits (counts) and `?` (`Tab::claims_digit_key` /
  `claims_help_key`), so leave it (`h` at column 0, `Esc`, `[`) before
  a digit switches views or tabs. A host's own keys go first only when
  they don't collide with the set; one that did moved (HTTP save-example
  `e` -> `+`, Git review mark-viewed `v` -> `m`, DB / Notes edit `e` ->
  `Enter` in the detail) or stays on the list pane only. A new viewer
  uses one of the
  two; `kludge-buffer`'s `viewer_vocabulary` test runs the whole set
  against a `DocView` and a read-only `Buffer`, and each host has a `V j
  y` / `i` test.

## Global keybindings

**No Alt or Ctrl built-ins.** kludge runs inside zellij, which owns
Ctrl, under the AeroSpace window manager, which owns Alt. Use F-keys or
`<leader>` chords. The editor's debugger owns F5 / S-F5 / F8 / S-F8 /
F9 / F10 / F11 / S-F11, and users commonly map F2 (`chat.focus`) — so
none of those either. The shell's from-anywhere keys are the
`GLOBAL_KEYS` table in `kludge-core/src/app.rs`; a test there enforces
all of this. With the Alt escapes gone, you leave an input-capturing
tab with `Esc` (twice from editor insert mode), then a digit or
`<leader> N`. The Files `I` inline edit and the Notes editor close the
same way: `Esc` in normal mode on a clean buffer is `:q`; on a dirty
one it stays open and says so (`kludge_buffer::esc_closes`).

**No capital-letter bindings either.** A shifted letter mid-chord is a
pain to type, so nothing kludge invents - a tab command, a popup key, a
leader chord - is a capital. Lowercase letters, two-key lowercase chords,
F-keys; if the lowercase letter is taken, pick another letter or make it
a chord. Not kludge's to rename: vim's own vocabulary in a `Buffer` or a
viewer (`G N V Y U W B E J P O A I C D S X`), the `G` = last row every
list answers, and a courtesy alias beside its lowercase on the same arm
(`y | Y`). The guard `key_scan::no_capital_bindings` (kludge-core) fails
on a new one; the old ones sit in its `ALLOW` list as `vim` (stays) or
`pending` (a remap still owed, retired tab by tab - the plan is
`docs/plans/no-capital-keybinds.md`), and every entry must still match a
line. The editor's chords were the first pass (v4.4.0: `<leader> d`
is debug, `<leader> r d` definition, `<leader> b` previous pane, no
`<leader> P`).

vim's own Ctrl keys have bare-key equivalents in every vim-style box:
`U` is redo (`Ctrl+R`), and `PgUp` / `PgDn` (or `zz`) stand in for
`Ctrl+U` / `Ctrl+D`. New vim keys go in `kludge-buffer/src/vim.rs` or
the `KLUDGE-PATCH: motions` registrations in edtui — both plain keys
only; `no_ctrl_or_alt_in_added_keys` enforces it.

What stays Alt-aware on purpose: the inline terminal encodes Alt+key
as an ESC prefix for the user's shell (`term.rs`), the `kludge-ipc`
codec carries every modifier, and the `keymaps` document accepts `alt+` /
`ctrl+` for the *user's* own bindings. The built-in `keymaps` document
(what a store with no saved one runs) ships seven such user bindings
active - `ctrl+e g h l n t y` -> `tab.editor git http cloud notes
settings files` - for terminals where Ctrl is free; they are not
built-ins (`GLOBAL_KEYS` stays Ctrl-free), never reach a focused chat
input or inline terminal, and a zellij user deletes them.

| Key            | Action                                  |
| -------------- | --------------------------------------- |
| `?`            | Searchable keybinding modal, opened on **Here** - the focused pane's keys - then categories · fuzzy · semantic; a tab may claim a plain `?` (`Tab::claims_help_key`: Cloud's Valkey value search, a focused text viewer's backward search) |
| `F1`           | Same modal — works from input-capturing tabs, where a bare `?` is typed |
| `<leader> ?`   | Same modal — the chord the editor answers too |
| `q`            | Quit (when chat not focused) - asks first over the tab's bottom row: `y` / `q` ends this session (quits with `--standalone`), `Esc` or any other key stays and is dropped; `[ui] confirm_quit = false` quits at once. Unsaved editor buffers are named (`end this session? 2 unsaved buffers (main.rs, lib.rs) - y / q to end it, ...`; `Tab::unsaved_buffers`). `Q` stays the tab's |
| `Tab` / `S-Tab`| Cycle tabs (when active tab doesn't capture input and doesn't `claims_tab_key()` — the HTTP tab claims it for its sub-tabs; use `<leader> N` / digits there) |
| `1`..`9`       | Jump to tab N in the configured order (`[ui] tabs`; when active tab doesn't capture input; the Cloud tab keeps `1`..`5` (its Adapt view opens with `A` in Valkey) and Notes `1`..`2` for their views - `Tab::claims_digit_key`; a focused text viewer takes every digit as a count) |
| `<leader> 1`..`9` | Jump to tab N — the shell's leader, or the editor's in normal mode |
| `<leader> <leader> e` / `g` / `h` / `c` / `n` / `s` / `f` | Bring Editor / Git / HTTP / Cloud / Notes / Settings / Files forward (built on first visit) — every tab, an editor buffer included; the second leader shows the letters (`TAB_LEADER_TREE`). Keymap actions `tab.<name>`; the default `keymaps` document binds `ctrl+e g h l n t y` to them as *user* bindings |
| `<leader> <leader> q` | Quit from every tab, an editor buffer included (`GlobalChord::Quit` -> `TabAction::RequestQuit`): the `q` confirm; in an edit session (`kludge <file>`) the Editor's `:qa` - refused while a buffer is dirty, else the session ends with 0. On the tab group's sheet as `q  quit` (`TAB_GROUP_EXTRA`; `TAB_LEADER_TREE` stays the tab letters). Keymap action `quit` |
| `<leader> <leader> <leader>` | Session switcher: the server's sessions; `Enter` moves this terminal to a detached one (`ClientMsg::Switch`; the one left keeps running detached), `n` a new session here, `d` ends a detached one. Also F4 > "Switch session...", keymap `session.switch`. Not inside an editor buffer yet (its leader keeps the tab group) |
| `F4`           | Open the cross-app command palette (from every tab; not while the chat input or the terminal has the keys) |
| `<leader> f` / `F3` | Workspace search modal, Files mode (`F3` from every tab; not while the chat input or the terminal has the keys); `Tab` cycles Files / Text / Vector / RAG / Ask - Vector is plain cosine over every indexed root's chunks and every note; RAG is the code graph's neighbourhood of the query as the chat would send it (`w` `!why`, `d` `!design`, `=` / `-` budget) |
| `<leader> /`   | Workspace search modal, Text (grep) mode |
| `i`            | Focus chat input                        |
| `<leader> i`   | Focus chat input - every tab, an editor buffer included |
| `Esc`          | Defocus chat input → return to tab; hides a focused inline terminal (its shell keeps running) |
| `<leader> c`   | Cycle chat: collapsed → normal → maximized, and focus its input when shown (`Esc` gives the keys back; alias: `\` where the tab is not typing) |
| `<leader> s`   | Show the inline terminal (started on first use) and give it the keys; `Esc` hides it, the shell kept (alias: `` ` `` where the tab is not typing; with the terminal focused a backtick goes to the shell) |
| `<leader> p` | Profile picker: `@` on this session's app profile, `Enter` sets it, `Esc` cancels (the editor answers it too; its previous pane is `<leader> b`). Palette: "Set app profile..." everywhere, "Set HTTP profile..." (a pin) in the HTTP tab |
| `!`            | Suspend to `$SHELL` (exit shell to return) |
| `~`            | Toggle the system / process popup overlay |

`<leader>` is the global chord prefix (`[editor] leader`, space by
default), and **its chords mean the same thing in every tab**: `f` /
`/` search, `c` / `s` cycle chat / terminal, `i` focus chat, `p`
the profile picker, `?` help, `1`..`9` tab N, and the leader again opens
the tab group (`<leader> <leader> e g h c n s f`, and `q` quit). One table and one
state machine, `kludge_tab_api::leader` (`GLOBAL_LEADER_TREE`,
`TAB_LEADER_TREE`, `Leader`, `GlobalChord`). The shell runs it for every tab that doesn't capture
input **and** for every tab that captures without typing
(`Tab::allows_leader`: the Git review, a full-size Cloud detail or HTTP
response, the HTTP runner, the Settings history); the editor owns the
leader in a buffer for its own tree (splits, `D` debug, `r` LSP...)
and delegates these through `GlobalChord::of_code` (the tab group
through `GlobalChord::of_tab_code` after its own `<leader> <leader>`),
posting the same `TabAction`s (`TabAction::ActivateTab(name)` for a
letter). A tab's bare key stays the tab's: bare `f` fetches a
token in HTTP Auth, bare `p` pulls in Git; `<leader> f` / `<leader> p`
are search / the picker there as everywhere.

**No tab binds a bare `Space`.** It is the leader and nothing else
outside a text field or a vim buffer (where Space is text or a
motion). Toggles and cycles are `t` (or `Enter` where it means
"choose", or where `t` is already the kind cycle), row marks / `[x]`
checkboxes `m` (Files mark, HTTP key / value rows). The
`key_scan::no_bare_space_bindings` guard (kludge-core) fails on any
`Char(' ')` used as a key pattern in `crates/*/src` outside
`kludge-buffer`.

The prefix is **speculative**: pressing it arms a pending state and the
shell waits for the second key. A chord key acts; `Esc` cancels; the
leader again opens the tab group (a third press opens the session
switcher - not yet inside an editor buffer, whose own leader keeps the
group); anything
else means the leader was not a chord, so the shell replays one leader
keystroke to the tab and then hands the key to the tab too (never to a
shell built-in) - harmless, since no tab binds Space. No opt-out is
needed.

Pause with a prefix pending and the **which-key sheet** opens over the
bottom row of the tab after `[editor] which_key_delay_ms` (300 ms; `0`
opens at once): **one line** at every level, `Space  / search text  c
cycle chat  d +debug ...` (`key word`, a group `+name`), ending in `?
keys` (`F1 keys` on a level where `?` is no chord). A level wider than
the row pages - `... 1/3  Right more` - and `Right` / `Left` show the
next / previous page (`kludge_tab_api::PAGE_NEXT` / `PAGE_PREV`, only
while the sheet is up and has pages; nothing is dropped). `Backspace`
(`BACK_KEY`) goes back one level - the tab group to the leader's level,
the first level cancels; a tab that owns its leader answers it through
`Tab::which_key_back` (the editor). None of the three is a chord of any
level (`whichkey` tests). Walk deeper and it follows; complete the
chord and it closes. While it is up (or not), `Esc` cancels the chord
without replaying the leader. The shell's sheet lists the global chords
in every tab; tabs with chords of their own report their pending level
via `Tab::which_key`.

Chat and the inline terminal both start hidden; a fresh session is all
tab.

Per-tab keys (vim motions, ex commands, fold chords, …) live in each
tab's `CLAUDE.md` and source.

User-keymap additions go in the `keymaps` config document (`kludge
config edit keymaps`) — additive only;
built-ins always win for plain letters/digits. User globals on an
F-key (or a Ctrl/Alt chord, if you want one) fire even from
input-capturing tabs, so F2 →
`chat.focus` works from inside an editor buffer. See the document's
in-line comments (`kludge config export keymaps`) for the full action
list.

There is no hint bar; `?` opens on the **Here** section for the current
pane. Its first category, selected on open, is the focused pane /
state's keys with full descriptions (`Tab::help_here`), titled `Here:
<state>`; `Tab::hint_row` is the same table's short form, kept as
the data source (nothing draws it). **A tab's keys are written once**
(docs/plans/help-one-source.md): one `kludge_tab_api::HelpTable {
title, here, keys }` per pane / state (`keys` are `HereKey` rows `(key,
short, full)`), listed by `Tab::help_tables` with the focused one from
`Tab::here_table`; the trait derives `help_here`, `hint_row`,
`help_sections` (the modal's categories, the chat's key reference and
the generated `docs/guides/keys.md`) and `hints` (the "<Tab> - most
used" category) from them - a converted tab overrides none of the four.
The recipe for converting a tab is in `crates/kludge-tab-api/CLAUDE.md`;
the Files tab is the worked example. A tab not converted yet keeps its
`HereKey` slices and its own overrides (a state with no table falls
back to the first eight of `Tab::hints()`). Then **Type** (what you
can type into - the `F4` palette, the chat and `!help`, the search, `/`
here - from the shell's tables, `global_help::TYPE_ROWS`), then the
global and tab categories; `j`/`k` and `h`/`l` browse, `/` fuzzy-searches
every binding (Here included) with matched characters highlighted, and
an embedding pass appends `~related` bindings the fuzzy match missed,
when an embedding backend is reachable. Mid-chord, "which key, from
here?" is the which-key sheet: a pending chord prefix opens it over the
bottom of the tab after a short pause, costing nothing the rest of the
time. The tab-local footers that existed already (the DB view's, the
HTTP Profiles view's, the Git review view's, the profile picker's and
the session switcher's) are **one line drawn from the state's
`HelpTable`** (`kludge_tab_api::table_line`: the rows in table order,
most useful first, paged `... 1/n`, `? keys` last - `F1 keys` where `?`
is the state's own) beside any state text; no key string is written
by hand. Don't add new footers - add a table. When a tab gains a
state, give it one. The `?` modal's rows are one line each; the
selected row's whole text is the detail line at its bottom.

**Guides are walkthroughs, keys.md is the key list.** `docs/guides/keys.md`
is generated (`KLUDGE_BLESS=1 cargo test -p kludge-core --bin kludge
keys_md_is_current`) and shipped in the help corpus with the guides; a
guide links `keys.md#<tab>` and carries no table headed `Key` / `Keys`
(`guide_scan::no_key_tables_in_guides`; `KEY_TABLE_ALLOW` lists the
guides still owed and shrinks only), no version tags and no changelog
prose. Changing a section a `docs/slm/*.jsonl` source names means
remapping that source (the `slm_cmd` tests list what no longer
resolves) and remeasuring recall (`measure_help_recall`,
`measure_key_search`).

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
4. Register the tab in `crates/kludge-core/src/app.rs::tab_slots` as a
   lazy slot: `TabSlot::lazy(TabSpec { key: "<name>", name: "<what
   Tab::name returns>", role }, Box::new(|services, ctx, config| ...))`,
   wrapped in `#[cfg(feature = "tab-<name>")]` if it's an addon. The
   constructor runs on the tab's first visit with the config current
   then; anything else per-session it needs (the `Picker`, the
   `DapManager`) is captured. Settings its `config_changed` reads but
   `new` doesn't take are applied in the constructor. The spec's `role`
   must equal the tab's `Tab::role()` (the role map is built from specs,
   before the tab exists). Add `<name>` to `kludge_config::DEFAULT_TABS`
   where it belongs in the default order (`order_tabs` lays the slots
   out by `[ui] tabs`) and, if it gets a letter, to
   `kludge_tab_api::TAB_LEADER_TREE` (and the default keymaps' Ctrl
   block). Never address a tab by index - use its `TabRole` or its
   name; never deref an unbuilt slot - go through `App::tab_mut` /
   `ensure_built`.

## Working agreements for AI contributors

### Daemon-era rules (learned the hard way)

A review of the client/server work found twelve confirmed bugs that a
single-process mindset produces reliably. Each rule below is one of
them, generalised. Check these before claiming daemon code works.

- **"For whom?" state lives on the view, never the shared pane.** If a
  value answers *which terminal asked* — a job result, queued context,
  the cwd, project rules, an input line, a scroll position — it belongs
  on `ChatView` / the per-session tab, not `ChatPane` / `Services`.
  Putting `ctx_jobs` on the shared pane handed `!grep` output to
  whichever session ticked first; bootstrapping `Rules` from the
  server's cwd gave every repo the first repo's lints.
- **The chord prefix is speculative — don't reintroduce a reservation
  opt-out.** `Tab::reserves_key` was removed in v3.0: the shell can't
  know a second key is coming, so it arms a pending state, and on any
  non-chord key replays one leader keystroke to the tab and then hands
  the key to the tab too - never to a shell built-in (`Space !` used to
  suspend kludge to `$SHELL`; v5.8.0). Tabs bind the bare key normally - except `Space`, which no
  tab binds (the guard `no_bare_space_bindings`). A tab that captures
  input without typing must answer `Tab::allows_leader`, or the global
  chords go dead there; a tab that owns the leader itself (the editor,
  in normal mode) must delegate the global chords
  (`GlobalChord::of_code`) and report its pending level from
  `Tab::which_key`, or the sheet goes blind there. When touching
  chords: `grep -rn "Char(' ')" crates/*/src`.
- **Never `.lock().unwrap()` on daemon-shared state.** Use
  `.lock().unwrap_or_else(|e| e.into_inner())`. `catch_unwind` keeps
  the daemon alive after a session panics, so a poisoned mutex would
  otherwise strand a live server that can serve no one.
- **A cache of disk state needs a refresh-or-evict story on day one.**
  `DocStore` cached file text with no eviction; a closed-then-rewritten
  file reopened stale and `:w` clobbered the disk. Rule: a *clean* cached
  document is only a cache — disk wins; only a *dirty* one is
  authoritative.
- **Every writer of a shared document must go through the store.** The
  explorer's inline edit opened a private `Buffer` and the file became
  two divergent writable copies. New `Buffer::open` call sites take the
  `SharedDocs`, not `None`, unless the buffer is genuinely per-view
  (scratch, host-persisted).
- **Relaxing a guard needs the same safety for every case the guard
  covered.** `:wload` stopped refusing on dirty buffers because file
  text survives in the store — but scratch buffers never publish, so
  they were silently dropped. Enumerate what the guard protected.
- **`std` retries `EINTR` for you; a signal handler can't wake
  `accept()`.** Setting a flag in the handler and clearing `SA_RESTART`
  did nothing — `UnixListener::accept` loops on `EINTR` internally.
  Wake the loop deliberately (a watcher thread that connects once).
- **Never signal a pid read from a file without proving it's yours.**
  `server.json` survives a crash; the pid gets recycled; `install.sh`
  runs `server stop` automatically. Check the socket answers *and* the
  process's `comm` is kludge - or `kl`, the second installed name a
  daemon auto-started through it runs under (v5.8.2) - before `kill`.
- **Nothing observable to the client before the session is registered.**
  Write `Welcome` after `spawn_session` + `registry.insert`, before
  `attach_client`. Otherwise a spawn panic leaves a client hung on a
  Welcome it already received.
- **No blocking I/O under the chat lock — and know the list.** Today
  `!ship` (git) and `!file`/`!lint` (fs) still run under it and freeze
  every attached terminal for their duration. `!search`, `!index`
  (5.0; it used to embed under the lock), embeddings routing, chat RAG and both `!agent` retrievals run on workers
  (`prepare_turn` / `spawn_retrieval`) and dispatch from `tick`. Code
  under the lock that needs an embedding calls
  `EmbeddingClient::begin_load()`, never `embed()`. Don't add to the
  list; convert to `rt.spawn` + channel like `!grep`/`!sh` already do.
- **An expensive shared resource loads on first use and has an unload
  story.** The bundled ONNX model used to load in `Services::new`: 240 MB
  and a thread per core with zero sessions attached. It now lives in
  `LazyModel` (`kludge-agents/src/embeddings/lazy.rs`), loads on the
  first embed on its own thread, idles out after
  `[router.embeddings] idle_unload_minutes`, and anything that must not
  wait (the `?` help modal) uses `is_resident()` / `embed_if_resident()`.
  The in-process LLM (`kludge-agents/src/local.rs`, 6.0) has the same
  shape: no model and no thread until the first `kind = "local"` turn,
  every turn on its `kludge-llm` worker (never the caller's thread or the
  chat lock), dropped after `[router.local] idle_unload_minutes` with the
  worker thread ending too; `kludge server status` reports it.
- **Per-render work multiplies by the client count — render only when
  something changed.** The loop redrew every session at 10 Hz, and the
  editor re-highlights on each render, so three idle windows on a big
  file pegged the CPU and lagged input. A window now draws only within
  a settle window of the last change (`App::run`). Corollary: a tab must
  **not** drain its async channels inside `render` — that couples "keep
  LSP/DAP/sync alive" to "repaint", which blocks skipping idle draws.
  Drain in `Tab::poll` (runs every loop, returns whether to redraw);
  keep `render` pure. This is the same tick-vs-render split chat already
  has.
  And every source of change must feed `last_change`: pty output did
  not (`pump` only reported the exit), so a running `uv sync` froze on
  screen 1.5 s after Enter while the process finished behind it (v3.28.1).
  The converse holds too: work in flight that draws nothing is **not** a
  change - a pending index job counted as chat activity and repainted
  every session at 10 Hz for the whole run (8.2; its end is the change,
  `ChatPane::index_news`).
- **A key's frame must never wait on a timer or on background work.**
  8.1's client polled the tty for 16 ms between drains, so every frame
  answering a key waited out the poll (19 ms key-to-frame on any file
  while the frame itself took 2-4 ms); a held key drew a frame per
  repeat however far the frames fell behind. Now the client wakes on a
  frame (one channel for server messages and keys), the session loop
  skips frames while input is queued (`Frontend::input_pending`,
  `MAX_DEFER` 33 ms), and indexing, embedding and the local model run
  at `UTILITY` (`kludge_tab_api::qos`): a new background thread or pool
  gets the class where it starts - a thread does not inherit it, and
  raising the frame path instead measured nothing. A key that changes
  no text must not copy the document (kludge-buffer `seen_lines`).
  Measure with `scroll_perf_tests` (kludge-core) before claiming a
  scroll is fast.
- **Every user-reported bug gets a scenario** (`crates/kludge-core/tests/scenarios/`,
  `docs/TESTING.md`) that fails on the build before the fix and passes
  after, in the same change; quote the before-failure in the report.
- **Test multi-client behaviour with two live clients.** Every finding
  above is invisible from one terminal. Drive a second `kludge` under
  `script(1)` against an *isolated* daemon (`XDG_RUNTIME_DIR=/tmp/x
  KLUDGE_DB_PATH=/tmp/x/kludge.db`) — never against the user's running
  server, and never with a socket path over 103 bytes.
- **Don't black-box keychords through a pty; unit-test the state
  machine.** The image-capability probe (`from_query_stdio`) writes to
  the tty and reads the reply; under a bare `script(1)` pty there's no
  responder, and leftover bytes get parsed as phantom key events that
  eat the first real keystroke. That makes `printf`-driven chord tests
  flaky and non-reproducible. Extract the resolution to a pure function
  (`kludge_tab_api::leader::Leader` is the pattern) and test that; use the pty only for
  a corroborating smoke check. And `cargo build` before running the
  binary — `cargo check`/`cargo test` won't refresh `target/debug` in
  a way you can rely on for a manual run, and a stale binary invents
  failures.
- **Glyphs drawn on many rows must be ASCII.** A symbol outside ASCII
  can render wider than the one cell ratatui gives it, depending on the
  user's terminal, font fallback and zellij — and the Unicode width
  class doesn't predict it (`▸ ▾` are "narrow" and still shifted). The
  v3.4.0 editor gutter put `▾` on every block's first row, and each such
  row pushed its number, the pane border and the text one cell right.
  Gutters, markers, tails and truncation ellipses use ASCII
  (`+ - * > ...`) — a leading `…` on a shortened path shifted the
  explorer sidebar's border the same way. Box-drawing
  borders (`│ ─`) are the accepted exception. **Everything rendered is
  ASCII except box-drawing / block elements (U+2500..U+259F)** — the
  East-Asian width class is not a reliable test, so don't argue a glyph
  in on "it's narrow". User content (a file, a diff, an HTTP body) is
  the other half: it is normalized at draw time by the terminal's
  measured behaviour — the attach probe fills `TermCaps.glyph_widths`
  and `NormalizingBackend` swaps widened glyphs for ASCII (see
  `kludge-ipc`; `scripts/termprobe.py` is the manual diagnostic).
  Two guards (kludge-core) enforce the chrome rule:
  - `glyph_scan::every_literal_is_ascii_or_box_drawing` reads every
    string / char literal in `crates/*/src` (comments, `#[cfg(test)]`
    code and `dlog(..)` calls skipped; `\u{..}` escapes decoded) and
    fails with `file:line: chars | line`. It covers the states no test
    draws — a loading title, an overlay footer, a status message. Its
    `ALLOW` list is keyed by line text, not number; an entry needs a
    reason (opt-in glyphs, parsers reading model output) and a stale one
    fails `every_allow_entry_still_matches_a_line`.
  - `app::glyph_guard_tests::every_screen_draws_only_ascii_and_box_drawing`
    renders every tab and overlay at 120x40 with default config —
    including a Git repo with a staged / unstaged / untracked file, the
    Log + diff, the commit editor, an HTTP request, Notes and DB with
    data — and fails on any cell outside the set, listing `screen y x
    char`. A new screen or overlay gets a line in its `screens()`.
- **A test never asserts on a process-wide counter.** Generation
  counters (`cloud_creds_generation`, `env_store::generation`, ...) are
  one `AtomicU64` per process, and `cargo test` runs the binary's tests
  in parallel, so another test's bump lands between your setup and your
  assertion: `env_store prepare...` (v3.12.0) and
  `a_short_token_does_not_loop_the_login` (v3.21.0) both flaked that way.
  Inject the counter (`CredCache::with_generation`) or assert on the
  store / the deadline the test controls; never on the global.
- **A test that drafts text names its agent.** The Git tab's commit /
  PR drafts go to the agent with the `commit` / `pr_comment` role and,
  with none, fall back to an ollama on `localhost:11434`. A tab test
  built on `Config::default()` therefore reaches a real model when one
  is listening (v5.11.0's PR-create test did, on the first run). Give
  the fixture's in-process `echo` agent the role (`config.agents[0]
  .roles.push("pr_comment")`), as `ship_tests` does, and treat any test
  whose output depends on what is installed as a bug.
- **A test waits on state it controls, never on the clock.** Three
  tests cost a dozen gate reruns in Oct 2026 by racing wall time under
  load: a fake server that slept between chunks (gate the next chunk on
  a channel the test signals *after* it has observed the state), a
  `took < 2.5 s` bound against a 3 s sleep (drop it; the timeout
  message already proves the setting), and a thread count that
  included macOS libdispatch threads (count only `kludge-*` /
  `tokio-*`). Deadlines are hang-catchers only (60 s), never the
  assertion; a `!settle(..)` negative wait is always a race. The git
  tab's `git status` takes `index.lock` opportunistically, so a test
  settles the tab (`in_flight == 0`, no pending preview) before any op
  that writes the index.
- **A child whose env sets `PATH` is started by its full path.** std
  starts a bare program name under a changed `PATH` with `fork` +
  `execvp` instead of `posix_spawn`, and a `fork` of the server holds
  every allocator lock for its length and leaves every page
  copy-on-write until the exec: each session's next frame waits. The
  Editor's git diff (asked 300 ms into every burst of typing, with a
  profile `PATH`) cost a 3-4 ms hitch per run in the typing probe, more
  in a big server. Resolve the program on the child's `PATH` first
  (kludge-tab-editor `gutter_git::git_program`) for anything spawned
  while the user types or scrolls.
- **Nothing is held for more than a day** (the memory rule). Every
  long-lived in-memory structure in the server gets a size bound and an
  age rule: unused for `kludge_idle::MAX_IDLE` (24 h) it is released by
  a sweep (`Services::sweeper`, registered in `register_sweeps`, run
  from `background_tick`: hourly, secrets every 5 minutes; an idle
  server pays one `Instant` comparison per tick). The rule never loses
  the user's content: drop an in-memory copy only when it comes back by
  itself on next use (a clean document from disk, a decoded image, a
  diff); otherwise keep it, or move it to the store (the chat
  transcript's `auto-<time>` rows). A session with no input for a day
  runs `shed_caches` then `Tab::shed_idle` once (`App::tick_idle`). A
  new map keyed by something the user opens is a `kludge_idle::IdleMap`
  with a cap, or says in its doc comment why it is bounded otherwise.
  Tests take a `Clock::manual` and move it; never sleep a day.
- **Don't re-do expensive work per open.** The help modal re-embedded
  its whole corpus on every `?` — ~65 remote calls. Cache across opens
  and key the cache to its inputs.


- **A data change ships with its conversion.** The index through
  `INDEX_VERSION` and the server's upgrade pass (`kludge-core`
  `index_upgrade.rs`: every root whose version differs is re-run in the
  background, the status row says so), the notes through serde
  defaults (`#[serde(default)]` fields: a note an older build saved
  loads unchanged), the store through its version keys (`FTS_VERSION`,
  `schema_version`). A release never asks the user to run a rebuild:
  the owner's upgrade is `git checkout vX.Y.Z && ./scripts/install.sh
  --upgrade && kludge server restart`, and nothing more.
- **Every change ships as a version bump.** Size it: small change /
  fix → patch (`3.4.0 → 3.4.1`), medium change / feature → minor
  (`3.4 → 3.5`), big change → major (`3 → 4`). Bump
  `[workspace.package] version` (+ `cargo update -w`), date the
  `CHANGELOG.md` `[Unreleased]` section with an Upgrading line, update
  the README's `git checkout vX.Y.Z` / `--version` pins, commit
  `release: vX.Y.Z — …`, annotated-tag it, push `main` and the tag.
  Users install by cloning and building, so there's no tarball upload.
  After the install (`install.sh` copies the binary to `~/.local/bin`)
  and `kludge server start`, **`cargo clean`**: Cargo never prunes
  `target/`, and every bump rebuilds the whole workspace under new
  hashes - it reached 442 GB and filled the disk mid-build (2026-10-28).
  The next gate starts cold (~6 min of tests); that is the price.
- Prefer small, focused PRs that touch one crate at a time.
- Don't add a dependency without flagging it in the PR description.
- Every crate declares the dependency features it uses: removing the
  LanceDB stack (4.0) exposed one that leaned on its feature unification
  (`tokio::fs` in kludge-tab-http). `cargo check -p <crate> --tests` on
  its own is the check.
- The old stores' crates stay out: `kludge-storage`
  `guard_tests::no_legacy_store_crates` reads `Cargo.lock` and fails on
  any `lance*` / `arrow*` package or `sled`.
- New public functions get a one-line doc comment; private helpers do
  not need comments unless the *why* is non-obvious.
- Tests live next to the code they cover (`#[cfg(test)] mod tests`).
- Cross-tab tests don't belong anywhere — keep tests per-crate and
  small, exercise integration by running the binary.
- Before claiming a UI change works, run the binary (`cargo run`) —
  type checks and unit tests do not catch layout regressions.
- `cargo test --workspace` is the smoke check, **plus a plain `cargo
  build -p kludge-core`** (no `--tests`): a `#[cfg(test)]`-gated import
  used by non-test code passes every test and breaks the release binary
  (v3.34.0 shipped that way; v3.34.1 fixed it). `cargo check
  --no-default-features -p kludge-core` covers the slim-build matrix
  (no addon tabs); add that before touching feature gating.
- **Zero compiler warnings at check-in.** `cargo build --workspace
  --all-targets 2>&1 | grep '^warning: ' | grep -Evc 'linker stderr|generated [0-9]+ warning'`
  must print 0 (dev and release) before a release commit; a non-zero
  count stops the chain like a failed test. Test-only items get
  `#[cfg(test)]`, dead code is removed, never allowed. What the count
  excludes is the macOS linker's `__eh_frame section too large` note on
  the dev-profile `kludge` *test* binary (`bin "kludge" test`: the
  binary's debug info, not a compiler warning; since the LanceDB stack
  left, the dev `kludge` binary and the `kludge-storage` test binary no
  longer print it, and the release build prints nothing) and
  the per-crate `generated N warning(s)` summary lines, which only
  restate warnings already counted by their own `warning: <message>`
  line. A builder brief says "zero warnings in the crates you touch".

[Ratatui]: https://ratatui.rs
[SQLite]: https://sqlite.org
[yazi]: https://github.com/sxyazi/yazi
[Bruno]: https://github.com/usebruno/bruno

## Agent roster

The division of labour for this repo, so the expensive model spends its
tokens on design, briefs, review and decisions:

| Agent | Model | For |
|---|---|---|
| (the session itself) | Fable | design, task briefs, code review, measurement calls, gates, commits |
| `builder` | Opus | code changes with tests |
| `mechanic` | Sonnet | scripts, configs, docs, running benches and tests, service operations |
| `scout` | Haiku | read-only lookups: files, logs, CI, status, document summaries |

The session designs, writes the brief, reviews the report, decides, and
commits. Agents do the work; they do not commit.

A good brief names:

- the files the change touches
- the design to follow (and any constraints it must not violate)
- the tests that must pass
- what to report back

Review the report, not the diff dump, before committing from the session.
