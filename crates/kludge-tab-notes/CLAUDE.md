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

## Out of scope (v2)

- Image attachments (storing inline-binary attachments in Lance
  needs typed columns).
- Org-mode-style formatting affordances inside the inline editor
  (heading toggles, list bullets, checkboxes, easy link insertion).
