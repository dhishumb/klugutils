# Pluck: Notes and Tatami sources

## Goal

Add two launcher sources (asked for by the user 2026-10-28):

1. **Notes.** `Ctrl+Shift+n` opens the panel as a small note editor: a
   label and a body. Notes persist encrypted next to the clipboard
   history, and a Notes source in the launcher lists, opens, pastes
   and deletes them.
2. **Tatami.** The launcher gets the same list Tatami's `Alt+o`
   overview shows: every window on every monitor and workspace. Enter
   focuses the window; close and send-to-workspace mirror the overview.

Version becomes 3.5.0.

## Design

### Shape

```
Ctrl+Shift+n (new note)                      Notes source (from the launcher root)
┌────────────────────────────────────────┐   ┌────────────────────────────────────────┐
│ Label  standup                         │   │ Search Notes                           │
│ ────────────────────────────────────── │   │ ▸ standup        ask about the cache…  │
│ ask about the cache bust               │   │   groceries      milk, eggs   2 d ago  │
│ ping ops re: certs                     │   │   ssh tricks     ProxyJump …  3 w ago  │
│                                        │   │ Enter open  Ctrl+Enter paste  Ctrl+n new
│ Enter body  Ctrl+Enter save  Esc save and close │ Ctrl+Backspace delete  ← back  Esc  │
└────────────────────────────────────────┘   └────────────────────────────────────────┘

Tatami source
┌────────────────────────────────────────────────────────┐
│ Search Tatami                                          │
│ ▸ Plyterm         ply                  1 · CQ32G4  ●   │
│   Google Chrome   dhishumb/hippo: …    2 · ZOWIE RL    │
│ Enter focus  Ctrl+1–9 to workspace  Ctrl+Backspace close  ← back
└────────────────────────────────────────────────────────┘
```

### Decisions

1. **Notes are their own store, not clipboard items.** New
   `src/notes.rs`: `Note { id: u64, label: String, text: String,
   created: u64, updated: u64 }` (unix seconds), kept in memory behind a
   `Mutex` with a generation counter like `store.rs`, persisted to
   `~/.pluck/notes.json` with `crypto::encrypt` and `paths::atomic_write`
   (same `HRDR1` format; refuse to write plaintext if encryption fails).
   Not touched by the history cap, "Persist history", `pluck clear` or
   `clear_persisted_history`. Reason: the user asked for persistence
   "similar to copy paste buffer", but notes are written on purpose and
   must never be evicted like history.

2. **The editor is a panel mode, not a second window.** `View::Note {
   id: Option<u64>, from: NoteFrom }` where `NoteFrom` is `Hotkey` or
   `List`. It reuses the panel's placement, floating subrole (Tatami
   must not tile it) and theming. Size: the panel's 8-row height band.
   Header: a single-line `Label` field. Body: a multi-line
   `egui::TextEdit` filling the rows area, scrolling inside. Footer
   hints, spelled out: `Enter body  Ctrl+Enter save  Esc save and close`
   while the label has focus, `Shift+Tab label  Ctrl+Enter save  Esc
   save and close` in the body. Reason: one window type keeps focus
   capture, Tatami behaviour and positioning already proven.

3. **Keys in the editor.** Focus starts in the label. `Enter` or `Tab`
   in the label moves to the body, so a quick note is `Ctrl+Shift+n`,
   `Enter`, type. In the body `Enter` is a newline and `Shift+Tab` goes
   back to the label. `Ctrl+Enter` (Cmd+Enter on macOS too, unlabelled)
   and `Esc` both save and close. `Ctrl+Shift+n` while the editor is
   open also saves and closes. If the editor was opened from the Notes
   list, `Esc` saves and returns to the list instead of hiding. Clicking
   away (focus loss) saves and hides. Clipboard chords (`Ctrl+p` etc.)
   are off in the editor.

4. **Saving never loses text.** A non-empty edit is saved on every
   exit path above and also debounced while typing (1 s after the last
   change), so a daemon crash costs at most a second. A new note whose
   label and body are both blank after trimming is not created; an
   existing note emptied the same way is kept (deleting is explicit).
   `updated` changes only when the label or text changed. A blank
   label is allowed; lists show the body's first line instead. Note
   contents are never logged; the log says `note saved (id 7, 42
   chars)`.

5. **Notes source.** `src/sources/notes.rs`, flat, rows sorted by
   `updated` descending. Text: the label, or the body's first line when
   the label is blank. Hint (dim): the body's first line (when a label
   is shown) truncated, then a relative age (`now`, `5 m`, `2 h`, `3 d`,
   `4 w`). Query matches label or body, case-insensitive. Keys: `Enter`
   opens the editor on that note (`from: List`); `Ctrl+Enter` pastes
   the body into the previous app through the clipboard paste path
   (same as a text item, honouring "Paste on select"); `Ctrl+n` opens a
   blank note (`from: List`); `Ctrl+Backspace` deletes it, the footer
   shows `deleted standup` for 2 s. Root search covers notes like the
   other sources and `Enter` on a root hit opens it in the editor.
   `Action` gains `OpenNote(u64)`.

6. **Hotkey.** `notes_hotkey`, default `Ctrl+Shift+n`, opens a blank
   note (`from: Hotkey`). Serde default, blank means default, re-
   registered on reload, a row in Settings → Hotkeys ("New note"),
   same validation as the others. IPC `Request::NewNote` and CLI
   `pluck note` do the same thing (no arguments), for scripting and the
   GUI test.

7. **Tatami source.** `src/sources/tatami.rs`, macOS only (a no-op
   source elsewhere), flat. It shells out to the `tatami` CLI, found
   once at startup as the first executable among `$PATH`,
   `~/.local/bin/tatami`, `/opt/homebrew/bin/tatami`,
   `/usr/local/bin/tatami` (launchd's PATH is minimal). The source is
   in the root only when the binary was found. Rows come from `tatami
   list-windows --all --json` plus `tatami list-monitors --json` for
   monitor names, run on entry and every 2 s while open, like
   Processes. Sort: monitor `index`, then workspace name, then Tatami's
   order. Text: the app name. Hint (dim): the title truncated, then
   `<workspace> · <monitor name>`, then `focused` or `minimized` when
   true. Query matches app, title, workspace or monitor name. When the
   command fails (daemon not running), the list is empty and the footer
   shows `tatami is not running` (or the CLI's stderr first line).
   Selection is kept on the same window handle across refreshes.

8. **Tatami actions.** Tatami accepts a window id only on `focus`, so
   every action hides the panel first (without handing focus back to
   the previous app), then runs `tatami focus --window-id <handle>`,
   then the follow-up: nothing for `Enter`; `close` for
   `Ctrl+Backspace`; `move-node-to-workspace <n>` for `Ctrl+1`…`Ctrl+9`.
   Run them off the UI thread; log `tatami: focus 13461` and failures.
   `Action` gains `Tatami { handle: u64, then: TatamiThen }` with
   `TatamiThen::{Focus, Close, ToWorkspace(u8)}`. Reason: mirrors the
   overview's `Enter`, `q` and `Shift+1-9` with Pluck's Control leader;
   hiding first avoids the panel fighting the focus change.

9. **Registry order.** Clipboard, Notes, Processes, Tatami (when
   found), then Menu while pending. `root_len_on_show` follows.

10. **Out of scope.** A Tatami hotkey (`Alt+o` is Tatami's own; the
    root reaches it), Markdown rendering, note tags, syncing.

## Files

- `src/notes.rs` (new): model, load/save, generation, edit API
  (`create`, `update`, `delete`, `snapshot`).
- `src/sources/notes.rs`, `src/sources/tatami.rs` (new);
  `src/sources/mod.rs`: ids, `Action` variants, registry order.
- `src/app.rs`: `View::Note`, editor drawing and keys, debounce save,
  notes/tatami row keys, tatami refresh, footer hints, `rows_on_show`
  for the editor and the new sources, log names `note`, `notes`,
  `tatami`.
- `src/main.rs`: `Event::NewNote`, `notes_hotkey` registration and
  reload; `src/config.rs`, `src/settings.rs`: `notes_hotkey`.
- `src/ipc.rs`: `Request::NewNote`; `src/cli.rs`: `pluck note`.
- `tests/cli_roundtrip.rs`: ignored GUI test gains the note case.
- `README.md`, `docs/USER_GUIDE.md` (sections "Notes" and "Tatami",
  keybind tables), `docs/DEVELOPER.md` (modules, decisions),
  `CHANGELOG.md` 3.5.0, `Cargo.toml` 3.5.0, `scripts/install.sh`
  first-run notes.

## Tests that must pass

- `cargo test --release`, every existing test, plus:
  - `notes::tests`: create/update/delete round-trip through an
    encrypted file in a scratch `PLUCK_HOME`; the file starts with
    `HRDR1`; a blank new note is not created; `updated` unchanged when
    nothing changed; `pluck clear`'s store call leaves notes alone.
  - `sources::notes::tests`: ordering by `updated`, blank label shows
    the first body line, query hits label and body, ages format as
    `now`, `5 m`, `2 h`, `3 d`, `4 w`, `activate` gives `OpenNote`.
  - `sources::tatami::tests`: parsing fixture JSON from `list-windows
    --all --json` and `list-monitors --json` (copy real output shapes)
    gives sorted rows with the right hint; query on title and monitor
    name; `activate` gives `Tatami { handle, then: Focus }`; a missing
    binary means the source is absent from the registry.
  - `sources::tests`: registry order with and without Tatami.
  - `config::tests`: missing or blank `notes_hotkey` → `Ctrl+Shift+n`.
  - `cli::tests` (`note`), `ipc::tests::round_trip` (`NewNote`).
- `cargo test --release -- --ignored` (macOS GUI, scratch
  `PLUCK_HOME`): `pluck note` logs `panel shown (note, …)` within 2 s.
- `cargo build --release` with no warnings; `bash -n scripts/install.sh`.

## Measurement

- `Ctrl+Shift+n` → `panel shown (note, …)` in the log under 100 ms,
  median of 10, like `pluck show`.
- Type a label and body, `Esc`; `pluck daemon restart`; the note is in
  Notes with the same text. `notes.json` starts with `HRDR1`.
- Notes → `Ctrl+Enter` pastes the body into a text field in another
  app.
- Tatami source lists the same windows as `tatami list-windows --all`;
  `Enter` on a window on another workspace focuses it (check
  `tatami list-windows --json` shows it `focused`).
- `tatami list-windows --all --json` never lists the Pluck panel, in
  the editor or the lists.
- Clipboard path unchanged: `pluck show` latency and row counts as in
  3.4.1.
