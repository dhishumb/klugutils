# kludge — user guide

A terminal workbench. One binary, several tools-as-tabs, a persistent chat
pane that can talk to multiple coding agents, and a built-in pty terminal
so you don't have to leave the app.

> **The full prose user guide now lives in [`../README.md`](../README.md)**
> at the repo root — it's longer and more current than this page (covers
> install, the DB tab, LSP completion/hover/go-to-def/code-actions/signature
> help, the directory map captured by `!index`, etc.). This page is a
> shorter index that points at the detailed per-feature guides under
> [`guides/`](guides/).

## Quick start

```sh
kludge init           # interactive first-run wizard (profile + embedder)
cargo run --release
```

The app launches into the **Files** tab with a chat pane along the
bottom. `kludge init` is optional — skipping it just means the
default `ollama` embedder is used and you can edit
`~/.kludge/config.toml` later.

If you're new and want to try the coding-agent loop:

```sh
ollama serve &
ollama pull nomic-embed-text       # embedding model for the index
# uncomment a real ACP agent in ~/.kludge/config.toml (claude / aider / …)
cargo run
# in chat (press i):
!reload
!index            # walks the repo, embeds, persists
!agent <what you want kludge to do>
```

See [`guides/coder.md`](guides/coder.md) for the full walkthrough.

First five keys to learn:

| Key   | Does                                                 |
| ----- | ---------------------------------------------------- |
| `?`   | Searchable keybinding modal (`j`/`k`/`h`/`l` to browse, `/` to search, `q` to close) |
| `F1`  | The same modal from anywhere — `?` is text inside an editor buffer (`<leader> ?` works too) |
| `Tab` | Cycle tabs (Files · HTTP · Editor · Git · DB · Notes) |
| `1`–`9` | Jump straight to tab N                             |
| `i`   | Focus the chat input · `Esc` to leave                |
| `q`   | Quit (when not focused on chat or a modal)           |

`?` is your friend. The help overlay always knows the current bindings,
including any shortcuts a focused widget pulls in.

After your first `!index`, jump to **tab 5 (DB)** to browse what got
persisted — it's a read-only store viewer with inline vector
search (`v`).

## Guides

| Guide                                       | What it covers                                  |
| ------------------------------------------- | ------------------------------------------------ |
| [Files tab](guides/files.md)                | Three-pane explorer, marks, previews, editor    |
| [HTTP tab](guides/http.md)                  | HTTP client (REST + GraphQL + WebSocket), persisted in the store |
| [Notes tab](guides/notes.md)                | Markdown notebook · wiki-links · backlinks · attachments |
| [Git tab](guides/git.md)                    | Status / log / PRs / stashes, the review view, staging |
| [Chat & agents](guides/chat.md)             | Configure agents, route, broadcast, !apply, !tree |
| [Coding-agent loop](guides/coder.md)        | `!agent` decompose → generate → apply → test → review (incl. multi-hop, `!resume`, AST lints, `!plan-deps`) |
| [Repo indexing](guides/indexing.md)         | `!index` / `!search` / `!tree` over the local repo |
| [Rules](guides/rules.md)                    | Project + user `rules.toml` schema (regex + AST lints) |
| [Inline terminal](guides/terminal.md)       | Embedded pty in the chat slot                    |
| [Config file](guides/config.md)             | Every key in `~/.kludge/config.toml` · `kludge init` · session restore namespace |
| [Keybinding cheatsheet](guides/keybindings.md) | All bindings on one page                      |

Editor and DB tabs aren't covered in their own
guide files yet — see the relevant sections in the top-level
[`../README.md`](../README.md).

### Editor decorations

The Editor tab draws spaces as `.`, tabs as `>` (`·` / `→` with
`unicode_whitespace_glyphs = true`, if your terminal draws them one cell
wide), `│` indent guides,
a band on the cursor's row, a dark-red tint on trailing whitespace,
`()[]{}` coloured by nesting depth, and a ruler at column 100. Tune
them under `[editor]` in `~/.kludge/config.toml` (see the
[config guide](guides/config.md#editor)) or toggle them for the
session with `:set list` / `nolist` (`list` restores what you
configured, so `indent_guides = false` stays off), `:set cul` / `nocul`,
`:set cc=80,120` / `cc=`, `:set ts=4`, `:set wrap` / `nowrap`.

The background tints are picked for a **dark terminal**. On a light
theme set `cursor_line`, `trailing_whitespace` and `rulers` off.

### Folding and vim motions

`za` folds the block under the cursor (`zo` / `zc` open / close,
`zR` / `zM` all of them, `zj` / `zk` next / previous fold). A closed
fold is one line with a dim `... N lines`; `j` / `k` step over it, and
a search, `:N`, go-to-definition or debugger stop that lands inside
opens it. Folds come from your language server when it offers them,
otherwise from indentation (and headings, in Markdown) — the modeline
says `fold:lsp`, `fold:indent` or `fold:md`.

Every vim-style box also speaks the everyday vim keys: counts (`5j`,
`3dd`), `f` / `t` finds with `;` / `,`, `d` / `c` / `y` with any motion
or text object (`dw`, `ci"`, `da(`), `.` to repeat, `*` / `#`, `>>` /
`<<`, `r`, `~`, `J` / `gJ`, and `U` to redo. The full table is in the
[keybinding cheatsheet](guides/keybindings.md#vim-motions).

## Where things live on disk

| Path                              | What                                            |
| --------------------------------- | ----------------------------------------------- |
| `~/.kludge/config.toml`           | App config (chat / router / agents / routes / git repos / notes) |
| `~/.kludge/rules.toml`            | Optional user-level coder rules                 |
| `~/.kludge/keymaps.toml`          | Optional additive user keymap overrides         |
| `~/.kludge/debug.toml`            | Optional DAP `[[launch]]` entries               |
| `~/.kludge/kludge.db`             | The store, one SQLite file (config documents, profiles, HTTP collections + history, transcripts, workspaces, coder index, notes + `notes/images` blobs, `coder/runs`) |
| `~/.kludge/dap.log`               | DAP / panic log                                 |
| `~/.kludge/*.example/`            | Annotated reference snippets seeded by `scripts/install.sh` |

All auto-created on first run / first install. Override the
database path with `KLUDGE_DB_PATH=…`. A 3.x `~/.kludge/lance/` (or a
pre-v2 sled `~/.kludge/db/`) with no `kludge.db` is no longer read: the
start stops and names v6.0.1, the last release that converts it
([db.md](guides/db.md#upgrading-from-3x-the-migration-and-its-backup)).

To inspect what's actually in the database, jump to **tab 5 (DB)**
in the running app — it discovers tables automatically and decodes
JSON payloads pretty-printed.

## Global keybindings

These work from any tab when no widget is capturing input.

| Key            | Action                                              |
| -------------- | --------------------------------------------------- |
| `?`            | Searchable keybinding modal                         |
| `F1`           | Same modal — works from input-capturing tabs too    |
| `<leader> ?`   | Same modal — the editor answers this chord too      |
| `q`            | Quit                                                |
| `Tab` / `S-Tab`| Cycle tabs                                          |
| `1`–`9`        | Jump to tab N                                       |
| `<leader> 1`–`9` | Jump to tab N — also from an editor buffer in normal mode (`Esc` out of insert first) |
| `F4`           | Cross-app command palette (App / Tab / Chat entries) — works from anywhere |
| `F3`           | Workspace search (Files · Text · Semantic · Ask) — works from anywhere |
| `i`            | Focus chat input                                    |
| `Esc`          | Leave chat / terminal focus                         |
| `\`            | Cycle chat pane: collapsed → normal → maximized, focusing its input when shown (`<leader> c` in an editor buffer) |
| `` ` ``        | Cycle inline pty terminal: hidden → normal → maximized (state preserved) |
| `!`            | Suspend kludge to `$SHELL`; exit shell to come back |

There are intentionally no `Ctrl-` or `Alt-` shortcuts — kludge runs
inside zellij, which owns Ctrl, and under window managers like AeroSpace,
which own Alt. From-anywhere keys are F-keys (`F1` help, `F3` search,
`F4` palette); the editor's debugger owns `F5` and `F8`–`F11`. vim's
Ctrl keys have bare-key stand-ins in the editors: `U` redoes, and
`PgUp` / `PgDn` page. To leave
an input-capturing tab, press `Esc` (twice from insert mode), then a
digit or `<leader>` + digit.

### The which-key sheet

Press a chord prefix — `<leader>` (Space by default), or one of the
editor's `<leader> w` / `<leader> d` / `<leader> t` groups, or `z` in
an editor buffer (folds and scrolling) — and pause.
After 300 ms a sheet opens over the bottom of the tab listing every key
that means something from there, `key → what it does`, with keys that
open another group spelled `D → +debug`. Walk deeper and the sheet
follows; complete the chord and it closes. `Esc` closes it without
doing anything. Type the chord at your usual speed and you never see
it.

- `[editor] which_key_delay_ms` in `~/.kludge/config.toml` sets the
  pause; `0` opens the sheet immediately.
- The palette word `keys` (`F4`, then type `keys`) pins the sheet
  open until you pick something or press `Esc`. Bindable from
  `~/.kludge/keymaps.toml` as `which_key.pin`. Inside an editor buffer
  it pins the *editor's* leader sheet; press any key that isn't on it
  and the sheet just closes — nothing is replayed.
- It doesn't replace `?`. `?` answers "I know what I want, not where
  it is"; the sheet answers "I know the noun, not the letter."

## Reporting issues

Open one at <https://github.com/dhishumb/kludge/issues>.
