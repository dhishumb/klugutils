# kludge-tab-editor — Editor tab

The canonical place to work on files. Multi-buffer with arbitrary
recursive splits, vim modes, LSP diagnostics, DAP breakpoints, and a
line-number gutter. Inherits the host terminal's palette — no
painted background — so it blends with whatever theme you're
running.

## Buffers (top bar)

The strip across the top lists every open buffer with its index,
file name, and a `●` dirty marker. The active pane's buffer is
highlighted.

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
| `:q` / `:bd`              | Close the active **buffer** (pane stays open showing the next buffer). Last buffer → editor goes empty. |
| `:q!` / `:bd!`            | Force close — discard unsaved changes  |
| `:wq` / `:x`              | Save then close active buffer           |
| `:close` / `:close!`      | Close the active **pane** (buffer kept "hidden" — `:b N` brings it back) |
| `:bdl` / `:bdr` / `:bdo`  | Close all buffers to the left / right / except active |
| Append `!`                | Force form for any of the above (`bdl!`, `bdr!`, `bdo!`) |
| `K` (normal)              | LSP hover at the cursor                 |
| `<leader> d` (normal)     | LSP go-to-definition                    |
| `<leader> a` (normal)     | LSP code-actions popup                  |
| `<leader> i` (normal)     | Focus the chat input (since `i` is captured as insert mode) |
| `Up` / `Down` (popup open)| Navigate completion / code-actions popup |
| `Enter` (popup open)      | Accept selected item                    |
| `Esc` (popup open)        | Dismiss popup                           |
| `(` / `,` (insert)        | Auto-trigger LSP signature help         |

## Modeline

Each pane has a vim/emacs-style modeline at its bottom:

```
[ NORMAL ]  src/app.rs [+]  42:7  ⎇ phase4  E:0 W:1
```

- **Mode badge** colored by mode (NORMAL/INSERT/VISUAL/SEARCH).
- **Path** relative to cwd when possible (so long absolute paths
  don't blow out the line).
- `[+]` dirty marker, `[RO]` for read-only buffers.
- **Cursor position** (1-based row:col).
- **Git branch** when the file lives under a `.git` repo (walks up
  looking for `.git/HEAD`; shows `⎇ <branch>` or a 7-char SHA in
  detached HEAD).
- **LSP** error/warning counts, or `LSP ✓` when clean.

The pane border itself is intentionally subtle (DarkGray for
unfocused, LightMagenta for focused) — most of the visual
identification work happens in the modeline rather than in a heavy
bordered title.

`:help` (or `:h`) pops up the global `?` overlay from inside the
editor — useful since the editor captures `?` as the vim
search-backward motion.

## Splits (recursive)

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

`<leader>` only intercepts in NORMAL mode and only when followed by
a leader-aware key (`h/j/k/l/z`); single-pane usage of `<space>`
motion is preserved. Configure via:

```toml
[editor]
leader = "space"          # or any single character
line_numbers = "absolute" # "absolute" | "relative" | "off"
```

## Clipboard

| Key  | Action                                            |
| ---- | ------------------------------------------------- |
| `Y`  | Yank current line to the system clipboard         |
| `P`  | Paste from the system clipboard at the cursor     |

These bypass edtui's internal yank register so the system clipboard
(macOS/Linux/Windows via `arboard`) wins, which lines up with how
non-editor tabs (Files `Y`) already use it.

## Line numbers

Defaults to absolute. `:set nu` (absolute), `:set rnu` (relative —
counts distance from cursor), `:set nonu` to hide. Width auto-sizes
to the file's line count.

## Decorations

VS Code's reading aids, all inheriting the terminal palette. Built from
`[editor]` at construction (see
[`kludge-config`](../kludge-config/CLAUDE.md)) into a single
`RenderOpts` that's handed to `Buffer::render_with_opts` per pane —
**only** the Editor tab passes it, so the Git commit box, the PR body
editor and the Notes editor keep the plain look.

- Spaces `·`, tabs `→ `, in VS Code's `renderWhitespace` modes.
- `│` indent guides in leading whitespace; a blank line inside a block
  carries the deeper neighbour's guides; the cursor's own block is
  brighter.
- The cursor's row is banded across the full pane width (focused panes
  only).
- Trailing whitespace gets a dark-red tint — except on the cursor row
  while in INSERT.
- `()[]{}` are coloured by nesting depth (yellow → magenta → cyan);
  an unmatched closer is red; the pair under the cursor is bold +
  underlined. Brackets inside strings, char literals, line comments and
  block comments are skipped, per language and carried across lines —
  see `crates/kludge-buffer/CLAUDE.md`.
- Ruler columns are tinted (default `[]` — off; set `rulers` or `:set cc=N`).

### `:set`

| Argument                     | Effect                                            |
| ---------------------------- | ------------------------------------------------- |
| `list` / `nolist`            | Glyphs off, or back to what `[editor]` configured — **both** `render_whitespace` and `indent_guides`. With `indent_guides = false`, `list` leaves the guides off; `ig` is how you turn them on. |
| `ws=<mode>` (`renderwhitespace=`) | `none`/`boundary`/`trailing`/`selection`/`all`, and this becomes what `list` restores |
| `cul` / `nocul`              | Cursor-line band (`cursorline`)                   |
| `ig` / `noig`                | Indent guides (`indentguides`)                    |
| `tws` / `notws`              | Trailing-whitespace tint (`trailingwhitespace`)   |
| `bp` / `nobp`                | Bracket-pair colours (`bracketpairs`)             |
| `cc=80,120` / `cc=`          | Ruler columns / clear them (`colorcolumn=`)       |
| `ts=N`                       | Tab width, 1..16 (`tabstop=`)                     |
| `wrap` / `nowrap`            | Wrap long lines / scroll horizontally             |

Unknown arguments report `:set <arg> unknown`; a recognised option with
a bad value reports its own error and leaves the options untouched.
`apply_decoration_set` is the pure state machine behind this and is
what the tests drive.

## File explorer sidebar

`<leader> e` (or `:Lex`) toggles a tree-view sidebar on the left
rooted at the current working directory. `:Lex <path>` roots the
tree elsewhere.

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

The tree expands inline (▸ closed, ▾ open). Multiple directories
can be open at once; collapse with `h` or `Enter` on an open dir.

## Workspaces (sessions)

A workspace bundles the open buffers + split layout + explorer
state + line-number mode under a name. Persisted in
`editor/workspaces` so they survive across kludge restarts.

**Shared across sessions.** The KV table is server-wide, so a workspace
saved in one terminal is loadable in another — that's the point of the
daemon. Two things make it work:

- The auto-workspace is re-persisted whenever the buffer list changes
  (`workspace_dirty` → `flush_auto_workspace` in `render`), not just on
  project switch and quit. A stale blob would mean another terminal
  opens the wrong file set.
- Buffer *text* is shared per path (see
  [`kludge-buffer`](../kludge-buffer/CLAUDE.md)), so switching to a
  workspace another terminal is editing shows its **unsaved** work, not
  the stale disk copy. Cursors stay per-view.

`:e` adopts the file's project root when none is set yet, so a session
that only ever uses `:e` still forms an auto-workspace other terminals
can find. When a root is already established `:e` keeps vim semantics
and just opens the file into the current workspace.

| Command              | Action                                   |
| -------------------- | ---------------------------------------- |
| `:wsave <name>`      | Save the current state under `<name>`. Scratch buffers are skipped (only on-disk paths persist). |
| `:wload <name>`      | Restore. Unsaved buffers are kept in the shared document store rather than blocking the switch — re-open the path to get back to them. |
| `:wlist`             | Show all saved workspace names           |
| `:wdel <name>`       | Delete a workspace                       |
| `<leader> w n`       | Cycle to next workspace (sorted by name). Starts from current if loaded, else first. |
| `<leader> w p`       | Cycle to previous workspace              |
| `<leader> w` then `Esc` | Cancel the chord                      |

To open a file: press `E` (capital) on it in the Files tab, or
`:e <path>` from any buffer, or use the explorer sidebar. Files-tab
`l`/Enter still does the in-place preview-edit in the Files tab
itself — choose whichever fits the moment.

## Project search (`:grep`)

`:grep <pattern>` walks the project root and opens an overlay with
every hit. Search root is the current auto-workspace root (or, if
none yet, the active buffer's project root, falling back to cwd).

| Key                 | Action                                   |
| ------------------- | ---------------------------------------- |
| `:grep <pattern>`   | Start a search; pattern is a regex       |
| `j` / `k` · Down/Up | Move cursor in results                   |
| `g` / `G`           | Top / bottom                              |
| `PgUp` / `PgDn`     | Jump 10 rows                              |
| `Enter`             | Open the hit, jump cursor to (line, col) |
| `Esc` / `q`         | Close the overlay (cancels in-flight search) |

Backend is hybrid: `rg` (ripgrep) is preferred when it's on `$PATH`
— honors `.gitignore`, fast, parses well. When missing, the
in-process fallback uses the `ignore` crate to walk the tree and
`regex` to scan each file. The overlay header shows which backend
ran (`rg` or `in-proc`). The fallback is gitignore-aware too but
single-threaded; either way results stream into the overlay as
they're found and are capped at 500 hits.

Pattern is passed through unchanged, so rg-flavored regexes
(`--regexp` default) and Rust-`regex`-flavored regexes are both
fine for the common cases (literal text, character classes,
`a|b`). Backslashes inside a `:`-prompt may need doubling depending
on shell-level quoting.

## Debugger

LSP-integration details live in
[`crates/kludge-lsp/CLAUDE.md`](../kludge-lsp/CLAUDE.md). DAP
session lifecycle / launch config / vscode-js-debug parent-child
flow live in [`crates/kludge-dap/CLAUDE.md`](../kludge-dap/CLAUDE.md).

Editor-side debug bindings (`<leader> D <action>` chord, F-keys,
breakpoint toggle, etc.) live in this tab's source; check
`lib.rs::handle_leader_key` and `handle_leader_d_key`.
