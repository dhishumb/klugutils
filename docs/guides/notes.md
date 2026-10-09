# Notes tab

Vector-searchable markdown notebook backed by the embedded
LanceDB. Each note is one row in the `notes/items` vector table
with payload `{ title, body_md, tags, pinned, category,
attachments, created_at, updated_at }`. Notes are addressable by
title via wiki-style `[[Title]]` links, surfacing as inline jumps
in the body and as a backlinks footer in the detail pane.

The Notes tab is an addon: compile gate `tab-notes` on
`kludge-core` (default-on); drop with `--no-default-features`.

## Two views: Notes | DB

The tab's top row reads `1 Notes | 2 DB`. `2` shows the **DB browser**
(the embedded LanceDB's tables, rows, sizes, deletes and compaction -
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
| `n`             | New note (inline editor; first `# Heading` line becomes the title) |
| `e`             | Edit selected note                                       |
| `d`             | Delete (`y/N` confirm)                                  |
| `R`             | Reload from store                                       |
| `1` / `2`, `]` / `[` | The Notes / DB view; cycle them                     |
| `/`             | Substring filter on title                               |
| `t`             | Tag-filter prompt (substring on any tag)                |
| `C`             | Category-filter prompt (slash-delimited path)           |
| `s`             | Vector search prompt                                     |
| `P`             | Toggle pin (`*` marker) — pinned notes sort to top              |
| `f`             | Follow the first `[[wiki-link]]` in the focused body    |
| `r`             | The detail: raw markdown / rendered (the default)       |
| `O`             | Open the note (written to a temp `.md`) in `[ui] markdown_viewer` (default `mdx`); missing or empty, the OS opener |
| `E`             | Bulk-export every note as `<slug>.md` to a typed dir    |
| `i`             | Attach image (≤ 8MB; decoded for format + dims)         |
| `da`            | Detach chord — `0`-`9` removes the Nth attachment       |

The detail pane renders the note's markdown (headings, lists, quotes,
highlighted code blocks, tables; `[[links]]` cyan when the note exists,
red when not) and is a read-only vim viewer once focused (`l`): `V j y`
copies rendered rows. `r` shows the raw text and back.

Edit mode uses the standard `kludge_buffer::Buffer` (vim modes,
`:wq` / `ZZ` to save, `:q!` / `ZQ` to discard).

## Wiki links + backlinks

`[[Title]]` in the body renders cyan + underlined in the detail
pane when the title resolves to an existing note; red when not.
Resolution is case-insensitive (`[[alpha]]` reaches `Alpha`).

The detail pane shows an `<- backlinks (N)` footer listing every
note that mentions the focused one. The index is built in the
same `reload()` pass that populates the detail cache, so opening
a note shows its backlinks instantly. Repeated `[[Same]]` mentions
within the same source count once.

The footer is visible only when the focused note has at least
one inbound link. To jump to a source, switch focus to the list
pane (`h` / `<leader>`-based pane nav) and select it; the
underlined cyan rendering is a hint, not a clickable target.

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
| `s`   | Vector search — embeds the query via the configured embedder and ranks by cosine similarity against `notes/items` |

Vector search needs the embedder to be configured (`[router.embeddings]`).
If it's `disabled`, `s` shows an "embedder off" status hint and falls
back to substring on title + body.

## Persistence

Everything (notes, attachments, vector embeddings) lives in
`~/.kludge/lance/` via the shared `kludge-storage` LanceDB
backend. Migration from sled (pre-1.0) lands via `kludge
migrate-sled`. No notes-tab-specific schema versioning: the
payload is serde-versioned with `#[serde(default)]` on each
field so old rows load cleanly when the schema grows.
