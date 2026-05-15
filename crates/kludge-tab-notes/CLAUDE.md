# kludge-tab-notes — Notes tab

Markdown notes persisted as rows in the LanceDB vector table
`notes/items`. Each row's payload_json is `{ title, body_md, tags,
created_at, updated_at }`; on save the editor re-embeds `title +
"\n" + body` via the shared `EmbeddingClient` and upserts.

Gated by the `tab-notes` cargo feature on `kludge-core`
(default-on).

## Edit flow

Inline `kludge_buffer::Buffer` popup via
`Buffer::scratch_host_persisted`. New / edit operates on an
in-memory scratch buffer; on `EditOutcome::Quit { force: false }`
the tab reads `Buffer::text()`, parses `# Title` out of the first
line, embeds the combined text, and upserts directly via
`vec.upsert`. No on-disk scratchpad.

`force: true` discards.

## Caching

`reload()` builds both `notes: Vec<NoteSummary>` and `details:
HashMap<String, NotePayload>` from the same `vec.list` call.
`refresh_detail` on cursor move is a HashMap lookup by id, not a
re-scan of the full table.

## Keybindings (browse mode)

| Key | Action                                        |
| --- | --------------------------------------------- |
| `j`/`k` | Move cursor in the list                   |
| `n` | New note (inline editor)                      |
| `e` | Edit selected note (inline editor)            |
| `d` | Delete selected note (`y/N` confirm)          |
| `/` | Filter prompt (substring on title)            |
| `s` | Vector search prompt ("**s**earch")           |
| `R` | Reload from store                             |

Vector search is bound to `s` (not `\\`) because the global
chat-toggle owns `\\` and Notes browse mode doesn't capture input.
Modal contexts (filter, editing, delete confirm) capture every key
via `Tab::captures_input`, so global shortcuts are inert inside
them.

## Image attachments

`i` (browse or detail) prompts for an image file path; on Enter
the file is read (≤ 8MB), decoded via `image` to confirm format
and dimensions, sha256-hashed, and the raw bytes get stored under
the sibling KV table `notes/images` keyed by the truncated digest.
A `NoteAttachment` entry (id · kind · alt · width · height ·
bytes_len) is appended to the note's payload; the row is re-
upserted to the vector store with a fresh embedding.

The detail pane renders thumbnails in a horizontal-ish strip at
the bottom: each attachment gets up to 8 rows for the image
(rendered via `ratatui-image`'s `StatefulImage`) plus a one-line
caption (alt · WxH · KB · mime). Decoded `StatefulProtocol`s are
cached on the tab in `image_cache: HashMap<id, StatefulProtocol>`
so we don't re-decode every frame. The `Picker` is shared with
the Explorer tab via a clone at `App::new` time.

`da` (detail-pane chord) opens a digit prompt; pressing `0`-`9`
removes the Nth attachment from the focused note and drops its
cached protocol. The bytes stay in `notes/images` for now —
future GC sweep can clean orphans.

## Out of scope (v2)

- Inline-in-text rendering (today's images sit below the body, not
  interleaved with markdown). Needs a custom paragraph layout that
  yields heights per inline image — feasible but L-sized.
- Clipboard paste (attach-from-clipboard). The clipboard adapter
  for image MIME-types is platform-specific work.
- Org-mode-style formatting affordances inside the inline editor
  (heading toggles, list bullets, checkboxes, easy link insertion).
