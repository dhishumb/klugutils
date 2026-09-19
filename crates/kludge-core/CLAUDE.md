# kludge-core — app shell, chat, runtime, sysmon, term

Binary crate. Wires up the terminal, constructs the app, runs the
event loop. Hosts the chat pane (sibling of the tabs, not a tab
itself), the tokio runtime, the system / process monitor, and the
inline pty terminal.

Keep `main.rs` thin — wire-up only. All real logic lives in
modules.

## Client / server split

`main.rs` dispatches to one of three roles:

- **client** (`client.rs`) — the default. Owns a real terminal, owns no
  state. Forwards input up, paints cell diffs coming down, and performs
  the `ClientOp`s the server can't (suspend-to-shell, `fzf`, installers).
- **server** (`server/`) — `serve()` binds the socket, builds
  [`Services`] once, and accepts forever. Each connection is handshaked
  and then starts a session or re-attaches to one.
- **standalone** (`--standalone`) — the original single-process build.

### The `Frontend` trait

`app.rs`'s session loop is written against `frontend::Frontend`, not a
concrete terminal, with two impls:

- `LocalFrontend` — a real tty in this process (standalone).
- `WireFrontend` (`server/session.rs`) — renders into a `WireBackend`
  and bounces tty-bound work to the attached client.

Standalone deliberately runs *the same loop* as the daemon. A separate
legacy path would rot the moment the daemon path grew a feature.

### Session lifecycle

A session outlives its client. The session thread owns the `App` and
never stops while the session lives; clients come and go around it:

```
  client socket ──reader thread──> input_tx ──┐
                                              ├──> session thread (App loop)
  client socket <──writer thread── frame_rx ──┘
```

Both helper threads are replaced wholesale on re-attach, so the session
thread only ever sees `SessionInput` and doesn't care how many clients
have been through. A detached session keeps ticking but skips rendering.

Each session runs under `catch_unwind` — one tab panicking closes that
client's session, not the other nine.

`kludge server stop` sends SIGTERM; the handler is installed **without**
`SA_RESTART` so the parked `accept()` returns `EINTR` and the loop
notices. Sessions then get up to five seconds to run
`checkpoint_session` before the socket is removed.

## Chat: shared pane, per-session view

`ChatPane` is the conversation — transcript, `AgentManager`, in-flight
turns, background jobs, coder runs. It lives in `Services` behind an
`Arc<Mutex<..>>` and is shared by every session, so a turn started in
one terminal streams into all of them.

`ChatView` is what must *not* be shared, and each session owns one:

| Field | Why it's per-session |
| ----- | -------------------- |
| `input` | Typing in one terminal must not appear in the others |
| `viewport_top` / `auto_follow` | Scrolling one must not yank the rest |
| `at_picker_open` | Modal state belongs to one keyboard |
| `pending_attachments`, `sticky_attachments` | Context queued for *this* session's next turn |
| `route_override`, `next_model_override`, `broadcast_next`, `strategy_override` | Describe a message being composed, not the conversation |
| `ctx` | `!grep` / `!sh` / `!ship` must resolve where *you* are |

Methods that touch any of these take `view: &mut ChatView`. When adding
a `!command`, ask whether it mutates the conversation (pane) or the
message being composed (view).

Two consequences worth knowing:

- Startup warnings (config / keymap / debug) are pushed **once**, by
  `Services::new`. Pushing them per session would append N copies to one
  shared transcript.
- `refresh_embeddings` builds its router with `EmbeddingsRouter::from_client`
  around the shared `EmbeddingClient`. Changing `[router.embeddings]` and
  running `!reload` therefore won't swap the backend until the server
  restarts — the alternative was one ONNX model per attached client.

## Async runtime

Sits on a dedicated thread (`runtime.rs`). The TUI event loop
stays sync; LSP / DAP / Lance / ollama / pty / coder work runs
there. Communicate with sync code via `std::sync::mpsc` and
`tokio::sync::mpsc`.

The event loop polls with a timeout
(`event::poll(Duration::from_millis(100))`) so async results
(e.g. LSP diagnostics or DAP stopped events arriving on a worker
thread) get drained and rendered without requiring a keystroke.
~10 fps idle redraw.

## Chat — `@`-picker for ad-hoc context

While the chat input is empty, `@` opens a one-shot picker for
queueing context onto the next turn. The next keystroke is the
action:

| Chord  | Action                                            |
| ------ | ------------------------------------------------- |
| `@p`   | Attach a system / process snapshot (top 10 by CPU + load avg) |
| `@x`   | Clear all queued attachments                      |
| `@@`   | Toggle **sticky mode** — queued attachments survive across turns until `@x`/`!detach` |
| `@?`   | Show picker help in the transcript                |
| `Esc`  | Cancel picker                                     |

The status line above the input shows the queue count and a 📌
marker when sticky mode is on. Auto-attach of the active tab's
`chat_context` is unaffected (still controlled by
`[chat] attach_active_tab`).

## First-run wizard (`kludge init`)

`crates/kludge-core/src/init.rs` is the interactive subcommand for
new users (or anyone setting up a fresh machine). Runs before the
TUI starts, prints to stdout / reads from stdin — so the prompts
end up in terminal scrollback and are easy to debug.

What it asks:

1. Profile name (blank = no profile; otherwise writes
   `~/.kludge/profiles/<name>.toml` as the embedder overlay).
2. Embedding backend: `ollama` / `openai_compat` / `bundled` /
   `disabled`.
3. If `bundled`: model name + whether to invoke `kludge
   fetch-models` right away (reuses `fetch_models::run`).

Refuses by default if `~/.kludge/config.toml` already exists. Pass
`--force` to overwrite — the existing file is moved aside to
`<path>.bak` before the new one is written.

Implementation notes:

- The config text is built by minimal textual edits on top of
  `DEFAULT_TOML` (exposed publicly from `kludge-config`). Keeps the
  commented examples + `[[agents]]` defaults intact.
- Anchor lines used for `replace_line` are guarded by a test
  (`default_toml_has_expected_anchor_lines`) so a `DEFAULT_TOML`
  refactor that drifts those lines fails fast in CI.
- "Reconfigure" (rerun on top of an existing config) is v2.x — for
  now the workflow is "edit `config.toml` directly" or "rerun
  `kludge init --force`".

## Session restore (cross-restart)

`crates/kludge-core/src/session.rs` writes a small JSON blob to KV
table `session/v1` (key `state`) on quit and reads it back in
`App::new`. Lets kludge come back where you left off instead of
cold-starting every launch.

Persisted:

- **Active tab** — `tabs[active].index`. Clamped on restore so an
  addon tab dropped via cargo features can't leave the index past
  the end.
- **Editor project root** — the editor's existing per-project
  auto-workspaces (`.proj<absolute-path>` in `editor/workspaces`)
  carry the buffer set + split layout + cursors. The session blob
  only needs the root key, which `App::new` passes back to
  `EditorTab::restore_project`. Missing root dir / missing files
  silently skip — no panic, no banner.
- **Chat viewport** — `viewport_top` + `auto_follow`, so the user
  comes back to wherever they were in the transcript.

Intentionally NOT persisted in v2.0:

- HTTP active slot (slots have no stable id; the saved
  collections / envs in `http/*` re-populate the tab anyway).
- Per-file cursor inside auto-workspaces (already lives in the
  workspace blob).

`App::checkpoint_session` flushes the editor's current
auto-workspace before snapshotting the project root, closing the
"open project, edit a file, quit without project-switching" gap
that pre-v2 lost.

## Command palette (`Alt+P`)

Cross-app launcher overlay. Available from anywhere (including
inside an editor buffer — Alt-modified keys bypass the
`captures_input` check, same as Alt+1..9). Lists every globally
addressable thing:

- **App actions** — the `Action` enum in `keymaps.rs`: help,
  process popup, focus chat, cycle chat/terminal, suspend to shell,
  tab next/prev, quit, palette (self).
- **Tabs** — one row per registered tab; addons disabled via cargo
  features auto-drop.
- **Chat slash-commands** — pulled from `ChatPane::commands()` so
  `chat.rs` stays the single source of truth. Picking one
  pre-fills `!<cmd> ` into the chat input and focuses chat; press
  Enter to run (or complete arguments first).

| Key                  | Action                                  |
| -------------------- | --------------------------------------- |
| `Alt+P`              | Open the palette                         |
| type                 | Filter (case-insensitive substring; label beats hint) |
| `↑` / `↓`            | Navigate                                 |
| `PgUp` / `PgDn`      | Jump 10 rows                             |
| `Home` / `End`       | First / last match                       |
| `Enter`              | Dispatch the selected entry              |
| `Esc`                | Cancel                                   |

Implementation: `crates/kludge-core/src/palette.rs` owns the entry
list, fuzzy matcher (~30 lines, hand-rolled substring scoring), and
overlay state. The overlay is rendered next to the help / process
popups in `app.rs::render_palette_overlay`. `nucleo-matcher` is now
in the tree for the help modal below; the palette wasn't migrated to
it — its list is short enough that the hand-rolled scorer is fine.

## Help modal (`?`)

`crates/kludge-core/src/help.rs`. Replaces both the old filter-only
overlay and the bottom hint bar — the bar's row goes back to the tab.
Shaped after plyterm's help: category sidebar with per-category counts
on the left, rows on the right, and the search prompt on the bottom
line (it's a prompt, not a title — it belongs where you type).

Two modes, on `HelpState::mode`, switched by the *user* and not by the
query. Keying them off `query.is_empty()` meant every letter typed
itself into the filter, so `j`/`k`/`q` were unreachable:

- **Browse** (default) — `j`/`k` (`↓`/`↑`) move, `h`/`l`
  (`←`/`→`, `Tab`/`S-Tab`) switch category, `g`/`G` jump to
  the ends, `/` opens the prompt, `q` / `?` close, and `Esc` clears a
  kept query before it closes. Anything else is ignored rather than
  typed. The sidebar picks a category; the
  body lists it in definition order.
- **Search** — every printable key is query text (`j` included).
  Every binding in every category is fuzzy-ranked with
  `nucleo-matcher` (the matcher plyterm uses), keeping matched
  character indices so the renderer can highlight them. The sidebar
  becomes a histogram of where the hits landed, and each row shows
  its category. `Enter` returns to Browse **keeping** the query, so
  the hits stay up and `j`/`k` walk them; `Esc` clears it first.

The two questions stay separate on purpose: `rows()` keys on
`query.is_empty()` ("what is shown"), `handle_key` keys on the mode
("what does a letter mean"). `HelpState::handle_key` is the whole state
machine and returns `HelpKeyOutcome::{Consumed, Close}` — pure, so it is
unit-tested rather than driven through a pty; `app.rs` only drops the
modal on `Close`.

A bare `?` only reaches the shell from a tab that doesn't capture
input — inside an editor buffer, an HTTP field or the notes editor it
is text. `F1` and `Alt+?` (`Alt+/` too, since `?` is Shift-`/` on most
layouts) are the routes that survive a text input; they're checked in
`handle_event_inner` ahead of the `captures_input()` branch, by the
pure `is_global_help_key`. `<leader> ?` is the third: the shell
resolves it through `resolve_leader` → `LeaderOutcome::Help`, and the
editor — which owns `<leader>` while a buffer is open — posts
`TabAction::OpenHelp` for the same chord.

**Row layout.** Rows are laid out by `HelpState::row_lines`, which is
pure (no `Frame`) so the columns are unit-tested. The key column is
sized from the rows actually on screen, clamped to `8..=24`, and an
over-long key is truncated with `…` — a fixed 18 meant
`<leader> o · <leader> D p` (25 chars) started its description at a
different column from every other row. Descriptions word-wrap into a
hanging indent at the description column, capped at three visual lines
(`wrap_spans` works on `(char, Style)` pairs so a fuzzy highlight
survives the wrap), and the `~related` / category tag rides the last
visual line. Scrolling counts visual lines (`scroll_start`); the
cursor, `move_cursor`, `jump_first` and `jump_last` still count rows.

Contents are rebuilt on every open (`App::open_help`) from
`global_help_sections()`, the active tab's `help_sections()`, and its
`hints()` — the short list leads as "<Tab> — most used", which is what
the hint bar used to put in front of you.

**Semantic pass.** On open, a background task embeds every binding's
`"<key>  <desc>"` through the shared `EmbeddingClient` (one corpus per
open; most sessions never press `?`, so nothing is done at startup).
Once the query reaches three characters, the query is embedded and
cosine-ranked against the corpus, and up to six bindings that fuzzy
*missed* are appended as `~related`. Everything is best-effort and
non-blocking: results are polled on render and only shown when they
correspond to the *current* query, and a failed embed (backend off,
ollama down, model missing) silently leaves the modal fuzzy-only.

| Key                  | Mode   | Action                               |
| -------------------- | ------ | ------------------------------------ |
| `?`                  | —      | Open (also `Action::Help`, `:help` in the editor) |
| `F1`, `Alt+?` / `Alt+/` | —    | Open from **anywhere**, including tabs that capture input |
| `<leader> ?`         | —      | Open — shell chord; the editor posts `TabAction::OpenHelp` for the same chord |
| `j` / `k`, `↓` / `↑`   | browse | Move cursor                          |
| `h` / `l`, `←` / `→`   | browse | Previous / next category             |
| `Tab` / `S-Tab`      | browse | Same                                 |
| `g` / `G`            | browse | First / last row                     |
| `PgUp` / `PgDn`      | both   | Jump 10 rows                         |
| `/`                  | browse | Open the search prompt (keeps any query, so `/` `Backspace` edits it) |
| `q` / `?`            | browse | Close the modal                      |
| `Esc`                | browse | Clear a kept query; close when there is none |
| printable keys       | search | Extend the query                     |
| `Backspace`          | search | Edit the query                       |
| `↑` / `↓`            | search | Move cursor through the hits         |
| `Enter`              | search | Back to browse, query kept           |
| `Esc`                | search | Clear the query, back to browse      |

## Which-key sheet

`crates/kludge-core/src/whichkey.rs` (the clock, a verbatim port of
plyterm's), `kludge-tab-api`'s `whichkey` module (the rows, the level
transition, the column packing), and `app.rs` (the wiring + the draw).
Spec: `docs/WHICH_KEY.md`; design: `docs/plans/which-key-sheet.md`.

Three separate pieces, on purpose:

- **The clock** — `WhichKey { delay, due, visible, pinned }` with
  `arm / clear / pin / tick / due`. A pending prefix arms it; when it
  runs out the sheet opens. Arming an *open* sheet is a no-op (walking
  deeper only changes content), so `<leader> D b` typed fast never
  flashes.
- **The rows** — each tab that has chords declares a canonical
  `&[(chord, desc)]` tree with whitespace-separated tokens (`"D b"`)
  plus a group-name table (`("D", "debug")`). `which_key_rows` returns
  one level: direct children as action rows, deeper chords folded into
  one `+name` prefix row, sorted doom's way. `?`'s help sections are
  prose and are deliberately *not* parsed for this.
- **The wiring** — `App::handle_event` reads `which_key_sheet()` before
  and after the real handler and hands the pair to `wk_transition`
  (`Clear` / `Arm` / `Pin` / `Keep`). The shell owns the one clock;
  tabs only report their level through `Tab::which_key`, because a tab
  that captures input owns `<leader>` itself and its pending state is
  invisible from here.

Rules worth keeping:

- **No wake-ups when nothing is pending.** `poll_timeout` only shortens
  the loop's 100 ms poll while `which_key.due()` is `Some`; `tick`
  bumps `last_change` when it opens the sheet so the conditional
  renderer actually draws it.
- **Nothing relayouts.** The tab renders at full size and the sheet is
  `Clear`ed + painted over the bottom of the tab-body chunk. The
  maximized chat / terminal branch draws no sheet — there's no tab body
  under it.
- **`Esc` only changes meaning once the sheet is visible.** Then it
  cancels the pending leader without replaying it
  (`LeaderOutcome::CancelLeader`); before that, the old speculative
  replay is unchanged, because nothing has changed for the user yet.
- **Test it as a state machine, not through a pty** — `resolve_leader`
  is the pattern. `which_key_rows`, `wk_transition`, `which_key_layout`,
  `which_key_lines` and `poll_timeout` are all pure.

Config: `[editor] which_key_delay_ms` (300; `0` opens at once). Pinning
is the palette word `keys` / the `which_key.pin` keymap action; no tab
produces a `pin: true` level yet, though `WhichKeySheet` carries the
flag.

## System / process popup (`~`)

A modal overlay available from any tab. CPU% and used-memory%
sparklines across the last 60 samples (1 s tick), the load
averages, total/used memory, and a search-filterable list of
processes sorted by CPU. Designed as a quick-glance tool, not a
full process explorer — no per-thread view, no environment, no
tree.

| Key            | Action                                  |
| -------------- | --------------------------------------- |
| `j` / `↓`      | Select next process                     |
| `k` / `↑`      | Select previous                         |
| `/`            | Enter filter mode; type to narrow by name/pid/cmd |
| `Esc` / `Enter`| Exit filter mode (filter persists)      |
| `K`            | Send SIGTERM to the selected process (`y/N` confirm) |
| `g`            | Swap which sparkline gets the highlight color |
| `~` / `Esc`    | Close popup                             |

The sampler runs on the existing tokio runtime via
`SysMonitor::spawn` — it refreshes once per second regardless of
whether the popup is open, so opening the popup is instant. Kill
uses `sysinfo`'s `Signal::Term`.
