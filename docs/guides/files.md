# Files tab

A yazi-style three-pane file explorer: parent directory · current
directory · preview of whatever the cursor is on. The middle pane is the
focused one.

## Layout

```
┌─────────────┬─────────────┬──────────────────────────────┐
│ ../         │ ./          │ preview                      │
│             │             │                              │
│  src/       │  Cargo.toml │  [package]                   │
│  docs/      │ ▸README.md  │  name = "kludge"            │
│ ▸kludge/   │  src/       │  version = "0.1.0"           │
└─────────────┴─────────────┴──────────────────────────────┘
   parent       current       preview of selection
```

## Browsing

| Key           | Action                                                |
| ------------- | ----------------------------------------------------- |
| `j` / `↓`     | Cursor down                                           |
| `k` / `↑`     | Cursor up                                             |
| `h` / `←`     | Up to parent directory                                |
| `l` / `→` / `⏎` | Enter directory · open file in internal editor      |
| `g` / `Home`  | Top of listing                                        |
| `G` / `End`   | Bottom of listing                                     |
| `.`           | Toggle hidden files                                   |
| `R`           | Refresh listing                                       |

## Multi-select

Press `m` to toggle a mark on the cursor entry (it was `Space`, which
is the leader in every tab now). Marked entries get a `*` sigil and can
be passed in bulk to yank/cut. The cursor advances on mark so you can
mark a run by hammering `m`; `M` marks every entry in the directory
(again: unmarks them).

| Key      | Action                                          |
| -------- | ----------------------------------------------- |
| `m`      | Toggle mark on entry · advances cursor          |
| `M`      | Mark every entry here; again unmarks them       |
| `u`      | Clear all marks                                 |

## Yank / cut / paste

| Key  | Action                                                          |
| ---- | --------------------------------------------------------------- |
| `y`  | Yank (copy) marked entries — or just the cursor entry           |
| `x`  | Cut marked entries — or the cursor entry                        |
| `p`  | Paste clipboard into the current directory                      |

Paste lands new copies under unique names if a collision exists
(`foo.txt`, `foo (1).txt`, …).

## Create / rename / delete

| Key   | Action                                                          |
| ----- | --------------------------------------------------------------- |
| `a`   | Create new file (or directory if name ends with `/`)            |
| `r`   | Rename the cursor entry                                         |
| `dd`  | Delete the cursor entry (with `y/n` confirm)                    |

Each opens a footer prompt — `Esc` cancels, `Enter` submits.

## Open files

| Key   | Action                                                          |
| ----- | --------------------------------------------------------------- |
| `l` / `→` / `⏎` | Open text files in kludge's internal modal editor       |
| `e`   | Open the cursor file in `$EDITOR` (kludge suspends to it)       |
| `o`   | Open in OS default app — macOS `open`, Linux `xdg-open`         |
| `O`   | A markdown file: open it in `[ui] markdown_viewer` (default `mdx`); not on `PATH` or empty, the OS opener. The status line says what was launched (`mdx not found: opened with open` on the fallback) |
| `Y`   | Copy the cursor entry's full path to the system clipboard       |

`o` is what you use for PDFs, MS docs, images you want a real viewer for,
etc. The pane shows a placeholder card for those types because they
can't sensibly be rendered in a terminal.

`$EDITOR` resolution prefers `$VISUAL`, then `$EDITOR`, then `vi`. While
the child runs, kludge releases the alternate-screen / raw-mode and
restores them on return.

## Fuzzy navigation (`fzf`)

| Key | Action                                                            |
| --- | ----------------------------------------------------------------- |
| `f` | Fuzzy-find files under cwd via `fzf`                              |
| `/` | Fuzzy-grep text under cwd via `fzf` (uses `rg` if available)      |

Both keys suspend the TUI, hand control to fzf, capture the selection,
and route the cursor to the picked file — no manual navigation needed.

External binaries used (must be on `$PATH`): `fzf`, `fd` (or `find`),
`rg` (or `grep`). Missing `fzf` makes the keys no-op.

## Internal modal editor

Open a text file with `l` / `→` / `Enter` and the preview pane becomes a
vim-style editor (powered by [edtui]). While the editor is active,
global shortcuts (`q`, `i`, `Tab`, `1`–`9`) get forwarded to the editor.

| Key                  | Action                                                |
| -------------------- | ----------------------------------------------------- |
| vim motions          | `h j k l w b e 0 $ gg G`, counts, `d`/`c`/`y` + motion, text objects, `.` — see [keybindings](keybindings.md#vim-motions) |
| `i` / `a` / `o`      | Insert mode                                           |
| `Esc`                | Insert/visual → normal mode                           |
| `:w`                 | Write file                                            |
| `:q`                 | Quit (refuses if dirty)                               |
| `:q!`                | Quit, discard changes                                 |
| `:wq` / `:x`         | Write + quit                                          |
| `:open`              | Save (if dirty), hand off to `$EDITOR`, then quit     |
| `ZZ`                 | Write + quit                                          |
| `ZQ`                 | Quit, discard changes                                 |

### LSP

The editor opens an LSP doc per file when there's a server registered
for the extension. Out of the box: rust (`rust-analyzer`), typescript /
javascript (`typescript-language-server`), python (`pyright-langserver`),
go (`gopls`). Diagnostics highlight as red / yellow underlines; the
status line shows `E:N W:N` and the message under the cursor.

If the server binary isn't on `$PATH` the spawn fails silently and the
editor still works as a plain modal editor.

## Preview

| Type                           | What you see                                |
| ------------------------------ | ------------------------------------------- |
| Text                           | Syntect-highlighted contents (truncated)    |
| Markdown (`.md`, `.markdown`, `README`) | Rendered: headings, wrapped paragraphs, lists and `[x]` boxes, quotes, highlighted code blocks, tables, links as `text (url)`; `r` in the focused preview shows the raw text |
| Directory                      | Listing of the directory                    |
| Image (`png/jpg/jpeg/gif/webp/bmp`) | Inline render via `ratatui-image`           |
| SVG                            | Rasterised via `resvg` then rendered inline |
| PDF / MS Office / OpenDocument / iWork / RTF | `[<kind>]` placeholder · press `o` to open |
| Binary                         | `[binary · N bytes]` placeholder            |

The text preview is a read-only vim viewer: `]` focuses it (motions,
`v` / `V` + `y`, `/` `?`), `[` / `Esc` goes back. A markdown file's
preview is the rendered text, re-wrapped to the pane - `V j y` copies
rendered rows; `r` flips to the raw markdown and back.

Inline images need a terminal that speaks an inline-graphics protocol
(Kitty, Ghostty, WezTerm, iTerm2). zellij and tmux often block these
protocols — kludge will show a fallback message in that case.

## Help modal

Press `?` for the keybinding reference. It opens on **Here:
browse** (or `inline edit`, `name prompt`, `delete?`): the keys of
the state you are in, described in full. The tab's most-used keys
follow as their own category; `j`/`k` moves and `h`/`l` browses the rest,
or press `/` to fuzzy-search every binding with the matches
highlighted. `Enter` keeps the hits so you can `j`/`k` through them,
`Esc` clears the query, and `q` closes. (There is no longer a hint bar — its row went
back to the file body.)

[edtui]: https://github.com/preiter93/edtui
