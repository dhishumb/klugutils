# Editor tab

A vim-modal editor with splits, folding, language-server features, git
signs and a step debugger. Bring it forward with `<leader> <leader> e`.
Every key is in [keys.md](keys.md#editor); `?`, `F1` or `<leader> ?` in
the tab opens on the keys of the state you are in. There are no Ctrl or
Alt keys: where vim uses Ctrl, kludge has a leader chord or a bare key
(`U` is redo).

## Open a file

Type `:e path` and `Enter`: the file opens in this pane, or is shown if
it is already open. A name that does not exist is created when you
write it with `:w`. `<leader> f` opens the search modal on Files (fuzzy
path); `<leader> r m` lists this project's recent files. `:enew` gives
an empty scratch buffer, and `:w path` saves it under that name.

## Switch between buffers

`Tab` and `S-Tab` show the next and previous buffer in this pane.
`<leader> ,` opens a picker of the open buffers, last used first: type
to filter, `Enter` switches. `:b 2` shows buffer 2, counted from 0 as
the buffer bar shows them; `:b name` takes the first path containing
the name. `<leader> r m` lists this project's recent files. See [keys.md](keys.md#editor---buffers).

## Save and close

`:w` writes, `:q` closes the buffer (refused while it has unsaved
edits), `:wq` or `ZZ` does both, `ZQ` or `:q!` closes and drops the
edits. `:wa` writes every changed file buffer, `:wqa` writes and closes
them all, `:qa` closes everything. `:bd` closes the buffer and the pane
shows the next one; `:bdo` closes every other buffer. `:e!` reloads the
file from disk and drops your edits.

## Split the window into panes

`:vsp path` splits left and right, `:sp path` top and bottom; with no
path the new pane shows the same buffer. Move with `<leader> h`, `j`,
`k` and `l`, or cycle with `<leader> n` and `<leader> b`. `<leader> z`
maximizes the pane and brings it back. `S-Left` and its siblings move
the nearest divider. `:close` closes the pane (its buffer stays open),
`:only` closes all the others.

## Fold code

`za` toggles the fold under the cursor, `zc` closes it, `zo` opens it.
`zM` closes every fold, which gives an outline of the file, and `zR`
opens them all. `zj` and `zk` jump between fold headers. A closed fold
counts as one line for `j` and `k`; a search hit, a go-to-definition or
a debugger stop inside one opens it. `+` and `-` in the gutter mark the
headers. See [keys.md](keys.md#editor---folding).

## Search in a file

`/` searches forward and `?` backward; `Enter` jumps to the first hit
and `n` / `N` walk the hits. The search is smart case: `/port` finds
`PORT`, `/Port` finds only `Port`. `*` and `#` search for the word
under the cursor, exactly. `Esc` leaves the prompt. A bare `?` in a
buffer is the backward search; `F1` or `<leader> ?` opens the help.

## Replace in a file

`:%s/old/new/g` replaces in the whole file, `:s/old/new/` on this line,
`:'<,'>s/old/new/` on the visual selection (`:` in visual mode fills
the range in) and `:N,Ms/...` on lines N to M. Patterns are Rust
regexes; `&` and `\1` work in the replacement and `\r` is a line break.
Add `c` (`:%s/a/b/gc`) to be asked for each match: `y`, `n`, `a` for
all the rest, `q` to quit, `l` for this one and quit. One `u` undoes it.

## Search and replace across the project

`:grep pattern` or `<leader> /` opens the workspace search modal in
Text mode; `:grep --root dir pattern` searches another directory. In
that modal press `F2` for a replace line after the query, type the
replacement (`$1` for groups) and press `Enter`: each hit shows as
`old -> new`. `t` excludes or includes the selected hit, and `Enter`
applies. Open buffers update as one undo each, unsaved; other files are
written. The status line says `N files, M replacements`.

## Comment lines

`gcc` toggles the current line's comment, `gc{motion}` a motion's
lines (`gc3j`, `gcip` a paragraph, `gcG` to the end) and visual `gc` the
selection. If every non-blank line in the range is commented they are
uncommented; otherwise they are commented at the range's smallest
indent. The syntax comes from the file's language or name; a file with
none says `no comment syntax for file`.

## Surround and text objects

`ys{motion}{char}` surrounds: `ysiw)` gives `(word)`, `ysiw(` gives
`( word )`. `yss{char}` surrounds the line, `cs{old}{new}` changes the
pair (`cs"'`), `ds{char}` deletes it, and visual `S{char}` surrounds the
selection. `ip` (paragraph), `it` (HTML element) and `ia` (function
argument) are text objects with `d`, `c`, `y` and `v`. See
[keys.md](keys.md#vim---comment-surround-substitute).

## Edit a rectangle

`<leader> v` starts visual block. Grow it with any motion, `$` extends
every row to its end, `o` swaps the corners. `I` inserts before and `A`
appends after the block on every row when you press `Esc`; `d`, `c` and
`y` act on the rectangle. A column of semicolons or a prefix on many
lines is `<leader> v`, `j` a few times, `A;`, `Esc`.

## Reindent, reflow, sort

`==` reindents a line and `gg=G` the whole file, by the previous
line's indent and the brackets. `gq` with a motion (`gqip`) reflows to
`[editor] textwidth` (80), keeping indent and comment leaders. `:sort`
sorts the range (`!` reverse, `u` unique, `n` numeric, `i` ignore
case). `:g/pat/d` deletes matching lines and `:v/pat/d` the others;
`:%norm A;` runs normal-mode keys on each line. Each is one undo step.

## Bump a number

`<leader> =` adds 1 to the number at or after the cursor and
`<leader> -` subtracts 1. Decimal (with a `-` sign), `0x` hex and `0b`
binary work, and leading zeros stay. A count first multiplies:
`5 <leader> =` adds 5.

## Registers and macros

The default register is the system clipboard, so plain `y` and `p`
copy and paste across programs. `"ayy` yanks into register `a` (`"Ayy`
appends), `"0p` pastes the last yank even after a delete, `"_dd`
deletes without touching the clipboard, and `:reg` lists them. `qa`
records a macro into `a` (the modeline says `recording @a`), `q` stops,
`@a` replays it, `3@a` three times, `@@` the last one.

## Marks and the jump list

`ma` sets a mark in this buffer and `'a` jumps back to its line; `mA`
sets a global mark that remembers the file. A backtick instead of the
apostrophe goes to the exact column. `''` returns to where the last
jump started. Jumps (`G`, `/`, `%`, `]d`, go to definition, a
references pick) are recorded: `<leader> [` walks back and `<leader> ]`
forward.

## Typing: auto-indent and auto-pairs

`Enter` copies the line's indent, adds a level after `{ ( [` (or `:` in
Python and YAML), and between `{}` makes three lines. Typing `( [ { " '`
or a backtick inserts the closer; typing the closer steps over it and
`Backspace` in an empty pair removes both. `'` is left alone after a
letter and in Rust; Markdown pairs only backticks. Every editable box
has both; `[editor]` has `auto_indent = true` and `auto_pairs = true`.

## Typing settings

The `[editor]` table switches them:

| Setting | Default | What |
| --- | --- | --- |
| `[editor] auto_indent` | `true` | Copy and extend the indent on `Enter`, `o`, `O` |
| `[editor] auto_pairs` | `true` | Insert the closing bracket or quote |
| `[editor] format_on_save` | `false` | `true`, or a list of extensions such as `["rs", "py"]` |

## Completion and snippets

The language server's completion list pops up as you type. `Tab` or
`Down` selects the next item, `S-Tab` or `Up` the previous, `Enter`
inserts it and `Esc` closes the list. A snippet (`for`, `match`) puts
you on its first placeholder: type to replace it, `Tab` and `S-Tab`
move between placeholders, `$0` or `Esc` ends it. In a call, `(` and
`,` show the function's signature above the cursor.

## A file changed on disk

The editor checks every open file once a second. A buffer with no
unsaved edits reloads by itself (`reloaded name (changed on disk)`). A
buffer with edits takes the disk's changes that are clear of yours and
says `merged N change(s) from disk`; `u` undoes the merge. When a disk
change touches your edit nothing merges and the status line says
`:e! reloads (your edits go), :w overwrites`. A deleted file keeps its
text, and `:w` recreates it.

## Every editable box is a full vim box

Everything above works in every editable text box, not only the
Editor: the Files inline edit, the Git commit and PR editors, Notes, the
HTTP body and script editors, the Settings raw modes and the DB row
editor. `%`, auto-pairs, surround, text objects, `.`, `u`, `U` and
`gq` all behave the same there. Only single-line prompts and the `:`
line opt out.

## Go to definition

`gd` or `<leader> r d` jumps to the definition, opening or focusing the
file. `gD` goes to the declaration, `gy` or `<leader> r t` to the type
definition, and `<leader> r i` to implementations (several open a
picker). `<leader> [` comes back. With no language server for the file
(Groovy, shell, a missing pyright), or none answering, `gd` falls back
to this file's declarations and then the code index; the status line
says which and why.

## Find references and rename

`gr` or `<leader> r r` lists references in a picker: type to filter,
`Up` and `Down` move, `Enter` jumps. `<leader> r n` renames the symbol:
the prompt starts with its name, `Enter` applies it in every file. Open
buffers change as one undo step each and files nobody has open are
written to disk. A server without rename says so on the status line.

## Hover, code actions, format, symbols

`K` shows the type and docs at the cursor in a popup; the next key
closes it. `<leader> a` lists the server's code actions: `Down` or
`Tab` selects, `Enter` applies, `Esc` closes. `<leader> r f` formats
the buffer as one undo step. `<leader> r s` is an outline of this
file's symbols and `<leader> r w` searches workspace symbols for the
word under the cursor.

## Diagnostics and inlay hints

`]d` and `[d` step through the buffer's diagnostics. `gl` or
`<leader> r e` shows every diagnostic of the line in full in a popup,
a read-only viewer, so `V j y` copies a message. `<leader> r l` lists
the diagnostics of every open buffer in a picker. `<leader> r v` hides
or shows the line's first diagnostic after it (`[editor]
diagnostic_text = "eol" | "off"`), and `<leader> r h` toggles inlay
hints (`[editor] inlay_hints`).

## Follow a path or a URL

`gf` opens the file named under the cursor, looking beside this file and
then in the project; `path:line:col` lands there. `gx` opens the URL
under the cursor in the OS opener.

## Git in the editor: hunks

The gutter's first column marks changed lines against the index,
unsaved edits included: `+` added, `~` changed, `_` lines deleted
below. `]c` and `[c` jump between hunks. `<leader> g s` stages the hunk
under the cursor, `<leader> g r` resets it to the index (asks: `y` does
it, any other key cancels; one undo step) and `<leader> g p` shows it
as a diff in a popup. No git or an untracked file means no signs.

## Git in the editor: blame

`<leader> g b` puts the line's blame on the status line: author, date,
summary and sha. `<leader> g l` shows or hides the cursor line's blame
as dim text after the line, updating as you move. See
[keys.md](keys.md#editor---git-in-the-editor). For commits, staging and
review use the Git tab.

## Preview markdown

`:preview` or `<leader> m p` on a markdown buffer opens its rendered
form in a split at the right; it follows your edits and the heading
above the cursor. `<leader> l` from the rightmost pane gives the
preview the keys, as a read-only viewer; `Esc`, `h` at column 0 or
`<leader> h` hands them back and `:q` closes it. `:preview!` or
`<leader> m o` opens the file in `[ui] markdown_viewer` instead.

## Doc comments from the agent

`<leader> t c` asks the agent (`[search] ask_agent`, else the chat's
default) to write doc comments for the function or type at the cursor,
or the visual selection, changing nothing else. The answer is a diff in
a popup: `y` applies it as one undo step, `n` discards it. `<leader> t f`
does every undocumented public item in the file. With no agent
configured the status line says so.

## Send a selection to the chat or terminal

In visual mode `<leader> t a` queues the selection as context for your
next chat turn, and `<leader> t t` pastes it into the inline terminal,
opening it. `<leader> i` focuses the chat input from any buffer.

## Notes about the code

`<leader> t d` writes a decision note for the symbol under the cursor:
the Notes tab opens the decision template, titled `Decision: symbol`,
with its `[[repo:path#symbol]]` link filled in; `:wq` saves it.
`<leader> t n` lists the notes linking the symbol, then its file;
`Enter` opens one at the linking line. `<leader> t w` asks the chat why
the symbol is so (`!why`). `[editor] note_links = true` shows `2 notes`
after a linked definition.

## Test and ship

`<leader> t s` sends `!ship path` for this buffer's file to the chat:
the agent adds tests, formats and runs the pre-commit checks.
`<leader> t p` opens the Git tab's ship pipeline over the modified
files (tests, format, pre-commit, stage, commit, push, PR), stopping
before every write.

## Display options with :set

`:set nu`, `rnu` and `nonu` pick absolute, relative or no line numbers;
`:set wrap` and `nowrap` wrap or scroll sideways; `:set ts=4` sets the
tab width; `:set cc=80,120` draws ruler columns and `cc=` clears them.
`list` and `nolist`, `ws=<mode>` (none, boundary, trailing, selection,
all), `ig`, `cul`, `cuc`, `tws` and `bp` (bracket colours) switch the
decorations. Every option is in [keys.md](keys.md#editor---display-options-set).

## Scrolloff, trailing whitespace, wrapped lines

`:set so=N` keeps N rows around the cursor (`[editor] scrolloff`, 4).
`:set tt` trims trailing whitespace on `:w` and `nott` stops it
(`[editor] trim_trailing`). `:set nobri` makes wrapped lines continue at
column 0 instead of their indent (`[editor] breakindent`).
`:colorscheme name` switches the syntax theme for the session.

## Colours and whitespace marks

`[editor] theme` colours the syntax: `dracula` (default), `github-dark`,
`github-light`, `solarized-dark`, `solarized-light`, `gruvbox-dark`,
another bat theme by name, or a `.tmTheme` path. The UI keeps your
terminal's palette; `:colorscheme <name>` switches it for the session. Whitespace shows as `.` and `>` per
`[editor] render_whitespace` (`boundary` by default) with indent guides
(`[editor] indent_guides`); `:set nolist` turns the marks off.

## Large files and .editorconfig

A file over `[editor] large_file_kb` (2048) opens plain: no syntax,
language server, inlay hints, git signs, folds or bracket colours, and
the modeline says `large file: plain mode`. `:set lsp` turns them back
on for that buffer. `.editorconfig` files from the file's directory up
set indent style and size, tab width and the save rules (trim trailing
whitespace, final newline, line endings); `[editor] editorconfig =
false` ignores them.

## Save a workspace

`:wsave name` saves the buffers, splits and explorer as a workspace.
`:wload name` restores it; changed file buffers stay open, but it is
refused while a scratch buffer has unsaved edits. `:wlist` (or `:ws`)
lists them and `:wdel name` deletes one. `<leader> w n` and
`<leader> w p` go to the next and previous workspace by name;
`<leader> w 1` to `9` pick the Nth one.

`<leader> w l` lists the saved workspaces with their buffer counts:
type to narrow the list, `Enter` switches, `Esc` closes. The one you are
in says `(current)`; one that another terminal has in front says
`(session 4)` - switching to it is fine, since both terminals share the
files' text. The list reads the store each time it opens, so a
workspace saved or deleted in another terminal shows at once.

## Show the project root

`:where` (or `:pwd`) shows the project root, the marker that chose it
(`.git`, `.kludge`) and the workspace. Use it when a debug launch or a
search covers the wrong directory.

## The file explorer sidebar

`<leader> e` shows or hides the tree and gives it the keys. The tree is
the project's, opened down to the file you are in, with the cursor on
that file; `h` walks back up towards the top. Which folder is the top:

- the folder you started kludge in, when the file is under it and that
  folder is inside the file's project (start in a subfolder of a big
  repo and the tree stays in that subfolder);
- otherwise the file's project - the nearest folder above it holding
  `.git`, `.kludge`, `.hg` or `.svn`, never above your home folder (start
  in a folder holding many repos, or in your home folder, and the tree
  is the file's repo);
- otherwise the file's own folder.

In a debug set the app's root comes first. With no file open the tree
starts at the folder you started kludge in.

`j` and `k` move, `l` or `Enter` opens a file or expands a directory, `h` collapses.
`a` creates a file (a trailing `/` makes a directory), `r` renames
(open buffers follow), `d` deletes (`y` confirms, any other key cancels;
to the trash when `trash` is on `PATH`), `y` copies the path, `.` toggles
hidden files. `Esc` goes back to the panes. See
[keys.md](keys.md#editor---file-explorer-sidebar).

## With no buffer open

Close the last buffer (`:q`, `:bd`) or the last pane (`:close`) and an
open explorer keeps the keys: `j` and `k` move and `Enter` opens the
next file. `:e path`, `:enew` and `:wload name` also work, and so do the
shell's own keys: a digit jumps to a tab and `q` quits.

## Leave the editor and come back

`<leader> 1` to `9` jump to kludge tab N, and `:tab N` does too;
`:tn` and `:tp` go to the next and previous tab. The editor keeps its
buffers and splits. A breakpoint hit brings the Editor forward from any
tab. `:Lex path` shows the explorer rooted at a directory.

## Use kludge as $EDITOR

`kludge file.py:42` (or `+42 file.py`) starts an edit session: a new
session with the Editor on exactly those files, no session restore and
nothing indexed. Set `EDITOR=kludge` and `GIT_EDITOR=kludge` to use it
for commit messages. `:wq`, `ZZ` or `:bd` on the last file ends the
session and the command exits 0; `:cq` closes every buffer unsaved and
exits 1, so `git commit` aborts. `<leader> <leader> q` is `:qa`.

## Debug: your first session

Open the file and press `F9` on a line to set a breakpoint. Press `F5`: the launch picker lists your `debug`
entries and the project's `.vscode/launch.json`; `Enter` or a digit
launches (`<leader> d c` opens the same picker). The debug panel opens
under the buffers. At the breakpoint
the program stops and the Variables pane fills. `F10` steps
over, `F11` into, `S-F11` out, `F5` continues, `S-F5` stops.

## Debug keys when a function key is taken

Every F-key has a chord: `<leader> d c` continues or opens the picker,
`<leader> d b` toggles the breakpoint, `<leader> d n`, `d i` and `d o`
step over, into and out, `<leader> d s` stops. Or type `:dapc`, `:dapn`,
`:dapi`, `:dapo`, `:daps` and `:dapb` (short: `:dcont`, `:dn`, `:di`,
`:do`, `:ds`, `:db`). `F8` and `S-F8` replace `F11` and `S-F11` where
macOS keeps them.

## Breakpoint conditions, hit counts and logpoints

Put the cursor on a breakpoint line (`F9` sets one first).
`:bpcond x > 5` stops only when the expression is true. `:bphit >= 5`
stops when the hit count matches. `:bplog got {x}` logs the message and
keeps going. Each of the three alone clears it. `:bpinfo` shows the
line's condition, hit count and log message. A running session gets
changes at once.

## Choose which exceptions stop

`<leader> d x` opens the exception filters once a session has named
them. `j` and `k` select, `t` or `Enter` turns a filter on or off (a
running session gets it at once), `g` and `G` jump to the ends, and
`Esc` or `q` closes. An exception stop names the exception in the panel
title and the output, with the adapter's details when it has them.

## While stopped

`<leader> d e` evaluates the expression at the cursor (the visual
selection, else the dotted name such as `self.user.name`) and shows
`expr = value (type)` on the status line and in the output.
`<leader> d a` adds it as a watch. `<leader> d u` runs to the cursor, a
one-shot breakpoint on the line. `<leader> d h` pauses a running
program and `<leader> d r` restarts with the same configuration.

## Move around the debug panel

`<leader> d t` focuses Output, `<leader> d v` Variables, `<leader> d f`
the call stack and `<leader> d w` Watches; the same chord again goes
back to the buffer. `Tab` walks the panes. `f` in any focused pane
fills the editor body with it, and `f` again puts it back; the pane's
title says `f zoom`. In the Output pane `z` starts the viewer's `zz` and
`za`, so there only `f` zooms; in the other panes `z` works too.
`<leader> d z` zooms from anywhere: with no pane focused it focuses the
Output pane first. The status line says what each press did. `=` and
`-` make the panel taller or shorter (`[editor] debug_panel_height`, 14
rows). `Esc` or `q` returns to the buffer, `<leader> o` hides the
panel.

## The call stack pane

`j` and `k` select a frame and `Enter` shows its source in the buffer
and its variables in Variables. With several threads `t`, `]` and `[`
change thread. `F5`, `F10`, `F11` and `S-F11` keep stepping from any
pane. A narrow terminal shows fewer columns: under 140 the output and
the focused side pane, under 80 only the focused one; `Tab` brings
others in.

## Read the debug output

The Output pane shows the console: the program's stdout in its own
colours, stderr in red, the adapter's messages in magenta, kludge's
notes dimmed after `--`, and errors after `!!`. `t` switches to the
protocol view, every debug-adapter message stamped; `t` again returns.
Output follows new lines while the cursor is on the last one; `G`
follows again. The console keeps 5000 lines, the protocol view 2000.

A program you attach to rather than launch shows its output too. Kludge
asks debugpy to send `print` and `sys.stderr` writes (`redirectOutput`);
the program's own terminal or log pane still gets every line. A logging
handler the program set up before the debugger attached writes past the
debugger, so those lines appear only in the program's own pane. Node
sends `console.log` and `console.error` through the inspector;
`process.stdout.write` appears only in the program's own pane.

## Search and copy debug output

`<leader> d t` gives the Output pane the keys as a read-only vim view:
`h j k l w b e`, `gg` and `G`, `/` and `?` with `n` and `N`, `v` or `V`
then `y` to copy, `yy` for a line, `Y` for everything. Long lines wrap.
See [keys.md](keys.md#editor---debug-output).

## Evaluate in the REPL line

In the focused Output pane `:` opens a one-line REPL at the bottom.
Type an expression and `Enter` evaluates it in the stopped frame;
`> expr` and the value append to the output. `Up` and `Down` walk the
last 50 lines of this session, `Esc` closes the line. `F5`, `F10` and
`F11` still step while it is open.

## Inspect variables

In Variables (`<leader> d v`) a structured value has a `+`; `l` or
`Enter` opens it (200 children at most, then `... N more`), `Enter` or
`h` closes it and `h` on a child goes to the parent. `s` shows the next
scope. `c` sets the value: a prompt holds the current one, `Enter`
sends it, `Esc` cancels. `a` adds the variable to Watches, `y` copies
`name = value` and `Y` every shown row.

## Watches

`<leader> d w` focuses Watches. `n` adds an expression (a prompt;
`Enter` saves, `Esc` cancels), `e` changes the selected one, `d`
removes it and `y` copies `expr = value`. Watches are saved with the
project and evaluated again at every stop. `<leader> d a` on the
cursor expression, or `a` in Variables, adds one without typing.

## Launch configurations

`F5` lists the `debug` document's `[[launch]]` entries (`kludge config
edit debug`), then the project's `.vscode/launch.json`, so a project
you debugged in VS Code works unchanged. The project is the editor's
root, else the nearest folder above the file with a `.vscode`
directory. Imported rows are tagged `.vscode` or `attach`. Browser
types, `compounds` and `${command:pickProcess}` are skipped; `?` in the
picker lists each with the reason. `kludge debug vscode [dir]` prints
the conversion as `[[launch]]` TOML.

## Which adapter runs

The VS Code type picks the adapter: `debugpy` or `python` runs
debugpy, `node` or `pwa-node` js-debug, `go` delve, `lldb` CodeLLDB,
`lldb-dap` or `cppdbg` lldb-dap. Keys kludge does not know
(`justMyCode`, `skipFiles`, `outFiles`, `sourceMap`, `buildFlags`) reach
the adapter unchanged. `console: integratedTerminal` runs in the debug
output instead and `preLaunchTask` is not run. There is no php or ruby
adapter.

## Run without debugging

In the `F5` picker `r` runs the entry as a plain process instead of
`Enter`'s debug: no adapter, no breakpoints, the same `pre_launch`,
`cwd` and env (your profile's `[env]`, then the entry's). Its command
line, stdout, stderr (red) and `exited N in 1.2s` land in the debug
console. `S-F5` kills it and `<leader> d r` runs it again. A run and a
debug session never overlap.

## If F5 only flashes

The terminal kept the key. VS Code's integrated terminal binds `F5` to
Start Debugging: add `"terminal.integrated.commandsToSkipShell":
["-workbench.action.debug.start"]` or turn on
`terminal.integrated.sendKeybindingsToShell`. Check your multiplexer's
bindings too. `<leader> d c` opens the same picker meanwhile. While a
launch is initializing or a session runs, `F5` says so on the status
line.

## Python: venv and debugpy

With no `python` in the configuration the program runs under, first
found: `python.defaultInterpreterPath` from `.vscode/settings.json`,
`$VIRTUAL_ENV/bin/python`, the project's `.venv/bin/python`,
`venv/bin/python`, then the pyenv version in `.python-version`;
`envFile` is read too. debugpy is looked up in `$KLUDGE_DEBUGPY_PYTHON`,
`~/.kludge/dap/python`, pipx, uv, the launch's own interpreter, then
VS Code's Python Debugger extension. With none, `F5` installs it
(`uv tool install debugpy`, else pipx, else a venv) and launches again.

## Node

js-debug starts `node`, `npm` or `tsx` from the `PATH` the session gives
what it spawns, your active profile's `[env]` part. For an `.nvmrc`
project, put that Node's `bin` first on `PATH` in the profile.

## Attach to a running program

An entry with `request = "attach"` connects to a program that is already
running and needs no `program`.

```toml
[[launch]]
name    = "uvicorn (attach)"
adapter = "debugpy"
request = "attach"
[launch.extra]
connect = { host = "localhost", port = 5678 }
justMyCode = false
```

Start the program with `python -m debugpy --listen 5678 app.py`, then
pick the entry.

## Attach the other way round

With `listen = { host, port }` instead, kludge waits and
the program connects (`python -m debugpy --connect localhost:5678
app.py`) after you pick the entry; the panel reads `attaching...` until
then. `S-F5` disconnects
and leaves the program running; `<leader> d r` attaches again.
`pathMappings` and `processId` go in `[launch.extra]` too.

## Debug several apps: debug sets

`kludge debug --set name --app api=./api:5678:debugpy --app
web=./web:9229:node` opens a session on the Editor with one workspace
per app (its own buffers and splits, the explorer at its root) and a
debugger attached to each program already listening on its port: start
Python with `python -m debugpy --listen 5678 app.py` and Node with
`node --inspect=9229 app.js`. The top row lists the apps, such as
`1 api [attached]  2 web [stopped]  3 worker [off]`.

`--entry api=app.py` (once per app; absolute, or relative to the app's
root) opens the front app on that file, coloured as `:e` opens it, so
`F9` sets a breakpoint at once. Without one the set opens on the
explorer at the app's root, a short note saying where the app is and
how to open a file, and the debug panel filling the rest: the console
with the app's output, and Variables beside it when there is room. The
console has the keys, so `f` zooms it, `/` searches it, and `Esc`
gives the keys to the explorer: open a file with `l` / `Enter` or
`:e <path>`, then `F9` (`<leader> d b`). An app still starting shows
`[waiting]` and the note reads `waiting for api to listen on
127.0.0.1:5678`.

## When an app ends

The program that started the apps can say one ended:
`kludge debug --set name --ended api --reason -` reads the reason on
stdin and hands it to the session that has the set open (exit 1 when
none has). The header reads `1 api [ended: <reason>]`, the panel and
the status line give the whole reason, and that app is not attached
again by itself; after a new launch, `<leader> d d` twice attaches it.

When it starts the app again, the launcher runs `kludge debug --set
name --relaunch --app api=<root>:<port>:debugpy` (the port may be a new
one, and `--entry` shows a file): the session drops `ended` and attaches
as soon as the port listens. `kludge debug --set name --close` ends the
session that holds the set and its window closes. Neither starts a
server or a window. Kludge lets go of a program's debug port whenever
it ends, is said to have ended, or nobody has the session open, so the
next run can listen on the same port.

## Work in a debug set

`<leader> w 1` to `9` switch to the Nth app, and `<leader> w n` /
`<leader> w p` to the next and previous one. `<leader> w l` lists the
apps first with their state, then your other workspaces dimmed; a set
only switches between its own apps, so `:wload` of another workspace is
refused until the session ends. When an app stops, its
workspace comes to the front at the line; if the front app is stopped
too, the status line says `also stopped: app at file:line` and
`<leader> d g` goes there. `<leader> d d` turns this app's debugger off
(the app keeps running, breakpoints kept) and on again. Breakpoints go
to the app whose root holds the file.

The console is the front app's, and its title names the app, such as
`api console`. Each app keeps its own output while it runs in the
background, so switching with `<leader> w 2` shows that app's output so
far. A program's output goes to the console, never the status line, so
a busy server does not hide what the status line says.

## Debug sets are remembered

`kludge debug --set name` alone opens the set again with the same apps,
on or off states and workspaces. Given `--app` values replace the list
for that run; an app left out keeps its workspace. A restarted app is
attached again by itself: its debugger shows `waiting` and retries
every second, backing off to five. Completions offer the sets and their
apps.

## Debug a project with Issei

`kludge debug --project acme` starts every app of the Issei project
`acme` itself (`issei launch` runs with no pane of its own) and debugs
them in one Editor tab; `--profile both` does the same for an Issei
profile. `--apps api,web` picks which apps run, `--debug-apps api` which
of them run under the debugger (the rest just run), `--env dit` the
environment and `--env-policy` what Issei does with an `.env` file it
finds. `<leader> d p` (or the palette's "Debug a project...") lists
Issei's projects, their apps and the profiles to pick from instead.
It needs Issei 5.0.0 or newer on `PATH`; without it the command says
so in one line and names `kludge debug --set ... --app ...`, which
attaches to apps you start yourself.

The tab is laid out like VS Code's debugger. The top row lists the
apps with their state, such as `acme  1 api [attached]  2 web [running]
3 worker [failed]`, and the step keys that fit (a key that does not fit
is left out whole). On the left, where the file tree would be, is the
debug column with Variables, Watch, Call Stack and Breakpoints, from
the start. Before any stop each part says what will fill it: Variables
"shown when an app stops at a breakpoint", Watch how to add an
expression, Call Stack "running" with every app and its state,
Breakpoints the ones set or how to set one. At a stop they fill in.
`<leader> d k` swaps the debug column for the file tree and back;
`<leader> e` shows the tree with the keys until you leave it. When the
apps are down the file tree is back. In a terminal under 100 columns
the code keeps its room: the column shows on the right only when an
app stops, and `<leader> d k` keeps it there while the apps run.
The bottom third of the screen is one panel across the whole
width with three tabs: OUTPUT (the programs' output from their first
line, before any debugger listens), DEBUG CONSOLE (the front app's
debugger and its REPL) and ISSEI (what Issei says about the launch).

`<leader> d t` gives the bottom panel the keys. There `o`, `c` and `i`
switch its tabs, `s` picks whose output OUTPUT shows - the front app,
each app in turn, or every app with each line tagged `[api]` - and `f`
zooms the panel to the whole screen. `=` / `-` make it taller or
shorter. OUTPUT is a viewer like any other: `/` searches, `v` and `y`
copy, `k` stops following new lines and `G` follows again.

An app that fails to start shows `[failed]`, OUTPUT turns to it with
its last lines, and the status line says why. When Issei itself refuses
the launch, the ISSEI tab comes forward with its reason.
`<leader> w 1` to `9` bring an app to the front: its debugger, its
console and its output.

`<leader> d q` stops the apps: Kludge asks Issei once to stop, Issei
stops them and puts the `.env` files back, and the status line says so
when it is done. Closing the tab or the session does the same.
`<leader> d l` leaves the apps running and closes the tab; `kludge
debug --project acme` (the same words) takes them back, with their
output so far, and attaches again. They keep running only while the
kludge server does.

## Debug the Rust inside a Python app

A Python app that loads a Rust extension (pyo3 / maturin) can be
debugged on both sides at once: debugpy for the Python and lldb-dap
attached to the same Python process for the Rust. When Issei (7.4 or
newer) finds the extension, `kludge debug --project` attaches both by
itself; in any debug set `<leader> d m` turns the Rust side on and off
for the front app. The header shows it: `1 api [attached + native]`.

Set breakpoints as usual: one in a `.rs` file (or `.c`, `.cpp`, `.h`)
goes to lldb-dap and waits until the extension loads, one in a `.py`
file goes to debugpy. A stop in Rust brings the app forward as
`[stopped: rust]`, and the stack, variables and step keys are lldb's
until `F5` continues. While Rust is stopped, Python is paused too, so
the Python side answers nothing and the console says `python is paused
while rust is stopped`. `<leader> d h` pauses Python; pressed again
while the app still runs, it pauses Rust.

When `rustc` is on the session's `PATH`, lldb-dap gets rustc's own
formatters (as `rust-lldb` does), so a `String` reads as its text and
a `Vec` as its items rather than raw pointers.

Turning it off (`<leader> d m`), the app ending or the set closing lets
go of the Rust side first and then of the Python one; neither stops
the app. `<leader> d q` while stopped in Rust lets lldb-dap go first
(the app runs on), then stops the apps. If lldb-dap itself goes away, Python debugging carries on and
the line says `<leader> d m` attaches it again. An extension built
without debug symbols is named once, with how to rebuild it
(`maturin develop`, not `--release`).

Kludge looks for lldb-dap in the debug config's `[native] adapter`,
then on `PATH`, the Command Line Tools / Xcode (`xcrun`, only when a
developer directory is set), Homebrew's `lldb` and `llvm`, then
`lldb-vscode` and versioned names such as `lldb-dap-18`. When none is
there and Homebrew is, the first Rust debug runs `brew install lldb`
once (about 470 MB download, 1.9 GB on disk with llvm), its output in
the console; `<leader> d m` while it runs cancels it. A failed or
cancelled install is not tried again by itself; `<leader> d m` tries
again. Without Homebrew the line says what to run: `xcode-select
--install` on macOS, your distribution's `lldb` package on Linux.
`[native] install = "ask"` waits for `<leader> d m`, `"off"` never
installs, and `[native] mode = "off"` leaves the Rust side to
`<leader> d m` alone.

Nothing is attached when it would raise a dialog. Each reason is one
line naming the fix, and Python debugging carries on in every case:
macOS developer mode off (`sudo DevToolsSecurity -enable`), a user in
neither `admin` nor `_developer`, Linux `kernel.yama.ptrace_scope` above
0, or a python protected by macOS (use one from uv, Homebrew or
python.org). `kludge debug --native-check` prints the same verdict
without attaching anything (`--json` for scripts).
