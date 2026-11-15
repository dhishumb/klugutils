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
| `gg` / `Home` | Top of listing                                        |
| `G` / `End`   | Bottom of listing                                     |
| `g.`          | The root of the git repo this directory is in         |
| `gh`          | Your home directory                                   |
| `-`           | Back to the previous directory                        |
| `L`           | Follow the symlink under the cursor to its target     |
| `.`           | Show / hide dotfiles and dot-directories (hidden files); the status line says which, and the middle pane's title ends in ` +hidden` while they are shown |
| `R`           | Refresh listing (it also follows the disk by itself)  |

`~` stays the shell's system popup, so home is `gh` (yazi's key).

The listing and the preview follow the disk: when another program adds,
removes or renames a file in the directory shown, or rewrites the file
being previewed, the tab updates within a second - the cursor stays on
the same entry (or the nearest one when it went), the filter stays, and
a text preview keeps its scroll. It is one `stat` of the directory, its
parent and the previewed file per second, nothing more. It waits while
the inline edit (`I`), the bulk rename or a prompt is open and catches
up when that closes. A file's content changing does not re-read the
listing, so a modified / size sort re-orders on `R`.

## Filter and sort

| Key     | Action                                                          |
| ------- | --------------------------------------------------------------- |
| `f`     | Filter this listing live: type to narrow (any case), `Up` / `Down` move, `Enter` keeps the filter, `Esc` drops it |
| `Esc`   | In the listing: drop a kept filter (or stop a size count first) |
| `s`     | Cycle the sort: name -> modified (newest first) -> size (largest first) -> extension |
| `S`     | Reverse the sort (directories stay first)                       |

The listing's bottom border shows the sort and the filter:
`[size rev]  f:rs 3/40`. `[files] sort` is the starting sort; a reload
changes it only when the setting does. The old `f` (fzf file jump) is
gone - `<leader> f` / `F3` is the project-wide finder.

Hidden entries (a name starting with `.`) are off by default; `.`
shows them. While they are shown the current directory's title reads
`<path> +hidden` (the path is shortened to keep the marker in view).

## Bookmarks

| Key       | Action                                                        |
| --------- | ------------------------------------------------------------- |
| `b{a-z}`  | Bookmark this directory under a letter                        |
| `'`       | List the bookmarks (in the preview pane); a letter jumps, `Esc` closes |
| `'{a-z}`  | Jump to that bookmark                                         |

Bookmarks are yours, not a session's: they live in the database
(`files/bookmarks`) and every session sees one set within a poll of
the write. (`m` stays the entry mark, so setting a bookmark is `b`, not
vim's `m`.)

## Sizes and symlinks

`z` counts the size of the entry under the cursor - or of every marked
entry - on a worker; the row shows the running total (`d/  12.3M...`)
and the final one (`d/  12.4M`). `Esc` stops a count in flight.

A symlink lists with an `@` after its name (`docs@`, `build/@` for a
link to a directory, which browses like one) and the preview's title
starts with `-> <target>`. `L` follows it: into the directory it points
at, or to the file it points at, selected in its directory.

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

Marks apply to every bulk operation: yank / cut, `dd` / `D` / `X`,
`r` (bulk rename) and `z` (sizes).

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
| `r`   | Rename the cursor entry; with marks, bulk rename (below)        |
| `dd` / `D` | Move the marked entries - or the cursor entry - to the trash, after one `y/n` confirm naming the count (`3 items ? (y/n)`) |
| `X`   | Delete the marked entries - or the cursor entry - for good: type `yes` + `Enter` (anything else keeps them) |

Each opens a footer prompt — `Esc` cancels, `Enter` submits.

**The trash** (`[files] trash = true`, the default): on macOS
`~/.Trash` (the `trash` command when it is on `PATH`, so Finder's "put
back" works; else a move with a unique name), elsewhere the XDG trash
(`$XDG_DATA_HOME/Trash`, default `~/.local/share/Trash`: the file under
`files/`, a `.trashinfo` under `info/`). `[files] trash = false` makes
`dd` / `D` delete for good too.

**Bulk rename** (`r` with marks): the marked names open in a scratch
vim buffer in the preview pane, one per line. Edit them with the usual
vim keys; `:wq` renames every changed line, `:q!` (or `Esc` on an
unchanged buffer) cancels. Before anything moves it refuses a deleted
or added line (no deletes from rename), an empty name, a name with a
`/`, a name given twice, and a name that already exists and is not one
of the entries being renamed - the buffer stays open with the reason.
Swaps (`a` <-> `b`) work: everything moves to a temporary name first.

## Open files

| Key   | Action                                                          |
| ----- | --------------------------------------------------------------- |
| `l` / `→` / `⏎` | Open text files in kludge's internal modal editor       |
| `e`   | Open the cursor file in `$EDITOR` (kludge suspends to it)       |
| `o`   | Open in OS default app — macOS `open`, Linux `xdg-open`         |
| `O`   | A markdown file: open it in `[ui] markdown_viewer` (default `mdx`), which runs in your terminal - kludge comes back when it exits; not on `PATH` or empty, the OS opener (`open -a Typora` reaches a GUI app). The status line says `mdx not found: opened with open` on the fallback, `mdx exited with an error` on a failed exit |
| `Y`   | Copy the cursor entry's full path to the system clipboard       |

`o` is what you use for PDFs, MS docs, images you want a real viewer for,
etc. The pane shows a placeholder card for those types because they
can't sensibly be rendered in a terminal.

`$EDITOR` resolution prefers `$VISUAL`, then `$EDITOR`, then `vi`. While
the child runs, kludge releases the alternate-screen / raw-mode and
restores them on return.

## Fuzzy grep (`fzf`)

| Key | Action                                                            |
| --- | ----------------------------------------------------------------- |
| `/` | Fuzzy-grep text under cwd via `fzf` (uses `rg` if available)      |

It suspends the TUI, hands control to fzf, captures the selection, and
routes the cursor to the picked file. External binaries used (must be on
`$PATH`): `fzf`, `rg` (or `grep`). Missing `fzf` makes the key a no-op.
For files by name, `<leader> f` / `F3` opens the workspace search.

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
browse** (or `inline edit`, `name prompt`, `delete?`, `delete for
good?`, `filter`, `bookmarks`, `bulk rename`): the keys of
the state you are in, described in full. The tab's most-used keys
follow as their own category; `j`/`k` moves and `h`/`l` browses the rest,
or press `/` to fuzzy-search every binding with the matches
highlighted. `Enter` keeps the hits so you can `j`/`k` through them,
`Esc` clears the query, and `q` closes. (There is no longer a hint bar — its row went
back to the file body.)

[edtui]: https://github.com/preiter93/edtui
