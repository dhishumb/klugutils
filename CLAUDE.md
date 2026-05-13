# kludge — agent instructions

A terminal UI workbench built with [Ratatui]. Tabs across the top each host an
independent tool; a persistent chat agent at the bottom can drive any tab.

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
  syntect highlighting and an LSP bridge for diagnostics. v0 hosts a
  single buffer; v1 will add a buffer list and horizontal/vertical
  splits. Inherits the host terminal's palette — no painted background.
  Files-tab `E` (capital) promotes the highlighted file into this tab.
- **Tab 4 — Git.** lazygit-flavored read-only browser (v0): repo
  dropdown driven by `[git] repos = […]`, panes for branches, status,
  log, and a diff view backed by a read-only `editor::Buffer`. Shells
  out to the user's `git` binary; v1 will add stage/unstage/commit/
  push/pull and `gh` integration for PRs.
- **Tab 5 — DB.** Read-only browser over the embedded LanceDB. Three
  columns: tree picker (KV tables — vector tables show too but their
  schema differs and `iter` returns empty), entries (paginated,
  filterable with `/`), and decoded value (JSON pretty-print or hex
  preview). `v` opens an inline vector-search prompt over the coder
  index; `Enter` on a hit routes the file to the Editor tab via
  `OpenInEditorTab`.
- **Tab 6 — Notes (addon).** Markdown notes persisted as rows in the
  LanceDB vector table `notes/items` (id / embedding / payload_json:
  title, body_md, tags, timestamps). List + detail split, `n`/`e` to
  create/edit via an inline `kludge_buffer::Buffer` popup, `d` to
  delete, `/` to filter by title, vector search prompt for semantic
  recall. Gated by the `tab-notes` cargo feature.
- **Bottom chat pane.** Always-on chat agent that can answer questions and
  dispatch commands to whichever tab is active (e.g. "GET this URL", "open
  the parent directory").
- **Future tabs.** Add as needed — see `.claude/skills/add-tab`.

## Tech stack

| Concern              | Crate                       | Notes                                  |
| -------------------- | --------------------------- | -------------------------------------- |
| TUI framework        | `ratatui` 0.30              |                                         |
| Terminal backend     | `crossterm` 0.29            |                                         |
| Error reporting      | `color-eyre` 0.6            |                                         |
| Storage (KV + vec)   | `lancedb` 0.27 + `arrow` 57 | All persistence — chat transcripts, HTTP collections / envs / history, editor workspaces + breakpoints, coder index, notes. KV tables = 2-col binary; vector tables = id + embedding + payload_json |
| HTTP                 | `reqwest` 0.12 (rustls)     | HTTP client tab + ollama (embeddings + native chat agent) |
| Async runtime        | `tokio` 1                   | Worker thread for HTTP / LSP / DAP / pty / coder loop; LanceDB calls `block_on` against this |
| Serialization        | `serde` + `serde_json`      | Request/response models, payloads      |
| TOML config          | `toml` 0.8                  | `~/.kludge/config.toml`, `keymaps.toml`, `debug.toml`, `rules.toml` |
| Multi-line input     | `tui-textarea` (planned)    | Chat bar + request body editor          |
| Syntax highlighting  | `syntect` 5                 | Files-tab text preview                  |
| Inline images        | `ratatui-image` 10 + `image`| Files-tab image preview (chafa off)     |
| SVG rasterization    | `resvg` 0.47                | Files-tab SVG preview                   |
| Modal text editor    | `edtui` 0.11                | Editor tab + Git commit / PR / Notes inline editors |
| LSP client           | `async-lsp` 0.2 + `lsp-types` 0.95 + `tower` 0.5 + `tokio-util` | Editor LSP integration + tokio↔futures bridge |
| DAP client           | hand-rolled (`kludge-dap`)  | Same `Content-Length:` framing as LSP, but JSON-RPC-style messages with `type:` discriminator. No upstream crate dependency. |
| Inline pty terminal  | `portable-pty` 0.9 + `vt100` 0.16 + `tui-term` 0.3 | Backtick-toggle terminal in chat slot |
| Diff rendering       | `similar` 2                 | `!apply` step previews                  |
| Clipboard            | `arboard` 3                 | Files-tab `Y` copy-path                  |
| Repo walker          | `ignore` 0.4                | gitignore-aware walk for `!index`       |
| Hashing              | `sha2` 0.10                 | Chunk-id derivation + note-id derivation |
| Lint-rule engine     | `regex` 1 + `globset` 0.4   | `[[lints]]` deny / require regexes      |
| Legacy sled (migrator only) | `sled` 0.34          | Read-side only for `kludge migrate-sled`; no live TUI dep |

Add dependencies only when a tab actually needs them — keep the binary lean.

## Workspace layout

Cargo workspace; each tab + the shared layers live in their own crate
under `crates/`. The binary is built from `kludge-core`.

```
kludge-core/             # bin crate — app shell, main, chat, runtime, sysmon, term
kludge-tab-api/          # Tab trait, TabAction, ChatContext, Attachment, HelpSection, TabRole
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
```

Addon tab crates are pulled in via `optional = true` deps on `kludge-core`,
gated by `tab-http` / `tab-db` / `tab-notes` features. `cargo check
-p kludge-core --no-default-features` produces a slim build of just the
core tabs (Explorer / Editor / Git). No tab crate depends on another
tab crate — cross-tab communication routes through `TabAction` only.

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

See `docs/ARCHITECTURE.md` for the module diagram and data flow.

## Code conventions

- **One crate per tab** under `crates/kludge-tab-<name>/`. Each tab owns its
  state, rendering, and key handling. Cross-tab plumbing goes through
  `kludge-tab-api`'s `TabAction` — tab crates never depend on each other.
- **`Tab` trait** (in `kludge-tab-api`) defines the surface every tab exposes
  to the app shell: `name()`, `render()`, `handle_event()`, `role()`,
  optional `captures_input()` / `chat_context()` / `hints()` /
  `help_sections()`.
- **`TabRole`** tags the role-y tabs (`Editor`, `Explorer`, `Git`) so the
  app shell can route actions like `OpenInEditorTab` by role lookup instead
  of by hardcoded index. Addon tabs return `TabRole::Other`.
- **Chat agent lives in `crates/kludge-core/src/chat.rs`** and is a sibling
  of the tabs, not a tab itself. It can dispatch typed commands to the
  currently-focused tab.
- **No blocking work in the render loop.** HTTP requests, large file reads,
  LLM calls, LanceDB ops, DAP responses all run on worker tasks; results
  come back through a channel and are merged into state on the next tick.
- **Persistence tables** are namespaced by tab: `http/collections`,
  `http/history`, `http/envs`, `chat/transcripts`, `editor/workspaces`,
  `editor/breakpoints`, `coder/index/chunks` (vector), `coder/index/meta`,
  `notes/items` (vector). The DB tab discovers them via
  `KvStore::tables()` so anything new shows up automatically.
- **Storage trait surface is sync**, even though LanceDB is async-first.
  The Lance backend holds a tokio `Handle` and `block_on`s internally on
  every call — keeps the editor / HTTP / DB call sites untouched at the
  sync/async boundary.
- **LanceDB table names sanitize `/` → `__sep__`** at the backend
  boundary (Lance only allows `[A-Za-z0-9_\-\.]`). `KvStore::tables()`
  reverses the substitution so consumers see the original names.
- **Keep `main.rs` thin** — wire up the terminal, construct the app, run the
  loop. All real logic lives in modules.
- **Async runtime sits on a dedicated thread** (`runtime.rs`). The TUI
  event loop stays sync; LSP / DAP / Lance / ollama / pty / coder work
  runs there. Communicate with sync code via `std::sync::mpsc` and
  `tokio::sync::mpsc`.
- **The event loop polls with a timeout** (`event::poll(Duration::from_millis(100))`)
  so async results (e.g. LSP diagnostics or DAP stopped events arriving on
  a worker thread) get drained and rendered without requiring a keystroke.
  ~10 fps idle redraw.

## LSP integration (Files tab editor)

The editor opens an `LspDoc` per file via `LspManager::open_doc(path, text)`.
Servers are looked up by file extension (`src/lsp/lang.rs`), spawned lazily
per `(language_id, workspace_root)` pair, and reused across files. Workspace
root is detected by walking up from the file looking for language-specific
markers (e.g. `Cargo.toml`, `package.json`, `.git`).

- **Text sync**: full-document `textDocument/didChange` on every keystroke
  that mutates text. Cheap for files under a few MB; revisit if it bites.
- **Diagnostics**: arrive on the runtime thread, are forwarded to the editor
  via a `std::sync::mpsc` channel, and are converted to `edtui::Highlight`
  spans (red/yellow underline). Status line shows `E:N W:N` counts plus the
  diagnostic message under the cursor.
- **Completion**: triggered automatically in insert mode after identifier
  characters / `.` / `:`. The actor clones `ServerSocket` per request and
  spawns a task that awaits the response, sending it back via
  `std::sync::mpsc`. The `Buffer` polls in `refresh_lsp` and renders a
  popup anchored under the cursor (using `EditorState::cursor_screen_position`).
  Accept honours `CompletionItem::text_edit` when present, otherwise replaces
  the identifier prefix immediately before the cursor.
- **Hover**: `K` in normal mode requests `textDocument/hover`. Same actor /
  channel pattern as completion. Renders a bordered popup just above the
  cursor; any keystroke dismisses.
- **Go-to-definition**: `<leader> d` in normal mode (vim's `gd` would fight
  edtui's `gg` motion). Response sets `Buffer::pending_jump`; the
  `EditorTab::render` consumes it via `consume_pending_jumps`, opening or
  focusing the target file and seeking the cursor. Cross-buffer jumps reuse
  `open_or_focus`.
- **Code actions**: `<leader> a` in normal mode. Popup of available actions;
  Up/Down navigate, Enter applies the embedded `WorkspaceEdit`. v1 only
  applies edits targeting the active buffer (cross-file edits are surfaced
  as a status-line skip with the file count). `Command`-only actions and
  `document_changes`-style edits are not yet wired.
- **Signature help**: auto-triggers in insert mode on `(` and `,`. Inline
  popup above the cursor with the active parameter underlined. Dismissed
  by `)`, leaving insert mode, or any non-text-changing keystroke.
- **UTF-16 ↔ char**: `char_col_to_utf16` / `utf16_col_to_char` /
  `lsp_range_to_char_range` round-trip between edtui's char-based cursor
  and the LSP spec's UTF-16 positions. Applied at every boundary —
  request build, completion accept, code-action apply, diagnostic
  highlighting, and the cursor-vs-diagnostic check.
- **Shutdown**: `LspDoc::drop` sends `didClose`. Servers stay alive across
  documents; tokio's `kill_on_drop` cleans them up on app exit.
- **Missing servers**: if the language server binary isn't on `PATH`, the
  child spawn fails silently and the editor still works as a plain
  modal editor — no diagnostics, but no error either.

Currently registered: rust (`rust-analyzer`), typescript/javascript
(`typescript-language-server`), python (`pyright-langserver`), go (`gopls`).
Add new languages in `src/lsp/lang.rs::server_for_ext`.

Known gaps (not yet implemented):
- Code actions: `Command`-only items (need `workspace/executeCommand`),
  and the newer `document_changes` style of `WorkspaceEdit`.
- Go-to-definition cross-file jump: the cursor seeks to (line, char) using
  the LSP-reported `character` field as a char index — for non-BMP source
  the target file's content would need to be loaded to convert UTF-16
  back to chars. ASCII / BMP source is fine.
- No client-side `shutdown`/`exit` handshake at app quit (relies on
  `kill_on_drop`).

## Keybindings (working draft)

Avoid `Ctrl-*` shortcuts — kludge runs inside zellij and Ctrl combos collide
with the multiplexer's keymap.

| Key            | Action                                  |
| -------------- | --------------------------------------- |
| `?`            | Toggle help overlay                     |
| `q`            | Quit (when chat not focused)            |
| `Tab` / `S-Tab`| Cycle tabs (when active tab doesn't capture input) |
| `Alt+Tab` / `Alt+S-Tab` | Cycle tabs — works even when a tab captures input (editor with buffers, modal popups, …) |
| `1`..`9`       | Jump to tab N (when active tab doesn't capture input) |
| `Alt+1`..`Alt+9` | Jump to tab N from anywhere, including from inside an open editor buffer |
| `<leader> N` (editor) | Same — works from editor normal mode (leader = space by default) |
| `:tab N` (editor) | Ex-command tab jump from inside an editor buffer (1-indexed) |
| `:tn` / `:tp` (editor) | Cycle to next / previous top-level tab from inside a buffer |
| `i`            | Focus chat input                        |
| `Esc`          | Defocus chat input → return to tab      |
| `\`            | Collapse / expand chat pane             |
| `!`            | Suspend to `$SHELL` (exit shell to return) |
| `~`            | Toggle the system / process popup overlay |

A persistent hint bar sits between the active tab body and the chat pane,
showing the most useful keys for the current context (browse vs editor vs
chat-focused). The full reference lives in the `?` overlay; press any key
to dismiss. Tabs feed both via `Tab::hints()` and `Tab::help_sections()`.

### User keymaps (`~/.kludge/keymaps.toml`)

Optional file. **Additive only** — every built-in keybinding above keeps
working, the user file just adds extra keys for the same actions. If a
user binding clashes with a built-in, the built-in wins (its arm in
`App::handle_event` runs first, the user map is only consulted on the
default fall-through).

```toml
[global]
"F1"      = "help"
"Alt+1"   = "tab.1"
"Alt+2"   = "tab.2"
"Ctrl+P"  = "tab.1"        # second key for the Files tab
"Ctrl+\\" = "chat.cycle"
```

Supported keys: `A-Z`, `0-9`, `F1`-`F12`, `Enter`/`Tab`/`Esc`/`Space`/
`Backspace`/`Delete`/`Insert`, `Up`/`Down`/`Left`/`Right`,
`Home`/`End`/`PgUp`/`PgDn`, plus any single punctuation char. Modifiers
`Ctrl`/`Alt`/`Shift` are joined with `+` and may appear in any order /
casing. Letter keys are case-insensitive (lower-cased internally so
`Ctrl+P` and `Ctrl+p` mean the same thing).

Supported actions: `help`, `process`, `quit`, `chat.focus`, `chat.cycle`,
`terminal.cycle`, `shell.suspend`, `tab.next`, `tab.prev`, `tab.1`…`tab.9`.
Per-tab keys (vim motions, `:wq`, fold chords, etc.) are intentionally
out of scope for the user keymap layer — they live inside each tab's
own dispatch.

Parse failures are not fatal: bad lines surface as red `keymaps: …`
warnings at the top of the chat transcript on startup; the rest of the
file still loads.

### Chat — `@`-picker for ad-hoc context

While the chat input is empty, `@` opens a one-shot picker for queueing
context onto the next turn. The next keystroke is the action:

| Chord  | Action                                            |
| ------ | ------------------------------------------------- |
| `@p`   | Attach a system / process snapshot (top 10 by CPU + load avg) |
| `@x`   | Clear all queued attachments                      |
| `@@`   | Toggle **sticky mode** — queued attachments survive across turns until `@x`/`!detach` |
| `@?`   | Show picker help in the transcript                |
| `Esc`  | Cancel picker                                     |

The status line above the input shows the queue count and a 📌 marker
when sticky mode is on. Auto-attach of the active tab's `chat_context`
is unaffected (still controlled by `[chat] attach_active_tab`).

### System / process popup (`~`)

A modal overlay available from any tab. CPU% and used-memory% sparklines
across the last 60 samples (1 s tick), the load averages, total/used
memory, and a search-filterable list of processes sorted by CPU. Designed
as a quick-glance tool, not a full process explorer — no per-thread view,
no environment, no tree.

| Key            | Action                                  |
| -------------- | --------------------------------------- |
| `j` / `↓`      | Select next process                     |
| `k` / `↑`      | Select previous                         |
| `/`            | Enter filter mode; type to narrow by name/pid/cmd |
| `Esc` / `Enter`| Exit filter mode (filter persists)      |
| `K`            | Send SIGTERM to the selected process (`y/N` confirm) |
| `g`            | Swap which sparkline gets the highlight color |
| `~` / `Esc`    | Close popup                             |

The sampler runs on the existing tokio runtime via `SysMonitor::spawn` —
it refreshes once per second regardless of whether the popup is open, so
opening the popup is instant. Kill uses `sysinfo`'s `Signal::Term`.

### Files tab

| Key            | Action                                  |
| -------------- | --------------------------------------- |
| `j` / `↓`      | Cursor down                             |
| `k` / `↑`      | Cursor up                               |
| `h` / `←`      | Up to parent directory                  |
| `l` / `→` / `⏎`| Enter directory, or open file in the **kludge Editor tab** |
| `g` / `Home`   | Top of listing                          |
| `G` / `End`    | Bottom of listing                       |
| `.`            | Toggle hidden files                     |
| `R`            | Re-read directory                       |
| `E`            | Alias for `Enter` — open in kludge Editor tab |
| `I`            | Open *inline* preview-edit (yazi-style three-pane edit, in this tab) |
| `e`            | Open highlighted file in `$EDITOR` (your nvim / vim / etc.) |
| `o`            | Open in OS default app (PDF, MS docs, …)|
| `Y`            | Copy highlighted path to system clipboard|
| `f`            | Fuzzy-find files under cwd via `fzf`    |
| `/`            | Fuzzy-grep text under cwd via `fzf`     |
| `y`            | Yank (copy) highlighted entry           |
| `x`            | Cut highlighted entry                   |
| `p`            | Paste yanked / cut entry into cwd       |
| `a`            | Add file (or dir if name ends with `/`) |
| `r`            | Rename highlighted entry                |
| `dd`           | Delete highlighted entry (with confirm) |

### Files tab — editor (vim-modal, via `edtui`)

Pressing `I` on a text file drops the preview pane into a modal
editor (yazi-style three-pane edit, runs inside the Files tab). This
used to be the default Enter behaviour but `Enter` / `l` / `→` now
promote to the kludge Editor tab — most users wanted that as the
primary path. The Editor tab's explorer sidebar auto-retargets to
the opened file's parent directory so navigating sibling files
without leaving the editor works.

While `I`-style inline editing is active the tab "captures input":
global shortcuts (`q`, `i`, `Tab`, `1`..`9`) are all forwarded to
the editor. Use `Alt+N` to escape.

| Key            | Action                                  |
| -------------- | --------------------------------------- |
| vim motions    | `h j k l w b 0 $ gg G` etc. via edtui   |
| `i` / `a` / `o`| Enter insert mode                       |
| `Esc`          | Insert/visual → normal mode             |
| `:w`           | Write file                              |
| `:q`           | Quit editor (refuses if dirty)          |
| `:q!`          | Quit, discard changes                   |
| `:wq` / `:x`   | Write + quit                            |
| `:open`        | Save (if dirty), then hand off to `$EDITOR` and quit |
| `ZZ`           | Write + quit                            |
| `ZQ`           | Quit, discard changes                   |

`$EDITOR` resolution prefers `$VISUAL`, falls back to `$EDITOR`, then `vi`.
The child runs with cwd set to the file's parent directory so editors like
nvim/helix detect the project root from there. While the child runs, the
TUI suspends (alternate screen + raw mode released); on return the file
listing is re-read.

### Editor tab

The Editor tab (3) is the canonical place to work on files. Multi-buffer
with arbitrary recursive splits, vim modes, LSP diagnostics, and a line-
number gutter. Inherits the host terminal's palette — no painted
background — so it blends with whatever theme you're running.

#### Buffers (top bar)

The strip across the top lists every open buffer with its index, file
name, and a `●` dirty marker. The active pane's buffer is highlighted.

| Key                       | Action                                  |
| ------------------------- | --------------------------------------- |
| vim motions               | `h j k l w b 0 $ gg G` etc. via edtui   |
| `i` / `a` / `o`           | Enter insert mode                       |
| `Esc`                     | Insert/visual → normal                  |
| `:w` / `:q` / `:wq` / `:x`| Save / close / save+close               |
| `:open` / `:e!`           | Hand off to `$EDITOR` (saves first)     |
| `ZZ` / `ZQ`               | Save+close / discard+close              |
| `:e <path>`               | Open a file (or focus if already open; creates if missing) |
| `:enew` / `:new`          | Empty unnamed scratch buffer (`:w <path>` to save) |
| `:w <path>`               | Save-as: rename buffer to `<path>` and write |
| `:bn` / `:bp` / `Tab` / `S-Tab` | Cycle the active pane through the buffer list |
| `:b <n>` / `:b <name>`    | Switch active pane to buffer N (or partial path) |
| `:q` / `:bd`              | Close the active **buffer** (the tab); pane stays open showing the next buffer. Last buffer → editor goes empty. |
| `:q!` / `:bd!`            | Force close — discard unsaved changes  |
| `:wq` / `:x`              | Save then close active buffer           |
| `:close` / `:close!`      | Close the active **pane** (the buffer is kept "hidden" in the list — bring it back with `:b N`) |
| `:bdl` / `:bdr` / `:bdo`  | Close all buffers to the left / right / except active |
| Append `!`                | Force form for any of the above (`bdl!`, `bdr!`, `bdo!`) |
| `K` (normal)              | LSP hover at the cursor                 |
| `<leader> d` (normal)     | LSP go-to-definition                    |
| `<leader> a` (normal)     | LSP code-actions popup                  |
| `Up` / `Down` (popup open)| Navigate completion / code-actions popup |
| `Enter` (popup open)      | Accept selected item                    |
| `Esc` (popup open)        | Dismiss popup                           |
| `(` / `,` (insert)        | Auto-trigger LSP signature help         |

#### Modeline

Each pane has a vim/emacs-style modeline at its bottom:

```
[ NORMAL ]  src/app.rs [+]  42:7  ⎇ phase4  E:0 W:1
```

- **Mode badge** colored by mode (NORMAL/INSERT/VISUAL/SEARCH).
- **Path** relative to cwd when possible (so long absolute paths don't blow out the line).
- `[+]` dirty marker, `[RO]` for read-only buffers.
- **Cursor position** (1-based row:col).
- **Git branch** when the file lives under a `.git` repo (walks up looking for `.git/HEAD`; shows `⎇ <branch>` or a 7-char SHA in detached HEAD).
- **LSP** error/warning counts, or `LSP ✓` when clean.

The pane border itself is intentionally subtle (DarkGray for unfocused, LightMagenta for focused) — most of the visual identification work happens in the modeline rather than in a heavy bordered title.

`:help` (or `:h`) pops up the global `?` overlay from inside the editor — useful since the editor captures `?` as the vim search-backward motion.

#### Splits (recursive)

| Key                       | Action                                  |
| ------------------------- | --------------------------------------- |
| `:sp [path]`              | Horizontal split (top / bottom)         |
| `:vsp [path]`             | Vertical split (left / right)           |
| `:only`                   | Close all panes except the active one   |
| `<leader> h/j/k/l`        | Geometric pane focus (leader = `space` by default; configurable) |
| `<leader> Tab` / `<leader> S-Tab` | Depth-first cycle through **panes** (works in maximized too) |
| `<leader> n` / `<leader> p` | Same as above (n / p = next / previous pane) |
| `Shift + ←/→/↑/↓`         | Resize the nearest matching ancestor divider by 5% |
| `<leader> z`              | Toggle maximize the active pane         |
| `<leader> 1..9`           | Jump to top-level kludge tab N. Editor state (open buffers, splits, explorer, workspace) is kept — switching back returns you exactly where you were. |

`<leader>` only intercepts in NORMAL mode and only when followed by a
leader-aware key (`h/j/k/l/z`); single-pane usage of `<space>` motion is
preserved. Configure via:

```toml
[editor]
leader = "space"          # or any single character
line_numbers = "absolute" # "absolute" | "relative" | "off"
```

#### Clipboard

| Key  | Action                                            |
| ---- | ------------------------------------------------- |
| `Y`  | Yank current line to the system clipboard         |
| `P`  | Paste from the system clipboard at the cursor     |

These bypass edtui's internal yank register so the system clipboard
(macOS/Linux/Windows via `arboard`) wins, which lines up with how
non-editor tabs (Files `Y`) already use it.

#### Line numbers

Defaults to absolute. `:set nu` (absolute), `:set rnu` (relative — counts
distance from cursor), `:set nonu` to hide. Width auto-sizes to the file's
line count.

#### File explorer sidebar

`<leader> e` (or `:Lex`) toggles a tree-view sidebar on the left rooted
at the current working directory. `:Lex <path>` roots the tree elsewhere.

| Key                 | Action                                  |
| ------------------- | --------------------------------------- |
| `<leader> e`        | Toggle the explorer (focuses it on open) |
| `<leader> h`        | Focus explorer from the leftmost pane   |
| `<leader> l`        | Leave explorer → focus first pane       |
| `Esc` (in explorer) | Same as `<leader> l`                    |
| `j` / `k`           | Move cursor in the tree                 |
| `l` / `o` / `Enter` | Open file (in active pane), or expand dir |
| `h`                 | Collapse dir, or move to parent         |
| `g` / `G`           | Top / bottom of tree                    |
| `R`                 | Refresh tree from disk                  |
| `.`                 | Toggle hidden files                     |
| `Shift + ←/→`       | Resize sidebar (12..80 columns)         |

The tree expands inline (▸ closed, ▾ open). Multiple directories can be
open at once; collapse with `h` or `Enter` on an open dir.

#### Workspaces (sessions)

A workspace bundles the open buffers + split layout + explorer state +
line-number mode under a name. Persisted in sled (`editor/workspaces`
tree) so they survive across kludge restarts.

| Command              | Action                                   |
| -------------------- | ---------------------------------------- |
| `:wsave <name>`      | Save the current state under `<name>`. Scratch buffers are skipped (only on-disk paths persist). |
| `:wload <name>`      | Restore. Refuses if any current buffer is dirty — save (`:w`) or discard (`:bd!`) first. |
| `:wlist`             | Show all saved workspace names           |
| `:wdel <name>`       | Delete a workspace                       |
| `<leader> w n`       | Cycle to next workspace (sorted by name). Starts from current if loaded, else first. |
| `<leader> w p`       | Cycle to previous workspace              |
| `<leader> w` then `Esc` | Cancel the chord                      |

To open a file: press `E` (capital) on it in the Files tab, or `:e <path>`
from any buffer, or use the explorer sidebar. Files-tab `l`/Enter still
does the in-place preview-edit in the Files tab itself — choose whichever
fits the moment.

### Git tab (v1)

A lazygit-style browser for any repo configured under `[git] repos`. The
header shows the active repo and current branch; three columns stack
Branches + Log on the left, Status in the middle, and a Diff pane on the
right (a colored `DiffView` with vim-style hunk folding — see below).

#### Navigation

| Key            | Action                                  |
| -------------- | --------------------------------------- |
| `r`            | Open the repo dropdown                  |
| `R`            | Refresh status / branches / log         |
| `B` / `S` / `L` / `D` | Focus Branches / Status / Log / Diff |
| `j` / `k`      | Move cursor in the focused pane         |
| `Enter` (Status) | Show diff in the Diff pane (auto-focuses it) |
| `Enter` (Log)  | Run `git show` for the selected commit (auto-focuses Diff) |

#### Diff pane (colored, foldable)

A custom renderer — not the kludge `Buffer` — so each line gets explicit
colors (green `+`, red `-`, cyan `@@`, magenta `diff --git`, dim context,
yellow `commit <sha>` for `git show`). Hunks default to **all folded**:
the pane reads like a table of contents — file headers + `@@` lines +
per-hunk `▸ +N -M` summaries — and the user expands what's interesting.

| Key                     | Action                                |
| ----------------------- | ------------------------------------- |
| `j` / `k` / `↓` / `↑`   | Move cursor (skips folded bodies)     |
| `gg` / `G`              | Top / bottom                          |
| `Home` / `End`          | Top / bottom                          |
| `Ctrl-d` / `Ctrl-u`     | Half-page down / up                   |
| `Ctrl-f` / `Ctrl-b`, `PgDn` / `PgUp` | Full page down / up      |
| `za`                    | Toggle the hunk under the cursor      |
| `zo` / `zc`             | Open / close the hunk under the cursor |
| `zM` / `zR`             | Fold all / unfold all                 |
| `B` / `S` / `L`         | Leave the diff pane (focus Branches/Status/Log) |

#### Staging & commit

| Key            | Action                                  |
| -------------- | --------------------------------------- |
| `s` (Status)   | Stage the file at the cursor (`git add`) |
| `u` (Status)   | Unstage (`git restore --staged`, falls back to `git reset HEAD`) |
| `A` (Status)   | Stage all (`git add -A`)                |
| `U` (Status)   | Unstage all (`git restore --staged .`, falls back to `git reset HEAD`) |
| `d` (Status)   | Discard (`y/N` confirm). Tracked → `git restore`; untracked → `rm`. |
| `c`            | Commit — opens an **inline kludge-editor modal** on `.git/COMMIT_EDITMSG` (vim modes, no shell-out). `:wq` / `ZZ` runs `git commit -F`; `:q!` / `ZQ` aborts. Empty (post-comment-strip) message aborts. |

Status pane uses a two-glyph `XY` column (left = staged / index, right
= unstaged / working tree) backed by `FileStatus.xy`. The title bar
shows live counts (`staged N · unstaged M`) so the user can verify
what `git commit` would pick up at a glance.

#### Branches & remote

| Key            | Action                                  |
| -------------- | --------------------------------------- |
| `Enter` (Branches) | Check out the selected branch. `y/N` confirm if the working tree has uncommitted changes. |
| `P`            | Push (`git push`)                       |
| `p`            | Pull (`git pull --ff-only`)             |

After any successful write op, the tab refreshes status/branches/log so
the UI reflects the new state. Failures land in the footer status line.

#### Pull requests (via `gh`)

`H` opens a modal PR popup that shells out to the `gh` CLI. Two modes
inside the popup: list (`gh pr list`) and detail (`gh pr view`). All
actions live in `tabs/git.rs::handle_pr_key` and the data fetches in
`git/cmd.rs` (`pr_list`, `pr_view`, `pr_review_approve_with_file`,
`pr_comment_with_file`).

| Key (in popup)        | Action                                            |
| --------------------- | ------------------------------------------------- |
| `j` / `k` (list)      | Select PR                                         |
| `R` (list)            | Re-run `gh pr list`                               |
| `n` (list)            | Create a PR — inline editor for Base/Head/title/body, then `gh pr create` |
| `Enter` / `l` (list)  | Detail (`gh pr view`)                             |
| `a` (detail)          | Approve — body via the inline kludge-editor modal, then `gh pr review --approve --body-file` |
| `c` (detail)          | Comment — body via the inline kludge-editor modal, then `gh pr comment --body-file` |
| `o` (detail)          | `gh pr view --web`                                |
| `h` / `Backspace`     | Back to list                                      |
| `q` / `Esc`           | Close                                             |

The **create** template starts with two editable comment lines:

```
# Base: main            ← detected via `git symbolic-ref refs/remotes/origin/HEAD`
# Head: feature/x       ← current branch
#
# … title and body below …
```

Edit `# Base:` to retarget the PR (e.g. to `develop`); edit `# Head:`
to PR from a different branch. `parse_pr_create_meta` extracts them
from the raw text *before* `#`-stripping, so they survive the comment
filter that the title / body go through.

Approve / comment / create all share `start_commit`'s **inline body
modal** flow — write a template under `.git/` (commit message or PR
body), open it in a kludge `Buffer` popup (no shell-out), and on
`EditOutcome::Quit` either run the corresponding command (`git commit
-F`, `gh pr review --approve --body-file`, `gh pr comment --body-file`,
or `gh pr create --title … --body-file … --head … --base …`) or delete
the file and abort. Lines starting with `<` or `#` are stripped (the
templates use HTML-comment / `#`-comment headers so they survive a
markdown editor).

#### Configuration

Configure repos in `~/.kludge/config.toml`:

```toml
[git]
repos = [
  "~/source/rust",          # parent dir — scanned for child repos
  "~/source/rust/myutils",  # repo itself — included directly
  "~/work",                 # any depth (up to 4 levels) of nesting
]
```

Each configured path is treated as **either** a repo itself (if
`<path>/.git` exists, it's included) **or** a container whose subtree
is walked up to 4 levels deep looking for `.git`. We stop descending
into a directory once a `.git` is found there, so `~/source` containing
`~/source/rust/myutils/` works. Hidden dirs and `node_modules`/`target`/
`build` are skipped to keep scans cheap.

When the list is empty (or no `.git` directory is found under any of the
configured paths), the tab renders an explicit error pointing the user
back to the config file. After editing the file, press `r` to rescan
without restarting kludge.

Out of v1 scope: hunk-level staging, interactive rebase, conflict
resolution UI, stash management. `gh` PR list/view/approve/comment
landed in this iteration; richer PR review (per-file comments,
suggestions, threading) is queued for v2.

### DB tab

A read-only browser over the embedded sled DB plus a vector-search
front end for the coder index. Three columns: **Trees** (left, ~22%) ·
**Entries** (middle, ~33%) · **Detail** (right, fill).

Trees are discovered via `db.tree_names()` so anything new shows up on
refresh — no per-tab registration. Names containing `/` indent under
their parent (e.g. `coder/index/chunks` nests under `coder/index/…`),
and each row shows the cached `tree.len()` count. Keys load lazily in
batches of 200; `M` fetches the next batch. Only the value at the
focused key is decoded, so big trees stay snappy.

The Detail column tries JSON first (pretty-printed), and falls back to
a 256-byte hex+ascii preview with a `(binary, N bytes)` header for
non-JSON payloads (e.g. the HNSW bincode blob).

| Key            | Action                                  |
| -------------- | --------------------------------------- |
| `j` / `k` (or `↓` / `↑`) | Move cursor in the focused column |
| `h` / `l` (or `←` / `→`) | Move focus left / right between Trees ↔ Entries ↔ Detail |
| `Tab` / `S-Tab`| Cycle focus through the three panes     |
| `g` / `G`      | Top / bottom of the focused column      |
| `R`            | Re-discover trees from sled and reload current tree |
| `M`            | Browse mode: load next 200 keys. Vector mode: double top-K (capped at 200) and re-run. |
| `/`            | Open inline filter prompt — live substring filter (case-insensitive) on keys; `Esc` cancels, `Enter` confirms (filter persists) |
| `v`            | Open vector-search prompt over the coder index |
| `Enter` (vector mode) | Open the focused chunk's file in the Editor tab (via `TabAction::OpenInEditorTab`) |
| `Esc` (vector mode)   | Close the vector overlay and return to browse |

#### Vector search

`v` overlays a `vector>` prompt in the Entries column. Type a query;
`Enter` runs `Index::search(query, top_k)` on the tokio runtime
(default `top_k = 10`) and switches to a results list ranked by
cosine score. Each hit shows `score · path:start-end`; the Detail
pane shows the chunk's snippet plus its score. `M` doubles K and
re-runs (10 → 20 → 40 …, capped at 200). `Enter` resolves the hit's
relative `path` to absolute via the chunks tree's recorded
`repo_root` and emits `OpenInEditorTab` so the chat shell routes it
to the Editor tab. `Esc` closes the overlay; results that arrive
late from a previous query are dropped (keyed by `(query, top_k)`).

#### Filter prompt

`/` overlays a `filter>` prompt above the list. Filtering is **live**
— each keystroke narrows the visible keys (substring match against
the lossy-utf8 form). `Esc` cancels and clears; `Enter` keeps the
filter in place but closes the prompt. Backspace works as expected.
Filter is per-tree and clears when you switch trees.

#### Chat context

The DB tab contributes a `ChatContext { kind: "db", … }` summary
showing the tree count and the currently-viewed tree. When a Detail
value is loaded, it's attached as `Attachment::Text` so chat queries
about "this entry" have the decoded body in scope.

Out of v1 scope: write operations (no `put`/`delete`), tree-level
exports, schema-aware decoders per tree, multi-key selection.

### Fuzzy search (`f` and `/`)

Both keys use the same `TabAction::FzfSelect` machinery: the app suspends
the TUI, runs `<producer> | fzf` with fzf attached to /dev/tty for its UI,
captures fzf's stdout as the selection, then routes it back to the tab via
`Tab::fzf_selected`. The Files tab parses the selection (path for `f`,
`path:line:col:text` for `/`), then `cd`s to the file's parent and selects
it — the preview pane on the right updates automatically.

External binaries (all assumed on `$PATH`):

- `fzf` — required for both keys
- `fd` (preferred) or `find` — file-name producer for `f`
- `rg` (preferred) or `grep` — text producer for `/`

If `fzf` itself is missing the suspend just no-ops; the app keeps running.

## Adding a new tab

See `.claude/skills/add-tab/SKILL.md` for the step-by-step. Short
form, post-workspace-split:

1. `crates/kludge-tab-<name>/` with a `Cargo.toml` depending on
   `kludge-tab-api` + whichever shared layers you need
   (`kludge-storage`, `kludge-buffer`, `kludge-lsp`, etc.).
2. Implement `Tab` on your struct. Override `role()` if the tab
   fills a `TabRole` slot; default is `Other`.
3. Add the crate as a workspace member (it's already covered by
   `members = ["crates/*"]`), then as a dep on `kludge-core`. For
   core tabs, dep is mandatory; for addons, make it `optional =
   true` and add a `tab-<name>` feature flag.
4. Register the tab in `crates/kludge-core/src/app.rs::App::new`,
   wrapped in `#[cfg(feature = "tab-<name>")]` if it's an addon.

## Coding-agent layer (`!agent`)

A separate layer on top of the chat infrastructure: RAG over the local
repo, decompose-then-iterate workflow, project + user rules, advisory
review. Orchestration lives in kludge; code generation stays delegated
to the configured ACP agents.

- Plan: `docs/CODER.md`
- User guides: `docs/guides/{coder,indexing,rules}.md`
- Status: Phase A (RAG indexing) is shipping. Phases B–F queued.
- Vector store: LanceDB native ANN. `Index` no longer maintains its
  own HNSW — `search()` delegates to `VectorStore::search` (cosine
  distance) on the `coder/index/chunks` table. Chunks are stored as
  vector rows: id (sha256-derived) + embedding (FixedSizeList) +
  payload_json (path / line range / snippet / repo_root /
  indexed_at).

## Storage layer

All persistence flows through two traits in `kludge-storage`:

- **`KvStore`** — byte-level KV API with a `tables()` discovery
  method. Tables are namespaced (`http/collections`, `chat/transcripts`,
  `editor/workspaces`, `editor/breakpoints`, `coder/index/meta`).
- **`VectorStore`** — `ensure_vector_table(name, dim)` + `upsert` /
  `delete` / `search(embedding, k)` / `list` / `count` / `clear`. One
  schema: `(id Utf8, embedding FixedSizeList<Float32, dim>,
  payload_json Utf8)`. v1 keeps the payload as opaque JSON — typed
  columns are a v2 concern.

The live backend is `LanceStore` at `~/.kludge/lance/` (override via
`KLUDGE_LANCE_PATH`). The legacy `SledStore` is kept around purely so
`kludge migrate-sled` can read existing `~/.kludge/db/` and copy each
tree's rows into Lance. No live TUI code touches sled — drop the
crate from `kludge-storage`'s deps once you're confident no users
need the migrator any more.

LanceDB table names use `/` for hierarchy (e.g. `coder/index/chunks`)
but Lance only allows `[A-Za-z0-9_\-\.]` in identifiers. The
`LanceStore` impl sanitizes `/ → __sep__` on every name boundary and
reverses it in `tables()`, so consumers see the original names. If
you ever browse the on-disk `~/.kludge/lance/` directly, that's why
the `.lance` dirs are spelled `coder__sep__index__sep__chunks.lance`.

## DAP integration (Editor tab debugger)

The editor opens a DAP session via `DapManager::start(launch)` and
holds the returned `DapSession` plus an mpsc receiver for adapter
events. Manager + per-session actor + Content-Length framing all
live in `kludge-dap` and mirror the shape of `kludge-lsp`.

- **Adapter discovery**: `kludge-dap::manager::adapter_program` maps
  the user-facing `adapter` string from `[[launch]]` entries to the
  binary spawn invocation. Bundled adapters:
  - `codelldb` → `codelldb --port 0` (Rust / C / C++)
  - `delve` → `dlv dap` (Go)
  - `debugpy` → `python -m debugpy.adapter` (Python)
  - `js-debug` → `js-debug` (JS / TS / Node — assumes a shim)
- **Config**: `~/.kludge/debug.toml`. `[[launch]]` entries with
  `name` / `adapter` / `program` / `args` / `cwd` / `env`, plus a
  nested `[launch.extra]` table whose keys flow through verbatim to
  the DAP launch request's arguments (e.g. codelldb's `sourceMap`,
  debugpy's `stopOnEntry`).
- **Lifecycle**: initialize → launch → wait for `initialized` event
  → flush every persisted breakpoint via `setBreakpoints` → send
  `configurationDone` → program runs. The editor reacts to
  `Stopped` events by capturing `thread_id` for step ops and (when
  the adapter doesn't embed source/line in the event) requesting a
  `stackTrace` to find where to seek the active buffer.
- **Breakpoint persistence**: KV table `editor/breakpoints`, one
  JSON-encoded `Vec<u32>` (1-based line numbers) per file path key.
  Loaded once on `EditorTab::new`; rewritten on every toggle.
- **Known gaps (Phase 5 polish)**: visual gutter dots / execution-line
  marker (edtui owns the line-number area — needs overlay surgery),
  launch-config picker popup when multiple `[[launch]]` entries
  exist, stack / variables / watch sidebar, mid-debug auto-open
  files not in the buffer list, modeline state indicator.

```toml
# ~/.kludge/debug.toml — example
[[launch]]
name    = "kludge-bin"
adapter = "codelldb"
program = "target/debug/kludge"
args    = []
cwd     = "."

[launch.extra]
stopOnEntry = false
sourceLanguages = ["rust"]
```

## Notes tab

Markdown notes persisted as rows in the LanceDB vector table
`notes/items`. Each row's payload_json is `{ title, body_md, tags,
created_at, updated_at }`; on save the editor re-embeds
`title + "\n" + body` via the shared `EmbeddingClient` and upserts.

Editor flow uses an inline `kludge_buffer::Buffer` popup. New /
edit writes a markdown scratchpad to `~/.kludge/notes-work/` so
the buffer has a real path to save against (a scratch buffer
refuses `:wq` today); on `EditOutcome::Quit { force: false }` the
tab reads the file back, parses `# Title` out of the first line,
and upserts. `force: true` discards.

Vector search is bound to `s` in browse mode — `\` was the original
plan but collides with the global chat-toggle since Notes browse
mode doesn't capture input. Modal contexts (filter, editing, delete
confirm) capture every key via `Tab::captures_input`, so global
shortcuts are inert inside them.

## Working agreements for AI contributors

- Prefer small, focused PRs that touch one crate at a time.
- Don't add a dependency without flagging it in the PR description.
- When adding a dep that the LanceDB-via-arrow stack already pulls in
  (anything in the `arrow-*` / `tokio` / `serde` families), check
  the version actually used by lancedb first — mismatched arrow
  versions silently break `Scannable` blanket impls.
- New public functions get a one-line doc comment; private helpers do not need
  comments unless the *why* is non-obvious.
- Tests live next to the code they cover (`#[cfg(test)] mod tests`).
- Cross-tab tests don't belong anywhere — keep tests per-crate and
  small, exercise integration by running the binary.
- Before claiming a UI change works, run the binary (`cargo run`) — type checks
  and unit tests do not catch layout regressions.
- `cargo test --workspace` is the smoke check. `cargo check
  --no-default-features -p kludge-core` covers the slim-build matrix
  (no addon tabs); add that before touching feature gating.

[Ratatui]: https://ratatui.rs
[LanceDB]: https://lancedb.github.io/lancedb/
[yazi]: https://github.com/sxyazi/yazi
[Bruno]: https://github.com/usebruno/bruno
