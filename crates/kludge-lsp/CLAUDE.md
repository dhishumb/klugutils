# kludge-lsp — LSP integration

Editor LSP client wrapping `async-lsp`. The editor opens an `LspDoc`
per file via `LspManager::open_doc(path, text)`. Servers are looked
up by file extension (`src/lang.rs`), spawned lazily per
`(language_id, workspace_root)` pair, and reused across files.
Workspace root is detected by walking up from the file looking for
language-specific markers (e.g. `Cargo.toml`, `package.json`, `.git`).

- **Text sync**: `LspDoc::did_change_edit(old, new)` (the buffer's
  every change) computes the one changed range (`text_edit_between`:
  common prefix / suffix, UTF-16 columns into `old`) and sends
  `ServerCmd::DidChange { text, edit }`; the actor sends the range to a
  server whose `textDocumentSync` is `Incremental` (`syncs_incrementally`,
  kind or options `change`) and the whole text to the rest.
  `did_change(text)` stays (full). `LspDoc::syncs_incrementally()` reads
  the handle's flag (`None` while starting). Test: `sync_tests::
  incremental_servers_get_ranges_and_full_ones_the_text` (a fake server
  logging what it gets).
- **Inlay hints**: `request_inlay_hints(start, end)` sends
  `textDocument/inlayHint` only when the server advertised
  `inlayHintProvider` (`ServerHandle::supports_inlay_hints`, set from
  `initialize` like folding; returns false - and sends nothing - while
  unknown or absent); `poll_inlay_hints()` -> `LspReply<Vec<InlayHint>>`.
  The client advertises `inlayHint`. Test: `sync_tests::
  inlay_hints_only_go_to_a_server_that_has_them`.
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
- **Rename / references / formatting / symbols** (`LspDoc::request_rename`,
  `request_references`, `request_formatting`, `request_document_symbols`,
  `request_workspace_symbols`; `poll_*` each). Same actor / channel
  pattern; answers are `LspReply<T>`: `Ok`, `Unsupported(label)` (the
  server's `initialize` answer, kept in the actor as `Caps`, lacks the
  provider - `advertises(caps, Cap)`; the editor shows one status line)
  or `Failed`. The client advertises rename, references, formatting,
  hierarchical document symbols, workspace symbols and
  `workspaceEdit.documentChanges`. `flatten_symbols` turns nested
  `DocumentSymbol`s into `SymbolEntry { name, kind, depth, uri, line,
  character }`. `LspManager::set_spec_override` (public: tests and
  isolated runs) serves every extension with one `ServerSpec` - the
  editor's fake-server tests use it.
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
- **Idle shutdown**: the server table (`Servers`, shared with every
  `LspDoc` like the doc registry) counts live `LspDoc`s per
  `(language_id, root)` and stamps `idle_since` when the count hits
  zero (or the server started with none). `reap_idle(now)` removes
  entries idle for `[lsp] idle_shutdown_minutes` (10; `0` = never,
  `set_idle_shutdown(None)`) and sends `ServerCmd::Shutdown`: the
  actor sends `shutdown` + `exit` (2 s timeout each), returns, waits up
  to 2 s for the child, then drops it (`kill_on_drop`). The next
  `open_doc` finds no entry and spawns a fresh server, so diagnostics
  for a reopened file arrive as on first open. Each entry carries a
  `generation`, so a late drop of a doc from a replaced server can't
  decrement the new one. `spawn_idle_reaper(IDLE_REAPER_TICK)` (30 s,
  holds a `Weak`) is started by `Services::with_embed`.
  `idle_tests` drive it against a fake server (a Python script speaking
  initialize / didOpen -> one diagnostic / shutdown / exit; skipped
  without `python3`): stop after the interval, restart on open with
  diagnostics, a server with an open doc stays, `0` never reaps.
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
  `kill_on_drop`); only the idle reaper sends one.
