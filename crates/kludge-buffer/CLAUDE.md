# kludge-buffer — vim-modal text buffer

Shared `Buffer` used by anything that needs a vim-style modal
editor pane: the Editor tab, the Git tab's commit message + PR
body editors, the Notes inline editor, and the HTTP tab's
freeform body / scripts (where its parsing helpers are used even
though those panes don't pop the modal `Buffer` itself).

Wraps [`edtui`](https://crates.io/crates/edtui) with kludge-side
plumbing: file open / save, dirty tracking, LSP-attached
diagnostics + completion, DAP exec-line marker, ex-command
parsing, status line.

## Types

- **`Buffer`** — single document. Owns the `edtui::EditorState`,
  cursor, mode (`Normal` / `Insert` / `Visual` / `Search`), the
  on-disk path (if any), dirty flag, LSP attachments, breakpoint
  + exec-line markers.
- **`EditOutcome`** — what an event handle yielded:
  `Continue` / `Save` / `Quit { force }` / `OpenFile` /
  `Pending(action)`. Hosts (Editor tab, Notes modal, …) drain it.
- **`StatusKind`** — the buffer's status-line severity badge
  (`Info` / `Error`). Used by hosts that surface buffer messages
  in their own status row.
- **`PendingJump`** — LSP go-to-def payload (`path`, `line`,
  `col`). Drained by the host so it can `open_or_focus` the
  target before placing the cursor.

## Construction modes

- **`Buffer::open(lsp, path)`** — read from disk, attach LSP,
  ready to edit. Used by the Editor tab.
- **`Buffer::scratch_host_persisted(label, initial_text)`** —
  in-memory only, no file path. Caller persists via its own
  storage (e.g. Notes upserts to LanceDB on `:wq`). Used by Notes,
  Git commit message, PR body.

## Markdown formatter helpers

Pure functions on `Buffer` for the four toggle commands:

- `:heading` / `:H` — cycle plain → `# ` → `## ` → `### ` → plain
- `:list` / `:L` — toggle `- ` bullet
- `:check` / `:C` — cycle plain → `- [ ] ` → `- [x] ` → plain
- `:link` / `:K` — insert `[text](url)` at cursor

Hosted on `Buffer` (not Notes) so they work in any markdown
context — commit messages, PR bodies, notes alike.
