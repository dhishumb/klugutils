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
| `~`            | Toggle the system / process popup overlay |

A persistent hint bar sits between the active tab body and the chat pane,
showing the most useful keys for the current context (browse vs editor vs
chat-focused). The full reference lives in the `?` overlay; press any key
to dismiss. Tabs feed both via `Tab::hints()` and `Tab::help_sections()`.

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
| `l` / `→` / `⏎`| Enter directory, or open file in editor |
| `g` / `Home`   | Top of listing                          |
| `G` / `End`    | Bottom of listing                       |
| `.`            | Toggle hidden files                     |
| `R`            | Re-read directory                       |
| `e`            | Open highlighted file in `$EDITOR`      |
| `E`            | Promote highlighted file into the Editor tab |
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
right (a read-only `editor::Buffer`, so vim motions work for navigation).

#### Navigation

| Key            | Action                                  |
| -------------- | --------------------------------------- |
| `r`            | Open the repo dropdown                  |
| `R`            | Refresh status / branches / log         |
| `B` / `S` / `L` / `D` | Focus Branches / Status / Log / Diff |
| `j` / `k`      | Move cursor in the focused pane         |
| `Enter` (Status) | Show diff in the Diff pane           |
| `Enter` (Log)  | Run `git show` for the selected commit  |

#### Staging & commit

| Key            | Action                                  |
| -------------- | --------------------------------------- |
| `s` (Status)   | Stage the file at the cursor (`git add`) |
| `u` (Status)   | Unstage (`git restore --staged`, falls back to `git reset HEAD`) |
| `d` (Status)   | Discard (`y/N` confirm). Tracked → `git restore`; untracked → `rm`. |
| `c`            | Commit — kludge writes `.git/COMMIT_EDITMSG` with a status template, suspends to `$EDITOR` for the message, then runs `git commit -F` on save. Empty (post-comment-strip) message aborts. |

#### Branches & remote

| Key            | Action                                  |
| -------------- | --------------------------------------- |
| `Enter` (Branches) | Check out the selected branch. `y/N` confirm if the working tree has uncommitted changes. |
| `P`            | Push (`git push`)                       |
| `p`            | Pull (`git pull --ff-only`)             |

After any successful write op, the tab refreshes status/branches/log so
the UI reflects the new state. Failures land in the footer status line.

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
resolution UI, stash management, `gh` PRs/issues — queued for v2.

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
