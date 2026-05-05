# kludge

A terminal UI workbench of slightly-hacked-together tools. Tabs across
the top hold independent utilities; a persistent chat agent at the bottom
can drive any tab.

Built with [Ratatui]. The name is on purpose.

## Status

Early but functional. The Files tab has yazi-style browse + preview
(text with syntax highlighting, images, SVG), a vim-modal in-place editor
backed by [edtui], LSP integration for diagnostics ([async-lsp]), fzf-driven
file/text search, and copy/cut/paste/rename/delete. The HTTP tab is still
a UI scaffold.

## Planned tabs

- **Files** — file explorer with preview, in-place editor, and basic file ops.
- **HTTP** — Bruno-style HTTP client. Collections, history, and environments
  persisted in an embedded [sled] database.
- More to come.

The chat pane sits below all tabs and can answer questions or dispatch
typed commands to the focused tab (e.g. *"GET this URL"*, *"open the parent
directory"*).

## Run

```sh
cargo run
```

Recommended external tools (auto-detected, optional):

- `fzf` — fuzzy file/grep search keys (`f` and `/`)
- `fd` / `rg` — faster than the `find` / `grep` fallbacks
- `rust-analyzer`, `gopls`, `pyright-langserver`, `typescript-language-server`
  — LSP diagnostics in the editor

Press `?` inside the app for a full keybind reference.

## Repo guide

| Path                       | What lives here                                  |
| -------------------------- | ------------------------------------------------ |
| `src/`                     | App source. Tabs under `src/tabs/<name>/`.       |
| `CLAUDE.md`                | Project guidance for AI contributors.            |
| `docs/ARCHITECTURE.md`     | Module diagram, data flow, persistence layout.   |
| `.claude/agents/`          | Specialist agents (Ratatui, sled).               |
| `.claude/skills/add-tab/`  | Step-by-step for adding a new tab.               |

## License

Copyright (c) Vikram Gupta <dhishumb@users.noreply.github.com>

This project is licensed under the MIT license ([LICENSE] or
<http://opensource.org/licenses/MIT>).

[Ratatui]: https://ratatui.rs
[sled]: https://github.com/spacejam/sled
[edtui]: https://github.com/preiter93/edtui
[async-lsp]: https://github.com/oxalica/async-lsp
[LICENSE]: ./LICENSE
