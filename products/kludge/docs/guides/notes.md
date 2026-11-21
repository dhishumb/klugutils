# Notes tab

A markdown notebook kept in kludge's database. Notes are searched by
words or by meaning, link to each other and to your code, and can also
live as files in a folder. Bring the tab forward with `<leader>
<leader> n`. Every key is in [keys.md](keys.md#notes); `?` opens on the
keys of the pane you are in.

## Switch between Notes and the DB view

The tab's top row reads `1 Notes | 2 DB`. Press `2` for the database
browser (see [db.md](db.md)), `1` to come back; `]` and `[` cycle the
two. They switch only while nothing is being typed: in a filter, a
prompt or the editor a digit is text. `3` to `9` still jump to other
kludge tabs.

## Write a note

In the list press `n`. With no templates the inline vim editor opens at
once; with templates a picker comes first (see
[Start from a template](#start-from-a-template)). Type the note: the
first `# Heading` line becomes its title. `:wq` (or `ZZ`) saves it and
closes, `:q!` discards. A save embeds the text for search; if that
fails the editor stays open with your text and says `not saved: embed
failed`. `:w` alone saves nothing: the note is saved when the editor
closes.

## Edit a note

Select it and press `e`, or focus the detail with `l` or `Enter` and
press `Enter` there. The editor is a full vim buffer. `Esc` in normal
mode closes it when nothing changed; an edited buffer stays open and
says so, so use `:wq` or `:q!`. `:export <path>` writes the text to a
file, `.md` added when the path has no extension.

## Read a note

`l` or `Enter` focuses the detail: the note rendered (headings, lists,
code blocks, tables) in a read-only vim viewer. Move with the usual
motions, `/` searches inside it, `v` or `V` then `y` copies, `Y` copies
the whole note. `r` flips between rendered and raw markdown; `h` at
column 0 or `Esc` goes back to the list.

## Read a note in another program

Press `O`: the note is written to a temporary `.md` and opened in
`[ui] markdown_viewer` (default `mdx`) in your terminal, kludge coming
back when it exits. With the viewer missing or the setting empty the OS
opener runs instead.

## Link one note to another

Type `[[Title]]` in the body, `[[Title#Heading]]` to land on a heading,
or `[[Title|alias]]` to show other text. Titles match in any case. In
the detail a link is cyan when the note exists and red when it does
not. Typing `[[` opens a list of note titles and workspace files:
`Tab` or `Down` moves, `Enter` completes and closes the `]]`, `Esc`
closes the list. In the detail, `f` or `gf` follows the link under the
cursor.

## Link a note to code

Write a file or a symbol between brackets: `[[src/main.rs]]`,
`[[file.rs#symbol]]`, or `[[repo:path#symbol]]` with the indexed repo's
name in front. After the `#` the list offers the file's symbols from the
code index. A target that looks like a file name and matches no note is
a code link; a note title always wins.

## Follow a link

From the list press `f` to follow the note's first link that resolves.
In the detail put the cursor on a link and press `f` or `gf` (the
nearest link on that line counts). A note opens at its heading; code
opens in the Editor tab at the line declaring the symbol. A link that
goes nowhere says why on the status line.

## See the notes that link here

From the list press `b` to focus the Links section under the detail. It
lists every line elsewhere that links to this note (`Alpha  L12: see
[[Beta]]`), then Related notes and Related code. `j` and `k` move,
`Enter` opens the linking note at that line, selects a related note, or
opens a code chunk in the Editor. `h`, `b` or `Esc` goes back.

## Load Related

Related shows the 8 nearest notes and 8 nearest code chunks by meaning.
It runs only while the embedder is in memory, so a fresh session reads
`related: embedder idle - press L to load`. Press `L`, wait a moment,
and Related fills in. Moving through the list never loads a model.

## See the link graph

Press `G` in the list: the note at the centre with its links out (`->`)
and links in (`<-`), two levels deep. `@` marks a repo hub note, `?` a
link to a note that does not exist, `#` code. `1`, `2` or `3` set the
depth, `j` and `k` move, `Enter` selects a note or opens a code row in
the Editor, `/` keeps the rows holding the text (`Enter` keeps it,
`Esc` clears it). `Esc`, `G` or `q` goes back.

## Find a note by words

Press `/` and type. This is full text over titles, bodies, tags and
categories, every word matched as a prefix, best match first with a
snippet on each row. `Enter` or `Esc` leaves the prompt and lists every
note again: the filter is not kept. On a store with no text index `/`
filters on the title only.

## Filter by tag or category

`t` filters by tag and `C` by category path (for example
`work/projects`). The list narrows as you type; `Backspace` erases;
`Enter` or `Esc` leaves the prompt and lists every note again.

## Search notes by meaning

Press `s`, type the question, press `Enter`. The list shows the nearest
notes first and the title says `(N hits)`; `Up` and `Down` walk the
hits (`j` and `k` are text in the prompt), `Esc` goes back. It needs
the embedder; a failure shows its reason in the title, never `0 hits`.
For notes and code together use the workspace search modal
(`<leader> f`, then `Tab` to Vector).

## Pin a note

`P` pins or unpins the selected note. Pinned notes sort first, then by
category and update time.

## Trash a note and restore it

`d` moves the selected note to the trash at once, with no confirm. `T`
opens the trash, newest first: `r` or `Enter` restores a note, `x`
deletes it for good after a `y`. `Esc`, `T` or `q` goes back. Trashed
notes are skipped by search and Related, and purged after 30 days:
`[notes] trash_days = 30` (`0` never purges).

## Start from a template

Put notes in the category named by `[notes] templates` (default
`templates`). With any present, `n` opens a picker: `(blank)`, the
built-in `decision`, then your templates; `j` and `k` move, `Enter`
creates the note, `Esc` cancels. In a template `{{date}}`, `{{time}}`
and `{{title}}` expand to `YYYY-MM-DD`, `HH:MM` and the title. A
template titled `Meeting {{date}}` names the new note; otherwise it
starts as `Untitled`. Its tags carry over, its category does not.

## Write a decision note

Choose `decision` in the template picker: sections Context, Options
considered, Decision, Consequences and Links, tagged `decision` and
filed under `[notes] decisions_category` (default `decisions`). A
template of yours titled `decision` replaces it. From code, `<leader> t
d` in the Editor opens one with the symbol under the cursor linked, and
`<leader> t n` lists the notes linking that symbol.

## Open today's daily note

Press `<leader> d` in the list. It opens the note titled `YYYY-MM-DD`
in the `Daily` category, creating it from the template titled `daily`
(empty when there is none). Save with `:wq`; closing it untouched saves
nothing.

## Import a folder of markdown

In the list press `I`, type the folder (`~` works), press `Enter`. Or
from a shell
`kludge notes import <dir> [--category-from-path] [--dry-run]`:

```sh
kludge notes import ~/vault --category-from-path
kludge notes import ~/vault --dry-run    # plan and report, write nothing
```

The key always takes the category from the folder path. A re-import
updates the same notes and skips unchanged ones, never duplicating. One
line per file is reported, then a summary.

## What an import reads

Every `.md`, `.markdown` and `.txt` under the folder becomes a note
(hidden folders such as `.obsidian/` are skipped). The title comes from
front matter, else the first `# ` heading, else the file name. Tags and
`pinned` come from front matter, `[[links]]` are kept, and images with
relative paths are stored as attachments.

## Export notes

`E` asks for a directory and writes every note as `<slug>.md` there.
`:export <path>` in the editor writes just that note.

## Keep notes as files with the vault

Set `[notes] vault = "~/notes"` and every note is also a file,
`<vault>/<category>/<slug>.md`, its front matter holding an `id`. The
sync runs both ways after each save and whenever a file changes. A
changed note rewrites its file, a changed file updates its note, a
file moved to another folder keeps its note and changes its category,
a new file becomes a note. `R` in the list forces a sync.

## When a note and its file both changed

Both are kept: the file's text becomes a new note `<title> (disk)`,
flagged `!` and tagged `conflict`, and the note's text is written back
to the file. A deleted file trashes an unchanged note; a deleted note
moves its file to `<vault>/.trash/`. A vault folder that has vanished
syncs nothing.

## Front matter

A block at the top of the body, `key: value` lines, no nesting:

```markdown
---
title: My Note
category: work/projects/X
tags: [urgent, side-project]
pinned: true
---
```

Front matter wins over the first `# Title` line; an empty value clears the
field.

## Categories

`category: work/projects/X` files a note under a slash-delimited path.
The list shows it as a `[work/projects/X]` prefix and sorts notes so a
category clusters together. `C` filters on the path.

## Images

A note shows its images under the text. They arrive with a folder
import (`I`), which stores each relative image as an attachment and
rewrites the reference to `![alt](kludge://image/<id>)`. To move one,
edit the note and move that line, which must stand alone. To remove one
press `a` in the list, then the digit of the attachment (`0` is the
first); any other key cancels. Images up to 8 MB are kept.

## Repo hub notes

Each indexed repo gets a generated note `repo: <name>` (category
`repos`, shown with `@`): languages, layout, entry points, dependencies
and its decision notes. Everything from its `## Notes` heading down is
yours and kept; everything above is rewritten by the next index run or
by `R` in the list. A repo no longer indexed keeps its note.

## Notes from the command line

```sh
kludge notes ls [--category c] [-n 20]      # newest first
kludge notes show <title|id> [--raw]        # a note rendered
kludge notes search <query|-> [--related]   # words or meaning; - reads stdin
kludge notes daily                          # today's note, or its template
kludge notes links <title>                  # backlinks and code links
kludge notes add --title <t> [--template <name>] [--link <l>]... \
    [--tag <t>]... [--category <c>] [--body-file <f>|-]
```

`ls`, `show`, `search`, `daily` and `links` only read. Every verb takes
`--json` and exits 0, 1 or 2. `add` prints the new note's id; with
`--template decision --link kludge:crates/x/src/lib.rs#run` it makes a
decision note with that code link, and `--body-file` (`-` for stdin)
replaces the template's text. If the vector side fails, `search`
falls back to text matches and says so on stderr.

## Notes settings

| Setting | Default | Meaning |
| --- | --- | --- |
| `[notes] vault` | empty (off) | A folder kept in step with the notes, one `.md` per note |
| `[notes] templates` | `templates` | The category whose notes are templates |
| `[notes] decisions_category` | `decisions` | Where decision notes are filed |
| `[notes] trash_days` | `30` | Trashed notes older than this are purged at start; `0` never |
| `[ui] markdown_viewer` | `mdx` | What `O` opens a note in |
