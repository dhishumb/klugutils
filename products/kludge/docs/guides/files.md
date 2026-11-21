# Files tab

A yazi-style three-pane file explorer: the parent directory, the
current directory (the focused pane) and a preview of whatever the
cursor is on. Bring it forward with `<leader> <leader> f`. Every key is
in [keys.md](keys.md#files); `?` in the tab opens on the keys of the
state you are in.

## Browsing and previewing

Move with `j` / `k`, go into a directory with `l` (or `Enter`), back up
to the parent with `h`. `gg` / `G` jump to the first / last entry, `g.`
to the root of the git repo you are in, `gh` to your home directory (`~`
is the shell's process popup), and `-` back to the directory you were
in before. Hidden entries (a name starting with `.`) are off; `.` shows
them, and the middle pane's title ends in `+hidden` while they are
shown.

The right pane previews the entry under the cursor:

| Entry | Preview |
| --- | --- |
| Text | Its contents, syntax-highlighted |
| Markdown (`.md`, `.markdown`, `README`) | Rendered: headings, wrapped paragraphs, lists and `[x]` boxes, quotes, highlighted code blocks, tables, links as `text (url)` |
| Directory | Its listing |
| Image (`png jpg jpeg gif webp bmp`), SVG | Drawn inline (needs a terminal with an inline-graphics protocol: Kitty, Ghostty, WezTerm, iTerm2; zellij and tmux often block them, and kludge says so) |
| PDF, Office, OpenDocument, iWork, RTF | A `[<kind>]` card - press `o` to open it |
| Anything else binary | `[binary \| N bytes]` |

To read or copy from a text preview, press `]`: the preview becomes a
read-only vim viewer (motions, `/` search, `v` / `V` then `y` to copy,
`Y` for the whole file). On a markdown file `r` flips between the
rendered and the raw text. `[`, `Esc` or `h` at column 0 goes back to
the listing. `]` does nothing on an image, a directory or a binary.

A symlink lists with an `@` after its name (`docs@`, `build/@` for a
link to a directory, which browses like one) and its preview's title
starts with `-> <target>`; `L` follows it to its target.

The listing and the preview follow the disk: when another program adds,
removes or renames a file in the directory shown, or rewrites the file
being previewed, the tab updates within a second and the cursor stays
on the same entry. `R` re-reads by hand (a file's content changing does
not re-sort a modified / size sort until then).

## Opening a file

`Enter` or `l` (or `E`) opens the file under the cursor as a buffer in
the Editor tab, which comes forward: the usual path. `I` edits it right
here in the preview pane instead (see [The inline edit](#the-inline-edit-i)),
good for a quick change without leaving the listing. `Y` copies the
entry's full path to the clipboard.

### In another program

`e` suspends kludge and runs `$VISUAL`, else `$EDITOR`, else `vi` on the
file; kludge comes back when it exits. `o` hands the entry to the OS
default app - `open` on macOS, `xdg-open` on Linux: the way to a PDF,
an Office file, a video or an image in a real viewer.

### A markdown viewer

`O` on a markdown file opens it in `[ui] markdown_viewer` (default
`mdx`) in your terminal, kludge coming back when it exits. With the
viewer missing or the setting empty it uses the OS opener (`open -a
Typora` reaches a GUI app), and the status line says `mdx not found:
opened with open`.

## Marks and bulk file operations

Every file operation works on the **marked** entries, or on the entry
under the cursor when nothing is marked. `m` toggles the mark and steps
down, so a run is `m m m`; `M` marks every entry in the directory (again
unmarks them) and `u` clears the marks. Marked entries show a `*`.

### Copy and move

`y` yanks (copies) the entries and `x` cuts them; go to the target
directory and `p` pastes. A name already there gets a unique one
(`foo.txt`, `foo (1).txt`, ...).

### Trash and delete

`dd` (or `D`) asks once, naming the count (`3 items ? (y/n)`), and `y`
moves them to the trash: on macOS `~/.Trash` (through the `trash`
command when it is on `PATH`, so Finder's "put back" works), elsewhere
the XDG trash (`~/.local/share/Trash`). With `[files] trash = false` it
deletes them instead. `X` deletes for good: type `yes` and `Enter`;
anything else keeps them.

### Create and measure

`a` asks for a name; end it with `/` for a directory. `z` counts the
size of the entry (or the marked ones) on a worker; the row shows the
running total and then the final one (`d/  12.4M`), and `Esc` stops a
count in flight.

## Bulk rename

Mark the entries to rename, then press `r`. Their names open in a
scratch vim buffer in the preview pane, one per line. Edit them with any
vim keys - `:s`, visual block, macros - then `:wq` to rename every
changed line, or `:q!` (or `Esc` on an unchanged buffer) to cancel.

Before anything moves, kludge refuses a deleted or added line, an empty
name, a name with a `/`, a name given twice, and a name that already
exists and is not one of the entries being renamed; the buffer stays
open with the reason. Swaps (`a` <-> `b`) work: everything moves to a
temporary name first. With nothing marked, `r` renames the one entry
under the cursor in a prompt.

## Filter, sort and bookmarks

**Filter:** `f` opens a prompt at the bottom of the listing; type to
keep only the names that contain the text (any case), `Up` / `Down`
to move through what is left. `Enter` keeps the filter and gives the
keys back to the listing; `Esc` drops it, and so does `Esc` in the
listing later. `Backspace` on an empty filter leaves the prompt.

**Sort:** `s` cycles name -> modified (newest first) -> size (largest
first) -> extension, and `S` reverses it; directories always come
first. The listing's bottom border shows both, e.g. `[size rev]  f:rs
3/40`. `[files] sort` sets the sort a new tab starts with.

**Bookmarks:** `b` then a letter bookmarks the current directory; `'`
then the letter jumps back to it. `'` alone lists the bookmarks in the
preview pane (a letter jumps, `Esc` closes). Bookmarks are yours, not a
session's: every session sees the same set. (`m` is the entry mark, so
a bookmark is `b`, not vim's `m`.)

## The inline edit (`I`)

`I` on a text file turns the preview pane into a full vim buffer - the
same keys as the Editor tab (counts, operators, text objects, `.`, `U`
to redo), minus folding. `:w` saves, `:wq` (or `ZZ`) saves and closes,
`:q!` (or `ZQ`) throws the changes away, and `Esc` in normal mode
closes a buffer with nothing unsaved; with unsaved changes it stays open
and says so. `:open` saves and hands the file to `$EDITOR`, and
`:e <path>` closes the edit and opens that path in the Editor tab (which
is also where splits and other buffers live).

While it is open every key goes to the buffer - `q`, `i`, `Tab` and the
digits are vim keys there - and `F1`, `F3` and `F4` still work. If the
file is also open in the Editor tab or another session, both edit the
same text. A language server for the file's type gives diagnostics and
`gd` (go to definition) here too.

## Finding text

`/` greps the text under the current directory through `fzf` (with
`rg` when it is installed, else `grep`): kludge suspends, you pick a
line, and the tab goes to that file with the cursor on it. It needs
`fzf` on `PATH` (without it the key does nothing). To find a file by
name, or to search a whole project, use the workspace search
(`<leader> f` or `F3`; see [search.md](search.md)).
