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
cargo run --release
```

The app launches into the **Files** tab with a chat pane along the bottom.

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
| `?`   | Toggle the help overlay (lists every keybinding)     |
| `Tab` | Cycle between top-level tabs (Files · HTTP · Editor · Git · DB) |
| `1`–`9` | Jump straight to tab N                             |
| `i`   | Focus the chat input · `Esc` to leave                |
| `q`   | Quit (when not focused on chat or a modal)          |

`?` is your friend. The help overlay always knows the current bindings,
including any shortcuts a focused widget pulls in.

After your first `!index`, jump to **tab 5 (DB)** to browse what got
persisted — it's a read-only sled viewer with inline vector search
(`v`).

## Guides

| Guide                                       | What it covers                                  |
| ------------------------------------------- | ------------------------------------------------ |
| [Files tab](guides/files.md)                | Three-pane explorer, marks, previews, editor    |
| [HTTP tab](guides/http.md)                  | HTTP client with sled persistence                |
| [Chat & agents](guides/chat.md)             | Configure agents, route, broadcast, !apply, !tree |
| [Coding-agent loop](guides/coder.md)        | `!agent` decompose → generate → apply → test → review |
| [Repo indexing](guides/indexing.md)         | `!index` / `!search` / `!tree` over the local repo |
| [Rules](guides/rules.md)                    | Project + user `rules.toml` schema              |
| [Inline terminal](guides/terminal.md)       | Embedded pty in the chat slot                    |
| [Config file](guides/config.md)             | Every key in `~/.kludge/config.toml`             |
| [Keybinding cheatsheet](guides/keybindings.md) | All bindings on one page                       |

Editor and DB tabs aren't covered in their own guide files yet — see the
relevant sections in the top-level [`../README.md`](../README.md).

## Where things live on disk

| Path                              | What                                            |
| --------------------------------- | ----------------------------------------------- |
| `~/.kludge/config.toml`           | App config (chat / router / agents / routes)    |
| `~/.kludge/rules.toml`            | Optional user-level coder rules                 |
| `~/.kludge/db/`                   | Sled database (HTTP, transcripts, workspaces, coder index) |
| `~/.kludge/*.example/`            | Annotated reference snippets seeded by `scripts/install.sh` |

All auto-created on first run / first install. Override the database path
with `KLUDGE_DB_PATH=…` and the config path with `KLUDGE_CONFIG_PATH=…`.

To inspect what's actually in the sled DB, jump to **tab 5 (DB)** in the
running app — it discovers trees automatically and decodes JSON-shaped
values pretty-printed.

## Global keybindings

These work from any tab when no widget is capturing input.

| Key            | Action                                              |
| -------------- | --------------------------------------------------- |
| `?`            | Toggle help overlay                                 |
| `q`            | Quit                                                |
| `Tab` / `S-Tab`| Cycle tabs                                          |
| `1`–`9`        | Jump to tab N                                       |
| `i`            | Focus chat input                                    |
| `Esc`          | Leave chat / terminal focus                         |
| `\`            | Cycle chat pane: collapsed → normal → maximized     |
| `` ` ``        | Cycle inline pty terminal: hidden → normal → maximized (state preserved) |
| `!`            | Suspend kludge to `$SHELL`; exit shell to come back |

There are intentionally no `Ctrl-` shortcuts — kludge runs inside zellij
and Ctrl combos collide with the multiplexer.

## Reporting issues

Open one at <https://github.com/dhishumb/kludge/issues>.
