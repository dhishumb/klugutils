# Editor guide: the daily-driver keys

The Editor tab (tab 1) is a vim-modal editor. The full key list is in
[`keybindings.md`](keybindings.md#editor-tab-tab-1) and on `?` / `F1` /
`<leader> ?` inside the editor; this page explains the editing aids,
the LSP group and vim's navigation memory. There are no Ctrl or Alt
keys anywhere (zellij owns Ctrl, AeroSpace owns Alt): where vim uses
Ctrl, kludge has a leader chord.

## Typing: auto-indent and auto-pairs

Both are on in the Editor and off in the small host editors (commit
message, PR body, Notes, Files inline edit).

- **`Enter`** copies the line's indent; after a line ending in `{ ( [`
  (or `:` in Python / YAML) it adds one level; between `{}` / `()` /
  `[]` it makes three lines with the closer on its own. The level is the
  file's own unit (a tab in a tab-indented file). `o` / `O` follow the
  same rule. A line left holding only indentation is emptied.
- **Pairs**: typing `( [ { " ' `` ` ``` inserts the closer when the next
  character is a space, a closer or the end of the line. Typing the
  closer over the one auto-pairs just inserted steps over it;
  `Backspace` between an empty pair removes both. `'` is left alone
  after a letter (`it's`) and in Rust (`'a`); Markdown pairs backticks
  only.

```toml
[editor]
auto_indent    = true
auto_pairs     = true
format_on_save = false   # or true, or ["rs", "py"]
```

## Editing

| Keys | What |
| --- | --- |
| `gcc`, `gc{motion}`, visual `gc` | Toggle line comments. If every non-blank line in the range is commented, uncomment; else comment at the range's smallest indent. The comment syntax comes from the file's grammar (`//`, `#`, `--`, `;`, `%`; HTML / XML / Markdown wrap each line in `<!-- -->`, CSS in `/* */`). |
| `ys{motion}{char}`, `yss{char}` | Surround. An opening bracket pads (`ysiw(` -> `( word )`), a closing one doesn't (`ysiw)` -> `(word)`); `t` or `<` takes a tag (`ysiwtem>` -> `<em>word</em>`). |
| `cs{old}{new}`, `ds{char}`, visual `S{char}` | Change / delete the surrounding pair; `cst<p>` swaps the enclosing tag. |
| `ip` `ap`, `it` `at`, `ia` `aa` | Paragraph, HTML / XML element (innermost first, `2it` goes out), function argument (around: with its comma). With `d c y v`, `gc` and surround. |
| `:s/pat/rep/[gci]` | Substitute: `:%s` whole file, `:'<,'>s` the visual selection (`:` from visual mode fills it in), `:N,Ms`, `:.,$s`. Patterns are Rust regex (`\<` `\>` accepted); `&` and `\1` in the replacement, `\r` a line break. `c` asks per match: `y`es, `n`o, `a`ll the rest, `q`uit, `l`ast. One `u` undoes the lot. |
| `<leader> v` | Visual block (Ctrl-V): `I` / `A` insert on every row when you press `Esc`, `d` / `c` / `y` act on the rectangle, `$` extends every row to its end, `o` swaps corners. |

## Registers and macros

The default register is still the system clipboard, so plain `y` / `p`
are unchanged. `"a` uses a named register (`"A` appends), `"0` is the
last yank (deletes don't touch it), `"_` deletes without touching the
clipboard. `:reg` lists them. Registers are shared by every buffer in
the tab.

`qa` starts recording into `a` (the modeline says `recording @a`), `q`
stops, `@a` replays (`3@a` three times), `@@` replays the last one.

## Marks and the jump list

`ma` sets a buffer mark, `mA` a global one (file + position, saved with
the workspace). `'a` jumps to the mark's line, `` `a `` to the exact
spot; `''` returns to where the last jump started.

Jumps - `G`, `gg`, `{n}G`, `/` search, `n` `N` `*` `#` `%`, `]d`, `:N`,
go-to-definition, a references pick, a global mark - are recorded per
tab (100 entries). `<leader> [` walks back, `<leader> ]` forward (vim's
Ctrl-O / Ctrl-I; `<leader> o` and `<leader> i` already toggle the debug
panel and focus chat).

## LSP

| Keys | What |
| --- | --- |
| `<leader> r n` | Rename: the prompt starts with the symbol; the edit lands in every file - open buffers as one undo step each, files nobody has open written to disk. |
| `<leader> r r`, `gr` | References in a picker: type to filter, `Up` / `Down`, `Enter` jumps. |
| `<leader> r f` | Format the buffer (one undo step). `format_on_save` formats after `:w` and writes again. |
| `<leader> r s`, `<leader> r S` | Document outline / workspace symbols (for the word under the cursor). |
| `<leader> r d` | Every open buffer's diagnostics; `]d` / `[d` step through the current one, wrapping. |

A server that doesn't offer a request says so on the status line
(`LSP: this server has no rename`).

## Markdown preview

`:preview` (or `<leader> m p`) on a markdown buffer opens its rendered
form in a split at the right of the panes: headings, wrapped
paragraphs, lists, quotes, highlighted code blocks, tables. It follows
the buffer - every edit re-renders it, and it scrolls to the heading
above your cursor - while the keys stay in the buffer. `<leader> l`
from the rightmost pane (or `<leader> m p` again) gives the preview the
keys: it is a read-only vim viewer (motions, `v` / `V` + `y`, `/` `?`),
`:q` closes it, `Esc` / `h` at column 0 / `<leader> h` go back to the
buffer. Closing the buffer closes the preview.

`:preview!` (`<leader> m o`) opens the file in `[ui] markdown_viewer`
(default `mdx`, or `glow -p`, ...; not installed or empty: the OS opener) instead. It shows the
file on disk, so save first.

## Project replace

In the search modal's Text mode (`<leader> /`), `F2` opens a replace
line after the query. Type the replacement (`$1` for groups), `Enter`
shows each hit as `old -> new`, `t` excludes or includes the
selected hit, `Enter` applies it through the Editor: open buffers
update (one undo each, not saved), other files are written, and the
status line says `N files, M replacements`.
