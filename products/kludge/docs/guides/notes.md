# Notes tab

Vector- and full-text-searchable markdown notebook backed by the
embedded store (`~/.kludge/kludge.db`). Each note is one row in the
`notes/items` vector table (and in the store's full-text index)
with payload `{ title, body_md, tags, pinned, category,
attachments, created_at, updated_at }`. Notes are addressable by
title via wiki-style `[[Title]]` links, surfacing as inline jumps
in the body and as a backlinks footer in the detail pane.

The Notes tab is an addon: compile gate `tab-notes` on
`kludge-core` (default-on); drop with `--no-default-features`.

## Two views: Notes | DB

The tab's top row reads `1 Notes | 2 DB`. `2` shows the **DB browser**
(the embedded store's tables, rows, sizes, deletes and compaction -
see [db.md](db.md#the-db-view-inside-the-notes-tab)) and `1` comes back
to the notes; `]` / `[` cycle the two - the Cloud tab's `1` `2` `3`
pattern. They only switch when nothing is being typed: in a filter, a
search prompt or the note editor a digit is text. `3`..`9` still jump
kludge tabs. (Before v3.18 the keys were `H` / `L`, which never worked
in a real terminal: it sends `L` with Shift held, and the check wanted
no modifier.) `?` opens on **Here: <mode>** (or **Here:
<pane>**), the keys of where you are, with `1 / 2` and `] / [` listed. The DB view keeps its own keys, footer and `?` help. A
build with `tab-notes` but not `tab-db` has no header and no DB view.

## Browse / edit

| Key             | Action                                                  |
| --------------- | ------------------------------------------------------- |
| `j` / `k`       | Move cursor in the list                                 |
| `n`             | New note (inline editor; first `# Heading` line becomes the title); with templates, a picker first |
| `e`             | Edit selected note                                       |
| `d`             | Move the note to the trash (`T` restores)               |
| `T`             | The trash                                               |
| `R`             | Reload from store (and sync the vault)                  |
| `b`             | Focus the Links section (from the list)                 |
| `G`             | The link graph (`End` is the list's bottom)             |
| `L`             | Load the embedder for Related                           |
| `I`             | Import a folder of markdown                             |
| `<leader> d`    | Today's daily note                                      |
| `1` / `2`, `]` / `[` | The Notes / DB view; cycle them                     |
| `/`             | Substring filter on title                               |
| `t`             | Tag-filter prompt (substring on any tag)                |
| `C`             | Category-filter prompt (slash-delimited path)           |
| `s`             | Vector search prompt                                     |
| `P`             | Toggle pin (`*` marker) — pinned notes sort to top              |
| `f`             | Follow a link: the first that resolves (list), the one under the cursor (detail; `gf` too) |
| `r`             | The detail: raw markdown / rendered (the default)       |
| `O`             | Open the note (written to a temp `.md`) in `[ui] markdown_viewer` (default `mdx`), which runs in your terminal - kludge comes back when it exits; missing or empty, the OS opener |
| `E`             | Bulk-export every note as `<slug>.md` to a typed dir    |
| `i`             | Attach image (≤ 8MB; decoded for format + dims)         |
| `da`            | Detach chord — `0`-`9` removes the Nth attachment       |

The detail pane renders the note's markdown (headings, lists, quotes,
highlighted code blocks, tables; `[[links]]` cyan when the note exists,
red when not) and is a read-only vim viewer once focused (`l`): `V j y`
copies rendered rows. `r` shows the raw text and back.

Edit mode uses the standard `kludge_buffer::Buffer` (vim modes,
`:wq` / `ZZ` to save, `:q!` / `ZQ` to discard).

## Links

`[[Title]]` in the body renders cyan + underlined in the detail pane
when the title resolves to an existing note; red when not. Resolution
is case-insensitive (`[[alpha]]` reaches `Alpha`). The forms:

| Link | Goes to |
| --- | --- |
| `[[Title]]` | the note |
| `[[Title#Heading]]` | the note, the detail's cursor on the heading |
| `[[Title\|alias]]` | the note (the alias is the text you meant to show; `[[Title#Heading\|alias]]` works too) |
| `[[path/to/file.rs]]` | the file in the Editor - from the workspace root (the session's directory), or the one workspace file ending in that path |
| `[[file.rs#fn_name]]` | the file at the line declaring `fn_name` (`fn` / `struct` / `enum` / `trait` / `type` / `const` / `class` / `def` / `function` / `interface` ...), else the first line naming it |

| `[[repo:path#symbol]]` | the same in the named repo (`kludge:crates/kludge-dap/src/manager.rs#run_actor`): through the code index's symbol table (`!index` / `kludge kg index`), the path matched by its end; the repo is the indexed root's last segment |

A note title always wins; a target that looks like a file name (an
extension after the last dot, no spaces) and matches no note is a code
link. The `repo:` prefix is optional (a prefix before the first `/`
ending in `:`, with no `.` or space - a title like `Decision: x` is
still a title). A code link resolves through the code index's symbols
first, the workspace file scan when the file isn't indexed. After `#`
on a code link the `[[` autocomplete lists the file's symbols from the
index.

Every code link is also kept in the `notes/code_links` table (rebuilt
whenever the notes change), which the Editor reads: `<leader> t n`
there lists the notes linking the code under the cursor. `f` from the list follows the first link that resolves; `f` (or
`gf`, vim's "go to file") in the detail follows the link under the
cursor - or the nearest one on that line. A link that goes nowhere says
why in the status (`no note titled X`, `no file x.rs`).

**Autocomplete.** Typing `[[` in the note editor (insert mode) lists
note titles and workspace files, narrowing as you type: `Tab` / `Down`
next, `S-Tab` / `Up` previous, `Enter` puts the pick in and closes the
link with `]]` (stepping over a `]]` already there), `Esc` closes the
list and stays in insert mode. The completion replaces the typed text
as one edit (it is not undone separately by `u`).

## The Links section: backlinks and Related

Under the detail, the **Links** section lists every line elsewhere that
links to this note - `Alpha  L12: see [[Beta]] ...` - and then
**Related**: the 8 notes and the 8 code chunks (from the coder index,
`!index`) nearest this note by embedding, with their similarity. A
code row names the symbol the chunk is (part of) - `method
UserRepo.find  app/users.py:10-24` - and reads `path:start-end` for a
chunk that is no symbol (a markdown or config window).
`b` (from the list) focuses it; `j` / `k`
move, `Enter` opens (a backlink: the source note with the cursor on the
linking line; a related note: selected in the list; a code chunk: the
Editor at its first line), `h` / `Esc` go back.

Related refreshes a quarter-second after the cursor settles on a note,
on a worker, and only while the embedder is resident - moving through
the list never loads a model. Otherwise the section reads `related:
embedder idle - press L to load`; `L` loads it (the bundled model) and
Related appears once it is in memory. A disabled embedder says so.

## The graph

`G` (from the list) shows the note's neighbourhood as an indented tree,
two levels deep (`1` / `2` / `3` set the depth): the note in the centre
(`* `), its links out (`-> `) and in (`<- `), and theirs, each with
`(out N, in M)`. `@ ` is a repo hub note, `? ` a link to a note that
doesn't exist (`(missing)`), and `# ` code - a `[[repo:path#symbol]]`
target (`(line N)`, or `(not in the index)`), with its `uses`
neighbours from the code index one level below it (`(uses)` / `(used
by)`, ten each). `j` / `k` move, `Enter` selects a note in the list or
opens a `#` row in the Editor at its line, `/` filters (rows whose
title holds the text, and the rows leading to them; `Enter` keeps it,
`Esc` clears), `Esc` / `G` go back. A terminal can't draw a force
graph; this is the part of one you navigate by.

## Decision notes

`n` offers `decision` first (after `(blank)`): the built-in decision
template -

```
# {{title}}

## Context

## Options considered

## Decision

## Consequences

## Links
{{links}}
```

- tagged `decision`, filed under `[notes] decisions_category`
(`decisions`). A template of yours titled `decision` (in the templates
category) replaces the built-in. `{{links}}` expands to the code links
the note is made for: the Editor's `<leader> t d` fills in the symbol
under its cursor (and tags `repo:<name>`); from the command line:

```
kludge notes add --title "Decision: one actor per adapter" \
    --template decision --link kludge:crates/kludge-dap/src/manager.rs#run_actor
```

`kludge notes add --title <t> [--template <name>] [--link <l>]...
[--tag <t>]... [--category <c>] [--body-file <f>|-]` makes one note
and prints its id; `--body-file` replaces the template's text (`-`
reads stdin; links the body lacks go under `## Links`). Through the
server when one runs (its resident model embeds), else the store
directly.

## Repo hub notes

After an index run (`!index`, `kludge kg index`, the upgrade pass, a
branch change) each indexed repo has a generated note, `repo: <name>`
(category `repos`, tags `repo:<name>` and `generated`, `@ ` in the list
and the graph): its languages, layout, entry points, dependencies
(`depends on: [[repo: web]]` for another indexed repo the manifest
names) and decisions (every note tagged `decision` and `repo:<name>`,
newest first). Everything from its `## Notes` heading on is yours and
kept across runs; **everything above it is rewritten** by the next run
- an edit there, in the tab or in the vault file (whose front matter
says `generated: true`), is overwritten. A repo that is no longer
indexed leaves its note as it was.

## Trash

`d` moves a note to the trash (the `notes/trash` table; its vector row
is deleted, so search and Related skip it). `T` lists the trash, newest
first: `r` / `Enter` restores (re-embedded), `x` purges for good (`y`
confirms), `Esc` back. `[notes] trash_days = 30` purges notes trashed
longer ago than that when the tab starts (`0` = never).

## Templates and the daily note

`[notes] templates = "templates"` names a category whose notes are
templates (sub-categories count). `n` opens a picker: `(blank)` first,
then `decision` (built in, unless you have your own - see Decision
notes), then each template; `Enter` opens a new note made from
it. `{{date}}` (`YYYY-MM-DD`), `{{time}}` (`HH:MM`) and `{{title}}`
expand, in local time. A template whose title holds a placeholder
(`Meeting {{date}}`) names the new note; otherwise it starts
`Untitled`. Its tags carry over; its category does not.

`<leader> d` opens today's note - title `YYYY-MM-DD`, category `Daily`
- in the editor: the existing one, or a new one from the template
titled `daily` (empty when there is none). A new one is saved with
`:wq` like any note (closing it untouched saves nothing).

## Import a folder

`kludge notes import <dir> [--category-from-path] [--dry-run]`, or `I`
in the list (a path prompt; `~` and paths relative to the session's
directory work; always with the category from the folder path). Every
`.md` / `.markdown` / `.txt` under the folder (hidden entries such as
`.obsidian/` skipped) becomes a note:

- the title from front matter, else the first `# ` heading (dropped
  from the body), else the file name; a `.txt` is all body;
- the category from front matter, else - with `--category-from-path` -
  the folder path relative to the root (`a/b/c`);
- tags and pinned from front matter;
- images referenced by a relative path (`![alt](res/x.png)`, `%20`
  escapes decoded) are stored as attachments and the reference becomes
  `kludge://image/<id>`; a missing one stays as written, with a warning;
- `[[links]]` are kept as written;
- created / updated from the file's times.

The note remembers its file, so a re-import updates the notes from the
same files instead of adding copies, and skips unchanged ones. The
report, one line per file, then the summary:

```
  + Work/Projects/Plan.md -> The plan [Work/Projects]
  ~ Ideas.md -> Ideas
  - Work/empty.md: empty file
  ! Work/Projects/Plan.md: image res/missing.png not found
import /Users/me/export: 1 added, 1 updated, 1 skipped, 1 warning(s), 2 other file(s) ignored (54 ms; embedding 310 ms)
```

`--dry-run` plans and reports, writing nothing (no embedding either).
The CLI writes the store directly whether a server runs or not; a running
session shows the notes after `R`. Measured: 1,000 notes in 167 ms
without embedding (debug build).

## The vault folder

`[notes] vault = "~/notes"` (empty = off) keeps every note as a file
too, `<vault>/<category>/<slug>.md`:

```markdown
---
id: 3f2a9c1b0d4e5f60
title: Groceries
tags: [home]
category: home/lists
updated: 2026-10-09T12:00:00Z
---

milk
```

The sync goes both ways, on one worker thread per vault (shared by
every session; none until a vault is set), after every save in kludge
and on every change the file watcher sees (debounced). It compares each
side with how it looked at the last sync:

| note | file | the sync |
| --- | --- | --- |
| changed | unchanged | rewrites the file (moves it on a rename / category change) |
| unchanged | changed | updates the note from the file |
| changed | changed | a conflict: both kept - the file's text becomes a new note `<title> (disk)`, flagged `!` in the list and tagged `conflict`, and the note's text is written to the file |
| unchanged | deleted | trashes the note |
| edited since | deleted | writes the file again |
| deleted / trashed | there | moves the file to `<vault>/.trash/` |
| - | new file | a new note (category from its folder) |

A file moved to another folder keeps its note (by the `id` in its front
matter) and the note takes the folder as its category. A vault folder
that has disappeared syncs nothing (it never trashes every note). The
sync's status line (`vault: 2 written, 1 updated from disk`) shows in
the tab.

## Front-matter

Optional YAML-lite block at the top of the body. Strict parser:
`key: value`, no nesting. Round-trips through the inline editor;
empty values clear the field.

```markdown
---
title: My Note
category: work/projects/X
tags: [urgent, side-project]
pinned: true
---

Body starts here…
```

When front-matter is present it wins over the inferred `# Title`
line.

## Categories

`category: work/projects/X` assigns a slash-delimited path. Notes
sort in the list as `(pinned, category, updated_at)` so
same-category entries cluster together. The category renders as
a `[work/projects/X]` magenta prefix on each list row. `C` opens
a substring filter against the path.

## Image attachments

`i` prompts for a file path. The bytes (≤ 8MB) are stored under
the sibling KV table `notes/images` keyed by a truncated sha256
of the contents; metadata (id, kind, alt, width, height,
bytes_len) goes onto the note's `attachments` field. A standard
markdown reference `![alt](kludge://image/<id>)` is appended to
the body — kludge parses these in `render_detail` and stacks each
image in its own sub-rect (10 rows for the image + 1 row caption
with alt · WxH · KB · mime).

To **reposition** an image, edit the note (`e`) and move the
`![...](kludge://image/...)` line anywhere in the body. The line
must stand alone (leading whitespace tolerated) — mid-paragraph
refs fall through to plain text since `ratatui-image` can't share
a Paragraph with text.

`da` opens a digit prompt; pressing `0`-`9` removes the Nth
attachment from the focused note (strips the matching body ref
+ drops the cached protocol). Bytes stay in `notes/images` for
now; a future GC sweep can clean orphans.

## Search

| Key   | Mode                                                  |
| ----- | ----------------------------------------------------- |
| `/`   | Substring on title (cheap, local)                     |
| `t`   | Tag substring                                         |
| `C`   | Category substring                                    |
| `s`   | Vector search — type the query, `Enter` embeds it via the configured embedder and ranks by cosine similarity against `notes/items` (`Up` / `Down` move through the hits; `j` / `k` are query text) |

Vector search needs the embedder (`[router.embeddings]`). Until `Enter`
has run the query the title reads `search <q> (Enter searches)`; after
it, `(N hits)` - or `(failed: <reason>)` with the same reason in the
status line when the embed or the store failed (a disabled embedder, a
timeout, notes embedded at another dimension: both dimensions named).
A failure is never shown as `0 hits`.

A save whose embed fails keeps the editor open with your text, still
unsaved: the status says `not saved: embed failed - <reason>; text
kept`; fix the embedder and `:wq` again, or `:q!` to discard.

For code and notes together, the workspace search modal's **Vector**
mode (`<leader> f`, `Tab` twice) searches every indexed root's chunks
and every note by meaning.

## Persistence

Everything (notes, attachments, vector embeddings) lives in
`~/.kludge/kludge.db` via the shared `kludge-storage` SQLite
backend (a pre-1.0 sled store is converted only by v6.0.1's
`kludge migrate-sled`: this build refuses to start over one - see
[db.md](db.md#upgrading-from-3x-the-migration-and-its-backup)). No notes-tab-specific schema versioning: the
payload is serde-versioned with `#[serde(default)]` on each
field so old rows load cleanly when the schema grows.

Tables: `notes/items` (the notes: id + embedding + the note as JSON,
including `source_path` for an imported note and `conflict` for a vault
`(disk)` copy), `notes/images` (attachment bytes), `notes/trash`
(trashed notes, with when) and `notes/vault` (the vault sync's record
per note: path, file hash, `updated_at`, title, category - keyed by the
vault folder, so pointing `[notes] vault` elsewhere starts fresh).
