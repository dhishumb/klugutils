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
  a [sled] database.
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
| Embedded KV store    | `sled` 0.34                 | HTTP collections / envs / chat transcripts / coder index |
| HTTP                 | `reqwest` 0.12 (rustls)     | HTTP client tab + ollama embedding calls |
| Async runtime        | `tokio` 1                   | Worker thread for HTTP / LSP / pty / coder loop |
| Serialization        | `serde` + `serde_json`      | Request/response models, sled values    |
| TOML config          | `toml` 0.8                  | `~/.kludge/config.toml`, `rules.toml`   |
| Multi-line input     | `tui-textarea` (planned)    | Chat bar + request body editor          |
| Syntax highlighting  | `syntect` 5                 | Files-tab text preview                  |
| Inline images        | `ratatui-image` 10 + `image`| Files-tab image preview (chafa off)     |
| SVG rasterization    | `resvg` 0.47                | Files-tab SVG preview                   |
| Modal text editor    | `edtui` 0.11                | Files-tab in-place file editor (vim)    |
| LSP client           | `async-lsp` 0.2 + `lsp-types` 0.95 + `tower` 0.5 + `tokio-util` | Editor LSP integration + tokio↔futures bridge |
| Inline pty terminal  | `portable-pty` 0.9 + `vt100` 0.16 + `tui-term` 0.3 | Backtick-toggle terminal in chat slot |
| Diff rendering       | `similar` 2                 | `!apply` step previews                  |
| Clipboard            | `arboard` 3                 | Files-tab `Y` copy-path                  |
| Repo walker          | `ignore` 0.4                | gitignore-aware walk for `!index`       |
| Embedded vector index| `instant-distance` 0.6 (HNSW) + `sha2` | Coder layer RAG; `bincode` 1 for the persisted blob |
| Lint-rule engine     | `regex` 1 + `globset` 0.4   | `[[lints]]` deny / require regexes      |

Add dependencies only when a tab actually needs them — keep the binary lean.

## Layout

```
+---------------------------------------------------+
| [1 Files] [2 HTTP] [+]                            |  tab bar
+---------------------------------------------------+
|                                                   |
|             active tab body                       |
|                                                   |
+---------------------------------------------------+
| > chat input                                      |  chat agent
| assistant: ...                                    |  (collapsible)
+---------------------------------------------------+
```

See `docs/ARCHITECTURE.md` for the module diagram and data flow.

## Code conventions

- **One module per tab** under `src/tabs/<name>/`. Each tab owns its state,
  rendering, and key handling.
- **`Tab` trait** (in `src/tabs/mod.rs`) defines the surface every tab exposes
  to the app shell: `name()`, `render()`, `handle_event()`, optional
  `handle_chat_command()`.
- **Chat agent lives in `src/chat/`** and is a sibling of the tabs, not a tab
  itself. It can dispatch typed commands to the currently-focused tab.
- **No blocking work in the render loop.** HTTP requests, large file reads,
  and LLM calls run on worker tasks; results come back through a channel and
  are merged into state on the next tick.
- **Persistence trees in sled** are namespaced by tab: `http/collections`,
  `http/history`, `http/envs`, etc.
- **Keep `main.rs` thin** — wire up the terminal, construct the app, run the
  loop. All real logic lives in modules.
- **Async runtime sits on a dedicated thread** (`src/runtime.rs`). The TUI
  event loop stays sync; LSP and other long-running async work runs there.
  Communicate with sync code via `std::sync::mpsc` and `tokio::sync::mpsc`.
- **The event loop polls with a timeout** (`event::poll(Duration::from_millis(100))`)
  so async results (e.g. LSP diagnostics arriving on a worker thread) get
  drained and rendered without requiring a keystroke. ~10 fps idle redraw.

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
- **Shutdown**: `LspDoc::drop` sends `didClose`. Servers stay alive across
  documents; tokio's `kill_on_drop` cleans them up on app exit.
- **Missing servers**: if the language server binary isn't on `PATH`, the
  child spawn fails silently and the editor still works as a plain
  modal editor — no diagnostics, but no error either.

Currently registered: rust (`rust-analyzer`), typescript/javascript
(`typescript-language-server`), python (`pyright-langserver`), go (`gopls`).
Add new languages in `src/lsp/lang.rs::server_for_ext`.

Known gaps (not yet implemented):
- Completion popup
- Hover, go-to-definition, code actions
- LSP positions assume UTF-8 == UTF-16 code units; non-BMP characters will
  produce incorrect ranges. Fine for ASCII source, fix when it bites.
- No client-side `shutdown`/`exit` handshake at app quit (relies on
  `kill_on_drop`).

## Keybindings (working draft)

Avoid `Ctrl-*` shortcuts — kludge runs inside zellij and Ctrl combos collide
with the multiplexer's keymap.

| Key            | Action                                  |
| -------------- | --------------------------------------- |
| `?`            | Toggle help overlay                     |
| `q`            | Quit (when chat not focused)            |
| `Tab` / `S-Tab`| Cycle tabs                              |
| `1`..`9`       | Jump to tab N (when chat not focused)   |
| `i`            | Focus chat input                        |
| `Esc`          | Defocus chat input → return to tab      |
| `\`            | Collapse / expand chat pane             |
| `!`            | Suspend to `$SHELL` (exit shell to return) |

A persistent hint bar sits between the active tab body and the chat pane,
showing the most useful keys for the current context (browse vs editor vs
chat-focused). The full reference lives in the `?` overlay; press any key
to dismiss. Tabs feed both via `Tab::hints()` and `Tab::help_sections()`.

### Files tab

| Key            | Action                                  |
| -------------- | --------------------------------------- |
| `j` / `↓`      | Cursor down                             |
| `k` / `↑`      | Cursor up                               |
| `h` / `←`      | Up to parent directory                  |
| `l` / `→` / `⏎`| Enter directory, or open file in editor |
| `g` / `Home`   | Top of listing                          |
| `G` / `End`    | Bottom of listing                       |
| `.`            | Toggle hidden files                     |
| `R`            | Re-read directory                       |
| `e`            | Open highlighted file in `$EDITOR`      |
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

Opening a text file (`l` / `→` / `Enter`) drops the preview pane into a
modal editor. While editing, the tab "captures input": global shortcuts
(`q`, `i`, `Tab`, `1`..`9`) are all forwarded to the editor.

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

See `.claude/skills/add-tab/SKILL.md` for the step-by-step.

## Coding-agent layer (`!agent`)

A separate layer on top of the chat infrastructure: RAG over the local
repo, decompose-then-iterate workflow, project + user rules, advisory
review. Orchestration lives in kludge; code generation stays delegated
to the configured ACP agents.

- Plan: `docs/CODER.md`
- User guides: `docs/guides/{coder,indexing,rules}.md`
- Status: Phase A (RAG indexing) is shipping. Phases B–F queued.
- Vector store: `instant-distance` (embedded HNSW) for v1; LanceDB
  swap when the upstream `lance` crate builds clean again. The
  `Index` API is opaque so the swap is internal.

## Working agreements for AI contributors

- Prefer small, focused PRs that touch one tab at a time.
- Don't add a dependency without flagging it in the PR description.
- New public functions get a one-line doc comment; private helpers do not need
  comments unless the *why* is non-obvious.
- Tests live next to the code they cover (`#[cfg(test)] mod tests`).
- Before claiming a UI change works, run the binary (`cargo run`) — type checks
  and unit tests do not catch layout regressions.

[Ratatui]: https://ratatui.rs
[sled]: https://github.com/spacejam/sled
[yazi]: https://github.com/sxyazi/yazi
[Bruno]: https://github.com/usebruno/bruno
