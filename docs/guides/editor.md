# Editor guide: the daily-driver keys

The Editor tab (tab 1) is a vim-modal editor. The full key list is in
[`keybindings.md`](keybindings.md#editor-tab-tab-1) and on `?` / `F1` /
`<leader> ?` inside the editor; this page explains the editing aids,
the LSP group and vim's navigation memory. There are no Ctrl or Alt
keys anywhere (zellij owns Ctrl, AeroSpace owns Alt): where vim uses
Ctrl, kludge has a leader chord.

## Typing: auto-indent and auto-pairs

Both are on in every editable box - the Editor, the Files inline edit,
the Git commit / PR editors, Notes, the HTTP body / script / settings
editors, the Settings raw modes and the DB row editor. Pairs follow the
box's syntax (JSON, JS, Python, Rust, TOML, YAML pair brackets and
quotes; Rust leaves `'` alone; Markdown pairs only backticks). The
Editor reads the switches below; the other boxes keep them on.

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
| `gcc`, `gc{motion}`, visual `gc` | Toggle line comments. If every non-blank line in the range is commented, uncomment; else comment at the range's smallest indent. The comment syntax comes from the file's grammar, then its extension, then its name (`Jenkinsfile` `//`; `Dockerfile`, `Makefile`, `.env*`, `.gitignore` `#`): `//`, `#`, `--`, `;`, `%`; HTML / XML / Markdown wrap each line in `<!-- -->`, CSS in `/* */`. A file with none says `no comment syntax for <file>` on the modeline. |
| `ys{motion}{char}`, `yss{char}` | Surround. An opening bracket pads (`ysiw(` -> `( word )`), a closing one doesn't (`ysiw)` -> `(word)`); `t` or `<` takes a tag (`ysiwtem>` -> `<em>word</em>`). |
| `cs{old}{new}`, `ds{char}`, visual `S{char}` | Change / delete the surrounding pair; `cst<p>` swaps the enclosing tag. |
| `ip` `ap`, `it` `at`, `ia` `aa` | Paragraph, HTML / XML element (innermost first, `2it` goes out), function argument (around: with its comma). With `d c y v`, `gc` and surround. |
| `:s/pat/rep/[gci]` | Substitute: `:%s` whole file, `:'<,'>s` the visual selection (`:` from visual mode fills it in), `:N,Ms`, `:.,$s`. Patterns are Rust regex (`\<` `\>` accepted); `&` and `\1` in the replacement, `\r` a line break. `c` asks per match: `y`es, `n`o, `a`ll the rest, `q`uit, `l`ast. One `u` undoes the lot. |
| `<leader> v` | Visual block (Ctrl-V): `I` / `A` insert on every row when you press `Esc`, `d` / `c` / `y` act on the rectangle, `$` extends every row to its end, `o` swaps corners. |
| `={motion}`, `==`, visual `=` | Reindent by the buffer's rules: each line gets the previous non-blank line's indent, one level more after `{ ( [` (`:` in Python / YAML), one less on a closer (`gg=G` the file). One undo step. |
| `gq{motion}`, `gqq`, visual `gq` | Reflow to `[editor] textwidth` (80): paragraphs re-wrapped, the indent and a comment leader (`//`, `///`, `#`, `--`, `;`, `*`, `>`) kept on every line, list items hanging. |
| `%` | The matching bracket; from before one, the first bracket on the line and its partner; on a quote, the string's other quote. `50%` goes half way down. |
| `gv`, `gi`, `g;` / `g,` | Reselect the last selection; insert where you last left insert mode; walk the changelist (older / newer change, 100 entries). |
| `<leader> =` / `<leader> -` | Increment / decrement the number at or after the cursor (vim's Ctrl-A / Ctrl-X): decimal with a `-` sign, `0x` hex (case and width kept), `0b` binary, leading zeros kept. A count typed first multiplies: `5 <leader> =`. |
| `:g/pat/cmd`, `:v/pat/cmd` | On the lines that match (`:v`, `:g!`: that don't), run `d`, `s/a/b/[g]` or `norm keys`. Whole file unless a range comes first (`:'<,'>g/x/d`). One undo step. |
| `:norm[al] keys` | Run normal-mode keys on each line of the range, from its start (`:%norm A;`, `:'<,'>norm I# `); an insert left open ends at the line's end. `<Esc>`, `<CR>`, `<Tab>`, `<BS>` are named keys. |
| `:sort[!] [u] [n] [i]` | Sort the range (whole file by default): `!` reverse, `u` unique, `n` by the first number (lines without one first), `i` ignoring case. |
| `/` `?` `n` `N` | Search, smart case: a pattern with no capital matches any case (`/port` finds `PORT=`), one with a capital is exact (`/Port`). Capitals type into the prompt like any letter. `*` / `#` (the word under the cursor) match exactly. |
| `:e!` / `:edit!` | Reload the file from disk, dropping unsaved edits (vim's `:e!`). `:open` saves and hands the file to `$EDITOR`. |
| `:e` / `:edit` | With no file name, vim's: reload the file when nothing is unsaved; with unsaved edits it refuses (`<name> has unsaved edits: :e! reloads, :w writes`). |

**A file changed on disk.** Once a second the editor stats every open
file (no read while its time and size are unchanged). A buffer with no
unsaved edits reloads by itself - `reloaded <name> (changed on disk)`,
the cursor where it was - and other sessions on the same file follow.
A buffer with unsaved edits takes the file's changes that are clear of
its own (at least one untouched line between) and keeps its edits
unsaved: `merged N change(s) from disk into <name> (u undoes)` - one
`u` gives the buffer from before the merge back, and other sessions
on the file get the merged text. When a change of the file's touches
an edit of yours nothing is merged, your edits stay, and the status
line says `<name> changed on disk: :e! reloads (your edits go), :w
overwrites`. A deleted file keeps its text (`:w` recreates it).

## Every editable box is a full vim box

Everything in the table above (and the vim table in
[`keybindings.md`](keybindings.md#vim-motions)) works the same in every
editable text box, not only the Editor: `%`, auto-pairs, auto-indent,
surround, the text objects (`iw aw i" a" i( a( i{ a{ i[ a[ it at ip
ap`), `>` / `<` / `=` / `gq` / `J` / `gJ` with motions and counts, `.`
and `u` / `U`. The buffer type every box is built on starts with all of
it (`BufferOpts::vim_full`); a test runs each key against each kind of
box, so a box can't quietly lose one.

## Snippets, inlay hints, diagnostics

- **Snippets.** A completion the server marks as a snippet (`for`,
  `match`, a call with arguments) inserts its text and puts you on the
  first placeholder, highlighted: type to replace it, `Tab` / `S-Tab`
  to move between placeholders (mirrored ones update together), `$0`
  (the last `Tab`) or `Esc` ends it. The modeline says `snippet: Tab
  next` meanwhile.
- **Inlay hints** (`: Type`, `name:`) come from the language server for
  the lines on screen, after edits settle and when you scroll, and are
  drawn dim *after* the line - never inside it, so columns, the cursor
  and copy never shift. `<leader> r h` toggles; `[editor] inlay_hints`.
  A server without them is never asked.
- **Diagnostic text.** The line's first (worst) diagnostic is drawn dim
  after the line; `<leader> r v` toggles (`[editor] diagnostic_text =
  "eol" | "off"`). `gl` or `<leader> r e` shows every diagnostic of the
  line in full in a popup - a read-only viewer, so `V j y` copies a
  message. `]d` / `[d` and the `<leader> r l` list are unchanged.

## Git in the editor

The gutter's first column shows git signs: `+` added, `~` changed, `_`
lines deleted below. They compare the buffer - unsaved edits included -
with the index, update 300 ms after you stop typing, on save and when
the index changes (a stage here or in another tool), and run on a
worker (`git`, as the Git tab does). No `git`, no repository, an
untracked file: no signs, no error.

| Keys | What |
| --- | --- |
| `]c` / `[c` | Next / previous hunk, wrapping (`hunk 2/5`). |
| `<leader> g s` | Stage the hunk under the cursor (`git apply --cached`). |
| `<leader> g r` | Reset the hunk to the index's lines - asks `y` / `n`; one undo step; `:w` writes it. |
| `<leader> g p` | The hunk as unified diff text in a popup. |
| `<leader> g b` | Blame the line: `author  date  summary  sha` on the status line. |
| `<leader> g l` | Toggle the cursor line's blame as dim text after it. |

## Buffers, recent files, the file tree

`<leader> ,` opens a picker over the open buffers, last used first
(type to filter, `Enter` switches). `<leader> r m` lists this project's
recent files (the last 50 opened, saved with the workspace).

In the file tree (`<leader> e`): `a` creates a file in the selected
directory (a trailing `/` makes a directory; a new file opens), `r`
renames (a buffer of the file - or of anything under a renamed
directory - follows, unsaved text and all), `d` deletes after a `y` /
`n` (to the trash when `trash` is on `PATH`; its buffers close), `y`
copies the path.

With no buffer open, an open file tree has the keys: close the last
buffer (`:q`, `:bd`) or the last pane (`:close`) and the tree takes
them, so `j` / `k` move in it and `Enter` opens the next file. `Esc`
and `<leader> l` leave it only when there is a pane to go back to;
`<leader> e` still closes it.

## The agent and your selection

- `<leader> t c` asks the agent (the one the search modal's Ask uses:
  `[search] ask_agent`, else the chat's default) to write doc comments
  for the function or type at the cursor - or the visual selection - in
  the language's convention (`///` Rust, docstrings Python, JSDoc, Go
  comments), changing nothing else. The answer comes back as a diff in
  a popup: `y` applies it as one undo step, `n` discards it. `<leader>
  t f` does every undocumented public item of the file. It never goes
  through the chat; no agent configured: the status line says so.
- In visual mode, `<leader> t a` queues the selection as context for
  your next chat turn, and `<leader> t t` pastes it into the inline
  terminal (opening it). The leader works in visual mode for these.

## Notes about the code

- `<leader> t d` writes a **decision note** for the symbol under the
  cursor - the innermost one (a method before its class; the file when
  the cursor is in none). The Notes tab comes forward with the decision
  template open (Context / Options considered / Decision /
  Consequences / Links), titled `Decision: <symbol>`, its link
  `[[repo:path#symbol]]` filled in, tagged `decision` and
  `repo:<name>`, filed under `[notes] decisions_category`
  (`decisions`), the cursor under `## Context`. `:wq` saves it. The
  repo is the project root's name (else the nearest directory with a
  `.git`).
- `<leader> t n` lists the notes that link the symbol under the cursor,
  then the ones that link its file, as `title  (line n)` in a picker
  (type to filter); `Enter` opens the note in the Notes tab at the
  linking line. None: `no notes link here (<leader> t d writes one)`.
  A link written without its repo (`[[users.py#find]]`) counts too.
- `<leader> t w` asks **why** the symbol under the cursor is so: the
  chat runs `!why <repo>:<path>#<symbol>` (the file when the cursor is
  in none) and prints its card - the notes linking it, the notes naming
  it, its `uses` edges both ways, the last commits touching it. See
  [chat.md](chat.md#why-symbol--path---explain).
- `[editor] note_links = true` puts `2 notes`, dim, at the end of the
  first linked definition line of a file (`(+N more linked here)` when
  several are; `1 note on this file` on line 1 for a file link). It is
  looked up when a file opens and when the notes change, never per
  keystroke; line blame (`<leader> g l`) takes the end of the line while
  it is on. Off by default.

## Large files, colours, `.editorconfig`, view options

- A file over `[editor] large_file_kb` (2048) opens **plain**: no
  syntax highlighting, LSP, inlay hints, git signs, folds or bracket
  colours; the modeline says `large file (3.0 MB): plain mode`.
  `:set lsp` turns them back on for that buffer.
- `[editor] theme` colours the syntax: `dracula` (default),
  `github-dark`, `github-light`, `solarized-dark`, `solarized-light`,
  `gruvbox-dark`, any other bat theme by name (`nord`), or a path to a
  `.tmTheme`. The UI keeps your terminal's palette. `:colorscheme
  <name>` switches for this session.
- `.editorconfig` files from the file's directory up (to `root = true`)
  set `indent_style` / `indent_size` (auto-indent, `>>`, `=`),
  `tab_width`, and the save rules `trim_trailing_whitespace`,
  `insert_final_newline`, `end_of_line`. `[editor] editorconfig = false`
  ignores them.
- `:set so=N` (`[editor] scrolloff`, 4) keeps rows around the cursor;
  `:set cuc` bands the cursor's column; `:set tt` trims trailing
  whitespace on `:w` (`[editor] trim_trailing`); `:set nobri` stops
  wrapped lines continuing at their indent (`[editor] breakindent`).
- Language servers that sync incrementally get only the changed range
  per keystroke; the rest get the whole text, as before.
- Whitespace shows as `.` (spaces) and `>` (tabs) in VS Code's
  `renderWhitespace` modes (`[editor] render_whitespace`, `boundary` by
  default), with indent guides (`[editor] indent_guides`). A guide is a
  shaded column under the dots - a light background down the indent
  level, brighter on the cursor's own block - so the dots still count
  the spaces as VS Code's do (two for a two-space indent). A guide `│`
  shows only where no dot does: whitespace glyphs off, the `trailing` /
  `selection` modes outside their run, a blank line inside a block.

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
| `<leader> r d` | Go to definition (opens / focuses the target file). |
| `<leader> r s`, `<leader> r w` | Document outline / workspace symbols (for the word under the cursor). |
| `<leader> r l` | Every open buffer's diagnostics; `]d` / `[d` step through the current one, wrapping. |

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
(default `mdx`, or `glow -p`, ...) instead. The viewer runs in your
terminal: kludge steps aside and comes back when you quit it (`mdx
exited with an error` on the status line if it failed). Not installed or
empty: the OS opener, detached (`open -a Typora` in the setting reaches a
GUI app). It shows the file on disk, so save first.

## Project replace

In the search modal's Text mode (`<leader> /`), `F2` opens a replace
line after the query. Type the replacement (`$1` for groups), `Enter`
shows each hit as `old -> new`, `t` excludes or includes the
selected hit, `Enter` applies it through the Editor: open buffers
update (one undo each, not saved), other files are written, and the
status line says `N files, M replacements`.

## Debugging: `F5` and `.vscode/launch.json`

`F5` lists the `debug` document's `[[launch]]` entries (`kludge config
edit debug`) and then the project's `.vscode/launch.json`
configurations, so a project you debugged in VS Code works without
copying anything. The project is the editor's project root, else the
nearest folder above the open file with a `.vscode` directory, else the
directory you started kludge in. Imported rows are tagged `.vscode`; an
entry with the same name as a document entry is left to the document;
an attach configuration is tagged `attach`. Browser types (`chrome`,
`msedge`), `compounds` and an attach that asks VS Code to pick the
process (`${command:pickProcess}`) are skipped - the footer counts them
and `?` in the picker lists each with the reason.

**If `F5` only flashes and nothing opens**, the key never reached
kludge: the terminal kept it. VS Code's integrated terminal binds F5 to
Start Debugging (unset it in VS Code with
`"terminal.integrated.commandsToSkipShell": ["-workbench.action.debug.start"]`,
or turn on `terminal.integrated.sendKeybindingsToShell`); check your
multiplexer's bindings too. `<leader> d c` (`Space d c` in normal mode,
or with no buffer open) opens the same picker, and `kludge debug vscode
[dir]` prints what it would list. While a launch is still initializing
or a session runs, `F5` says so on the status line; `S-F5` (or `<leader>
d s`) ends it.

**Run without debugging: `r` in the picker.** `Enter` (or `F5`, or the
row's digit) debugs the entry; `r` runs it as a plain process instead -
no adapter, no breakpoints - with the same `${..}` substitution, the
same `pre_launch`, `cwd` and env (your profile's `[env]`, then the
entry's `env`). What runs: Python `<interpreter> <program> args` (`-m
module` / `-c code`; the interpreter is the entry's `python`, else the
one debugpy would use, else `python3`; `PYTHONUNBUFFERED=1` is set
unless you set it, so the logs arrive as they are printed), Node `node`
(or `runtimeExecutable` with its `runtimeArgs`; a `node-terminal`
`command` under `sh -c`), Go `go run <program>` (`mode = "test"`: `go
test`, `"exec"`: the binary), everything else the `program` itself. The
command line, its stdout / stderr (stderr red) and `exited N in 1.2s`
land in the debug panel's console, which opens; the panel title reads
`run: <name>`, then `run: <name> exited N`. Nothing is connected to its
stdin. `S-F5` / `<leader> d s` kills it (and what it started),
`<leader> d r` runs it again (killing it first when it still runs). A
run and a debug session never overlap: `F5` while a run is going says
so; an attach entry has nothing to run.

The VS Code type picks the adapter: `debugpy` / `python` -> debugpy,
`node` / `pwa-node` -> js-debug, `go` -> delve, `lldb` (CodeLLDB) ->
codelldb, `lldb-dap` / `cppdbg` -> lldb-dap. Keys kludge does not know
(`justMyCode`, `skipFiles`, `outFiles`, `sourceMap`, `buildFlags`, ...)
reach the adapter unchanged. `console: integratedTerminal` runs in the
debug output instead (kludge has no debuggee terminal); `preLaunchTask`
is not run.

**Python and your venv.** When the configuration names no `python`
(or names `${command:python.interpreterPath}`), the program runs under,
first found: `python.defaultInterpreterPath` from
`.vscode/settings.json`, `$VIRTUAL_ENV/bin/python`, the project's
`.venv/bin/python`, `venv/bin/python`, then the pyenv version in
`.python-version`. With none, debugpy's own interpreter runs it.
`envFile` is read too, under `env`.

**Python: where debugpy comes from.** The adapter is looked up the way
VS Code has one, first found: `$KLUDGE_DEBUGPY_PYTHON`, kludge's venv
`~/.kludge/dap/python`, a `pipx install debugpy`, a `uv tool install
debugpy`, the launch's own interpreter (a project venv with debugpy as
a dev dependency), then the copy VS Code's Python Debugger extension
(`ms-python.debugpy`) ships under `~/.vscode/extensions` (also
`.vscode-insiders`, `.vscode-server`, `.cursor`, `.vscode-oss`; the
newest version), run with the launch's interpreter or `python3`. So a
machine with that extension needs no install. With none of them, `F5`
lists the ways in the debug output and installs it at once - `uv tool
install debugpy` when `uv` is on `PATH`, else `pipx install debugpy`,
else a venv at `~/.kludge/dap/python` - and launches again when that
succeeds.
`kludge debug vscode` prints which copy each Python configuration gets
(`# debugpy: ...`). The project itself needs nothing extra.

**Node.** js-debug starts `node` / `npm` / `tsx` from the `PATH` the
session gives what it spawns - your active profile's `[env]` part. For
an `.nvmrc` project, put that Node's `bin` first on `PATH` in the
profile.

`kludge debug vscode [dir]` prints the converted configurations as
`[[launch]]` TOML, with the skipped ones as `#` comments, to paste into
the `debug` document and edit there.

**Reading the output.** A launch opens the debug panel under the
buffers, and the status line says how to use it. The Output pane shows
the **console** first - what VS Code's Debug Console shows: the
program's stdout as it printed it, in the program's own colours (a
coloured banner or log level keeps its colour; a colour set on one line
holds until the program resets it, across lines and prints), its stderr
in red where it set no colour, the adapter's own messages in magenta,
kludge's notes dimmed with a `--` lead (`-- launched api (app.py)`, `--
stopped: breakpoint at app/main.py:42`, `-- exited with code 0`), the
REPL's `> expr` and its value, errors led by `!!`. Search and copy see
the plain text. kludge's housekeeping (session start, requests sent,
breakpoints flushed) is not in the console; it is in the **protocol**
view as `!! debug` lines. `t` in the focused pane switches to that view
- every DAP message as one stamped line (`>>` sent, `<<` received),
without colours - and back; the title says which view is up (`| console
| t protocol |`). The trace file (`~/.kludge/dap.log` when `trace` is
on) keeps the colour codes: `less -R` shows them.
Long lines wrap, so a log line reads whole. `<leader> d t` gives the
Output pane the keys: it is a read-only vim view - `h j k l w b e`,
`0` / `$` and `Home` / `End`, `gg` / `G`, counts, `PgUp` / `PgDn`, `/`
`?` `n` `N` to search, `v` / `V` then `y` to copy a selection, `yy` a
line, `Y` everything. Each view follows new output while its cursor is
on the last line; move up and it stays where you are, `G` follows
again. The console keeps the last 5000 lines, the protocol view 2000.
`f` zooms the pane to the whole editor body, `=` / `-`
make the panel taller / shorter (`[editor] debug_panel_height` is where
it starts, 14 rows), `Tab` walks Stack, Variables, Watches and Output,
`Esc` / `q` give the keys back and `<leader> o` hides the panel (hiding
it, by `<leader> o` or `<leader> d p`, always gives the keys back to the
buffer). On a
narrow terminal the panel shows fewer columns: under 140 the output
and the focused side pane, under 80 only the focused pane - `Tab`
brings the others in. `F1` or `<leader> ?` in the panel opens the key
help on the pane's keys (`?` there is the backward search).

**While stopped.** `<leader> d e` evaluates the expression at the
cursor in the stopped frame - the visual selection if there is one,
else the name under the cursor with its `.` / `->` chain (`self.user.name`
from anywhere on it; `a[0].b` stops at the `[`) - and puts `expr = value
(type)` on the status line; the full value goes to the output too, to
read or yank there. `<leader> d a` adds the same expression as a watch.
`<leader> d u` runs to the cursor: a one-shot breakpoint on the line
(never saved, gone at the next stop), then continue. `<leader> d h`
pauses a running program, `<leader> d r` restarts the session with the
same launch config (the panel stays open; the output marks it `---
restart ---`). In the focused output `:` opens a one-line REPL at the
bottom: `Enter` evaluates (`repl` context), `> expr` and the value
append to the output, `Up` / `Down` walk this session's last 50 lines,
`Esc` closes it; F5 / F10 / F11 still step while it is open. An
exception stop names the exception in the panel title and the output,
with the adapter's `exceptionInfo` (id, description, stack) when it
has one.

**Variables.** The Variables pane (`<leader> d v`) is a tree: a
structured value (a dict, a list, an object) has a `+` in front, `l` or
`Enter` opens it - its children indented below, `-` in front, 200 at
most and then a `... N more` row - `Enter` again or `h` closes it, and
`h` on a child goes to its parent. `s` shows the next scope; a new stop,
a step or another frame in the Stack pane starts the tree closed again.
`c` sets the selected variable's value: a prompt on the pane's bottom
row holds the current value, `Enter` sends it to the adapter (the row
shows what the program now has, the watches are evaluated again), `Esc`
cancels. Adapters that cannot set values (the pane title has no `c set`
then) say so on the status line. `a` adds the variable to Watches -
the expression the adapter gives for it (`d['k1']` for a dict entry),
else its name. `y` copies `name = value`, `Y` every row shown.

**Attaching to a running program.** A `[[launch]]` entry with `request
= "attach"` connects to a program that is already running instead of
starting one; it needs no `program`:

```toml
[[launch]]
name    = "uvicorn (attach)"
adapter = "debugpy"
request = "attach"            # default "launch"
[launch.extra]
connect = { host = "localhost", port = 5678 }
justMyCode = false
```

debugpy attaches two ways. With `connect`, the program listens and
kludge connects: start it with `python -m debugpy --listen 5678 app.py`
(or call `debugpy.listen(5678)` in it), then pick the entry. With
`listen = { host = "localhost", port = 5678 }`, kludge's debugpy waits
and the program connects: start it with `python -m debugpy --connect
localhost:5678 app.py` after picking the entry - the panel reads
`attaching...` until it does. `processId`, `pathMappings` (a program in
a container) and `justMyCode` go in `[launch.extra]` too, as in
launch.json. `pre_launch` runs first, as for a launch (to start the
server, say). Stopping an attach session (`S-F5`, `<leader> d s`)
disconnects and leaves the program running; `<leader> d r` disconnects
and attaches again. A launch.json `"request": "attach"` configuration
is imported the same way.

## Debug sets: several apps, one workspace each

`kludge debug --set <name> --app <app>=<root>:<port>:<adapter> ...`
opens a session on the Editor with one workspace per app (its own
buffers and splits, the explorer at its root) and a debugger attached
to each - apps that already listen: `python -m debugpy --listen <port>
app.py` (`debugpy`) or `node --inspect=<port> app.js` (`node`). The
root may be relative to where you run it. The top row lists the apps -
`1 api [attached]  2 web [stopped]  3 worker [off]` (also `waiting`,
`failed`) - with the one in front highlighted, then the buffers.

- **A stop switches.** When an app hits a breakpoint while another is in
  front, its workspace comes forward at the line (the debug panel shows
  the front app's debugger). If the app in front is stopped too, kludge
  stays and the status line says `also stopped: <app> at <file>:<line>
  - <leader> d g goes there`.
- **`<leader> w 1`..`9`** switches to the set's Nth app (outside a set:
  the Nth saved workspace by name). **`<leader> d d`** turns this app's
  debugger off (it disconnects; the app keeps running, breakpoints are
  kept) and on again. **`<leader> d g`** goes to the other stopped app.
- **Breakpoints** go to the app whose root holds the file, whichever app
  is in front; a file under no app's root keeps its breakpoint and the
  status line says so.
- **A restarted app** is attached again by itself: its debugger shows
  `waiting` and retries every second, backing off to five, then sends
  the breakpoints again.
- **The set is remembered by name**: `kludge debug --set <name>` alone
  opens it again with the same apps, on / off states and workspaces.
  Given `--app` values replace the list for that run (an app left out
  keeps its workspace for next time). Completions offer the sets and,
  after `--app`, their apps.
