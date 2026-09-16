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

## Shared documents (daemon)

Under the daemon the same file can be open in several sessions.
`src/shared.rs` holds one `DocEntry { text, version, dirty }` per path,
shared by every session; each view keeps its own `EditorState`, so
**cursor, mode and selection stay per-view** while the text is common.

- `Buffer::open(lsp, path, docs)` joins the shared entry. If another
  session has unsaved work in that file, **that text wins over disk** —
  otherwise opening it here would show stale content and saving would
  clobber their edits. `original_text` stays the on-disk bytes so
  `dirty` keeps its meaning.
- Publishing hooks into the three places that already recompute
  `dirty`, so the text is materialized once and reused.
- `sync_shared()` is called once per render by `EditorTab`. The common
  case is an integer version compare, so an idle buffer costs nothing.
- `adopt_text` assigns `editor.lines` rather than rebuilding
  `EditorState` — that's what preserves the cursor and vim mode — then
  clamps the cursor, since the new text may be shorter.

Pass `None` for `docs` when the buffer isn't a shared document: scratch
buffers, host-persisted ones (Notes, commit messages), and the
explorer's inline preview edit.

**Why not share the whole `Buffer`?** `edtui::EditorState` holds an
`Rc<RefCell<dyn ClipboardTrait>>` and so is `!Send` — it can't cross the
session threads. Sharing only the text turned out better anyway: it's
what gives each frame its own cursor.

**Limits.** Sync is whole-text, so two sessions editing the same file
simultaneously is last-writer-wins, not a merge; sequential handoff is
exact. Adopting a remote change rebuilds the local rope, so undo history
for those edits doesn't survive in the view that didn't make them. The
store is memory-only — unsaved work still dies with the server.

## Construction modes

- **`Buffer::open(lsp, path, docs)`** — join the shared document (or
  read from disk if nobody has it), attach LSP, ready to edit. Used by
  the Editor tab.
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
