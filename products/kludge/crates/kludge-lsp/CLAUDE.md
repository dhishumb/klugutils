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
  A typed key (unreleased) goes through `text_edit_spliced(old, lo,
  old_hi, rep, lo_pos)` - the same answer as `text_edit_between` for
  `new = old[..lo] + rep + old[old_hi..]`, scanning from the splice
  instead of both whole texts and counting lines from `lo_pos` - and
  `did_change_known(edit, full)`: an incremental server gets the range
  with no whole text built (`full` runs only for a whole-document server
  or one still starting), a failed server nothing (`wants_changes()`).
  Tests: `the_spliced_edit_is_the_whole_text_edit` (20,000 random
  splices), `a_known_edit_builds_the_whole_text_only_for_a_full_sync_server`.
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
  (the host's `Tab::poll` - never a render: the shell draws only
  within a settle window of a change, so an answer drained by a render
  waits for the next keypress) and renders a popup anchored under the
  cursor (using `EditorState::cursor_screen_position`). The popup builds
  rows only for the (at most 8) items it shows - the window a `List`
  scrolled to the selection draws (kludge-buffer `completion_list`); an
  answer of thousands of items used to be laid out whole every frame
  while the list was up (`completion_popup_tests`). Accept honours
  `CompletionItem::text_edit` when present, otherwise replaces the
  identifier prefix immediately before the cursor.
- **Hover**: `K` in normal mode requests `textDocument/hover`. Same
  actor / channel pattern as completion. `poll_hover() ->
  Option<Option<Hover>>`: `Some(None)` is a `null` answer (or the
  server gone), so the buffer says `no hover information here` instead
  of leaving `hover...` up. Renders a bordered popup just above the
  cursor; any keystroke dismisses.
- **The go-to family** (5.13): `LspDoc::request_goto(Goto, line, char)`
  (`request_definition` / `request_declaration` /
  `request_type_definition` / `request_implementation` wrap it) ->
  `ServerCmd::Goto`; one request in flight per doc (a new one replaces
  it); `poll_goto() -> Option<(Goto, LspReply<Vec<Location>>)>`.
  `goto_locations` flattens `Scalar` / `Array` / `Link` (a link's
  `target_selection_range`) and `null` to locations (`Ok(vec![])` is
  "the server had none"). The actor answers `Unsupported` at once when
  the server lacks the provider (`Cap::Definition` / `Declaration` /
  `TypeDefinition` / `Implementation`, from `initialize`); `gD` on a
  server with definitions but no declarations is sent as a definition.
  An error answer is `Failed(message)` - no longer flattened to
  silence. The client advertises `declaration`, `typeDefinition` and
  `implementation` beside `definition`. Keys: `gd` / `<leader> r d`,
  `gD`, `gy` / `<leader> r t`, `<leader> r i` (the editor; `<leader> d`
  is the debug group). The answer reaches the host as
  `kludge_buffer::LspAnswer::Goto` from `Buffer::poll_lsp_requests`;
  the Editor jumps (one location), opens the picker (several), or falls
  back to the buffer's declarations and the code index (definition /
  declaration) before saying why there is none. Tests:
  `goto_tests::a_missing_server_binary_is_named_in_the_answer`,
  `the_goto_capabilities_are_read_from_initialize`.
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
  provider - `advertises(caps, Cap)`; the editor shows one status line),
  `Failed`, or `NoServer(why)` (the server is not running; see
  "Missing servers"). The client advertises rename, references, formatting,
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
  the editor still works as a plain modal editor - no diagnostics -
  but the failure is no longer silent: the actor stores why on the
  handle before it exits (`ServerHandle::failure`, `LspDoc::
  server_failure()`: `pyright-langserver not on PATH`, or `<program>
  did not start: <error>` when `initialize` fails), and a request that
  finds the actor gone answers `LspReply::NoServer(why)` (also what
  `poll_reply` reads a closed channel as when the handle knows why).
  The buffer says `definition: no language server: pyright-langserver
  not on PATH` (`K`: `hover: no language server: ...`). `open_doc`
  drops a server entry whose handle has a failure and spawns again:
  without that, every file opened after the failure got no `LspDoc`
  (the dead actor refused `didOpen`) and could not say why; and a
  binary installed since is picked up without a restart. The 5.13 probe
  caught it (20 files on a missing server).

- **Server stderr** (7.1.1): each server's stderr lines are stamped and
  appended to the path `set_stderr_log` installed - kludge's `main`
  installs `~/.kludge/dap.log`; nothing else may (a test binary never
  runs `main`, so its servers' stderr is drained and dropped, never the
  real `~/.kludge`). Guard: `stderr_log_tests::a_test_binary_has_no_stderr_log_and_only_main_installs_one`.

- **Background QoS** (8.2, `spawn_qos.rs`): on macOS a server is
  spawned as `/usr/sbin/taskpolicy -c utility <resolved> <args>`;
  `taskpolicy` execs it in place (same pid, same stdio, `kill_on_drop`
  still reaches it) at `UTILITY`, and its children (rust-analyzer's
  `cargo check`, pyright's workers) inherit the class - so they run
  behind the frame path (10 busy default-class processes: key-to-frame
  p95 ~88 ms; clamped ~5 ms; diagnostics come slower on a busy machine,
  the accepted price). The binary is resolved on the process `PATH`
  first (`resolve_on_path`, `execvp`'s rule); unresolved, it is spawned
  as asked, so a missing server still fails as `<server> not on PATH`.
  `server_argv(program, args, resolved, taskpolicy)` is the pure
  decision. Only when `main` has called `set_background_qos(true)`
  (`kludge_tab_api::qos::enabled()`: macOS and not `KLUDGE_QOS=off`) and
  `/usr/sbin/taskpolicy` exists; a test binary never calls it, so its
  servers spawn unwrapped. Only language servers: DAP adapters, the
  shell, `!` commands and ACP agents are not clamped. Tests:
  `spawn_qos::tests` (the argv matrix, `PATH` resolution, a test binary
  does not clamp, and on macOS `taskpolicy_runs_the_program_in_place_and_lowered`:
  same pid, same stdio, a lower `ps -o pri`).

Currently registered: rust (`rust-analyzer`),
typescript/javascript (`typescript-language-server`),
python (`pyright-langserver`), go (`gopls`). Add new languages in
`src/lang.rs::server_for_ext`.

## Known gaps

- Code actions: `Command`-only items (need
  `workspace/executeCommand`), and the newer `document_changes` style
  of `WorkspaceEdit`.
- Go-to cross-file jumps: the cursor seeks to (line, char)
  using the LSP-reported `character` field as a char index — for
  non-BMP source the target file's content would need to be loaded
  to convert UTF-16 back to chars. ASCII / BMP source is fine.
- No client-side `shutdown`/`exit` handshake at app quit (relies on
  `kill_on_drop`); only the idle reaper sends one.
