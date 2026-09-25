# kludge-lsp — LSP integration

Editor LSP client wrapping `async-lsp`. The editor opens an `LspDoc`
per file via `LspManager::open_doc(path, text)`. Servers are looked
up by file extension (`src/lang.rs`), spawned lazily per
`(language_id, workspace_root)` pair, and reused across files.
Workspace root is detected by walking up from the file looking for
language-specific markers (e.g. `Cargo.toml`, `package.json`, `.git`).

- **Text sync**: full-document `textDocument/didChange` on every
  keystroke that mutates text. Cheap for files under a few MB;
  revisit if it bites.
- **Diagnostics**: arrive on the runtime thread, are forwarded to the
  editor via a `std::sync::mpsc` channel, and are converted to
  `edtui::Highlight` spans (red/yellow underline). Status line shows
  `E:N W:N` counts plus the diagnostic message under the cursor.
- **Completion**: triggered automatically in insert mode after
  identifier characters / `.` / `:`. The actor clones `ServerSocket`
  per request and spawns a task that awaits the response, sending it
  back via `std::sync::mpsc`. The `Buffer` polls in `refresh_lsp`
  and renders a popup anchored under the cursor (using
  `EditorState::cursor_screen_position`). Accept honours
  `CompletionItem::text_edit` when present, otherwise replaces the
  identifier prefix immediately before the cursor.
- **Hover**: `K` in normal mode requests `textDocument/hover`. Same
  actor / channel pattern as completion. Renders a bordered popup
  just above the cursor; any keystroke dismisses.
- **Go-to-definition**: `<leader> d` in normal mode (vim's `gd` would
  fight edtui's `gg` motion). Response sets `Buffer::pending_jump`;
  the `EditorTab::render` consumes it via `consume_pending_jumps`,
  opening or focusing the target file and seeking the cursor.
  Cross-buffer jumps reuse `open_or_focus`.
- **Code actions**: `<leader> a` in normal mode. Popup of available
  actions; Up/Down navigate, Enter applies the embedded
  `WorkspaceEdit`. v1 only applies edits targeting the active buffer
  (cross-file edits are surfaced as a status-line skip with the file
  count). `Command`-only actions and `document_changes`-style edits
  are not yet wired.
- **Signature help**: auto-triggers in insert mode on `(` and `,`.
  Inline popup above the cursor with the active parameter underlined.
  Dismissed by `)`, leaving insert mode, or any non-text-changing
  keystroke.
- **Folding ranges**: `LspDoc::request_folding_ranges()` /
  `poll_folding_ranges()`, same actor / channel pattern as hover. The
  client advertises `foldingRange` with `lineFoldingOnly`; the actor
  keeps what the server answered to `initialize`
  (`advertises_folding(&ServerCapabilities)`, stored on the
  `ServerHandle`) and answers `None` at once when it can't fold, so the
  editor falls back to indent / Markdown folds. rust-analyzer,
  pyright, gopls and typescript-language-server all advertise
  `foldingRangeProvider: true`. The Editor requests on open and 500 ms
  after edits, and drains in `Tab::poll`.
- **UTF-16 ↔ char**: `char_col_to_utf16` / `utf16_col_to_char` /
  `lsp_range_to_char_range` round-trip between edtui's char-based
  cursor and the LSP spec's UTF-16 positions. Applied at every
  boundary — request build, completion accept, code-action apply,
  diagnostic highlighting, and the cursor-vs-diagnostic check.
- **Shared documents**: `LspManager` refcounts open documents by URI.
  The LSP spec allows exactly one `didOpen` per URI per server, and
  the server keeps a single version sequence for it — so when several
  views hold the same file (two editor splits, or two attached daemon
  clients) the second and later `open_doc` calls send
  `ServerCmd::Subscribe` instead of a second `didOpen`, and all views
  share one `didChange` version counter. Diagnostics fan out to every
  subscriber; closed receivers are pruned on publish.
- **Shutdown**: `LspDoc::drop` decrements the URI's refcount and only
  the *last* view sends `didClose`. Servers stay alive across
  documents; tokio's `kill_on_drop` cleans them up on app exit.
- **Missing servers**: if the language server binary isn't on `PATH`,
  the child spawn fails silently and the editor still works as a
  plain modal editor — no diagnostics, but no error either.

Currently registered: rust (`rust-analyzer`),
typescript/javascript (`typescript-language-server`),
python (`pyright-langserver`), go (`gopls`). Add new languages in
`src/lang.rs::server_for_ext`.

## Known gaps

- Code actions: `Command`-only items (need
  `workspace/executeCommand`), and the newer `document_changes` style
  of `WorkspaceEdit`.
- Go-to-definition cross-file jump: the cursor seeks to (line, char)
  using the LSP-reported `character` field as a char index — for
  non-BMP source the target file's content would need to be loaded
  to convert UTF-16 back to chars. ASCII / BMP source is fine.
- No client-side `shutdown`/`exit` handshake at app quit (relies on
  `kill_on_drop`).
