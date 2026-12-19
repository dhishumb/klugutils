# kludge-ipc — server ↔ client wire protocol

The contract between the kludge daemon and its thin terminal clients.
Tiny and dependency-light on purpose: both sides are the same binary,
so this crate only has to describe the bytes between them.

## The shape

kludge runs Emacs-style. One long-lived **server** owns the state and
the expensive singletons; each terminal runs a thin **client** attached
over a Unix socket. Clients get independent views — like Emacs frames —
not mirrors of one screen.

```
terminal 1 ──┐                    ┌─ Session A: App + Terminal<WireBackend> ─┐
terminal 2 ──┼─ unix socket ──────┼─ Session B: App + Terminal<WireBackend> ─┼─ Services
terminal N ──┘   (cell diffs ↓)   └─ Session N: ...                          ┘  (Arc'd)
                 (key events ↑)         shared: ChatPane (one transcript)
```

**Rendering happens on the server.** That's only possible because no
tab crate touches the terminal directly — every tab draws into a
ratatui `Frame`. The server points that at a [`WireBackend`] and ships
the resulting cell diffs.

## Handshake (protocol v9)

```
client                                   server
  Hello { protocol, cwd, shell, attach } ->
                                         <- Welcome { sessions, client: ClientSettings }
  (raw mode + alt screen, then - only when the tty answers CSI 5 n -
   the picker probe with client.image_protocol and the glyph probe;
   the size read last)
  Caps(TermCaps)                         ->      spawn + register the session
                                         <- Attached { session_id }   (frames follow)
```

The client reads no config file: `ClientSettings { image_protocol }`
in `Welcome` is what it needs before touching its tty (`halfblocks`
means "don't probe"), so the caps it measures come *after* Welcome.
The session is still spawned and registered before the one message
after which frames flow (`Attached`). `ListOnly` stops at Welcome;
`Control` sends one request after it. A `Resume` that can't work
(unknown id, already attached) is refused before Welcome, and checked
again after Caps.

`ClientMsg::ConfigPut { doc, text }` (control only) is `kludge config
import` / `init` (and `edit` without a server) against a running
server: validated, saved, reloaded; `ConfigPutOk { warnings }` or
`Refused { reason }`.

`ClientMsg::EnvPut { profile, section, text }` (v8, control only) is
`kludge profile import` against a running server: the `.env` text is
parsed (a bad line refuses it, by number), merged into part `section`
(`"http"` / `"env"`; `# [http]` / `# [env]` markers in the text win) of
the profile (created when missing) and saved; `EnvPutOk { added,
replaced, unchanged }` or `Refused { reason }`. Sessions pick the change
up through the env store's generation counter, not a message.

`ClientMsg::EnvEdit { profile, edit: EnvEdit }` (v17, control only) is
`kludge profile set` / `unset` against a running server: `EnvEdit::Set
{ section, key, value, secret }` / `Unset { section, keys }` (`section:
None` = the part holding the key), applied by kludge-core's
`profile_cmd::edit_wire` - an existing profile only, every check before
any change; `EnvEditOk(EnvEdited::Set { section, key, secret, created }
| Unset { removed })` (names and flags, never the value) or `Refused {
reason }`. `EnvPut` could not carry it: it merges (no removal, no
explicit secret flag) and creates a missing profile. `EnvEdit`'s `Debug`
is hand-written and never prints the value (`an_env_edit_debug_never_shows_the_value`).

`ClientMsg::HttpImport { path, link }` (v9, control only) is `kludge
http import` against a running server: `path` is absolute (resolved in
the client's cwd, never the server's); the server runs
`kludge_tab_http::import::import_into_store` on its store and answers
`HttpImportOk { summary, lines }` or `Refused { reason }` (a build
without `tab-http` refuses). Sessions follow through the collections
generation (`import::collections_generation`) and, for environments, the
env store's.

`ClientMsg::HttpCurlImport(CurlImport { text, collection, folder, name,
replace })` (v18, control only) is `kludge http import --curl` against a
running server: the command itself rides the 0600 socket (no temp
file); the server runs `kludge_tab_http::import::import_curl` on its
store and answers - after the row is written -
`HttpCurlImported(CurlImported { collection, folder, name, path,
created_collection, replaced })` or `Refused { reason }` (a taken name
without `replace`, bad options, no URL: nothing saved). `CurlImport`'s
`Debug` is hand-written and shows the command's length only
(`a_curl_import_debug_never_shows_the_command`); the server's log line
names the request's path, never the command. Since 7.0 `ClientMsg`,
`ServerMsg`, `ClientOp` and `NoteDraft` have hand-written `Debug`s too
(an "unexpected reply" error, a panic): document / profile / bundle
text, a note body, a paste and a stdout as `<N bytes, not shown>`, a key
event as `Input(Key)`, a child env as its keys, a frame as its cell
count (`no_message_debug_shows_a_secret`). A new variant gets its arm.

`ClientMsg::OpenTab { name, targets }` (v6; `targets` v20, attached
clients) is sent right after `Attached` by `kludge config edit` with a
server running (`ClientMode::NewWithTab("Settings", [])`), `kl <tab>` /
`kludge --tab <tab>`, and `kludge --tab http --request <path> --profile
<p>` / `kl http open <path>` (targets `pin:<p>` then `request:<path>`,
`kludge_tab_api::TARGET_PIN` / `TARGET_REQUEST`): `WireFrontend::absorb`
parks it and `App::run` takes it through `Frontend::take_open_tab`
between events - `App::open_tab_with` brings that tab forward by name
and hands it each target, in order, through `Tab::open_target` (an
unknown name, e.g. a slim build, does nothing; a target the tab does
not know is ignored). The `Debug` shows the targets (a path and a
profile name, never a secret).

`ClientMsg::OpenFiles { targets: Vec<OpenFileTarget { path, line, col }> }`
(v16, attached clients) is `kludge <file>[:line[:col]] ...`
(`ClientMode::Edit`), sent right after `Attached` the way `OpenTab` is:
paths absolute (resolved in the client's cwd), positions 1-based.
`WireFrontend::absorb` parks it, `App::run` takes it through
`Frontend::take_open_files` and the session becomes an edit session
(kludge-core's "Edit sessions"). `ServerMsg::Quit { code }` (v16; was a
unit variant) carries the exit code the client exits with: 0, 1 for an
edit session's `:cq` or a session that failed or panicked.

`ClientMsg::Switch(id)` / `ServerMsg::SwitchTo { id }` (v12, attached
clients) are the session switcher's move. The App runs in the server, but
only the session's **reader thread** owns the client's socket (it sits in
a blocking read, so nothing else can take the read half from it), so the
switch is a round trip: `WireFrontend::session_op(Switch)` sends
`SwitchTo { id }`, the client answers `Switch(id)` on the same
connection (`client::switch_reply`), and the reader that reads it calls
`hand_over`: refused (the reader keeps reading, the session gets
`SessionInput::SwitchRefused` and the switcher shows why) when `id` is
gone, is this session, or has a client; else it takes the write half out
of the old session's `out`, writes `Attached { session_id: id }` and
binds both halves to the target with `SessionHandle::try_attach_client`
(a compare-and-swap on `attached`, so two clients can't both win) - the
target repaints as on `--attach`, the old session gets `Detached` and
keeps running. The reader tracks the client's size from `Resize` so the
target gets current caps.

## Modules

- **`proto`** — `ClientMsg` / `ServerMsg` / `ClientOp` / `TermCaps` /
  `ClientSettings`, plus `PROTOCOL_VERSION`.
- **`cell`** — `WireCell` / `WireColor`, the wire form of a ratatui cell.
- **`codec`** — `u32` length prefix + bincode body.
- **`backend`** — `WireBackend`, the server-side ratatui backend. The
  `Frame` it sends carries the cursor (`cursor`, `cursor_visible`: what
  ratatui's `draw` set - hidden when no input placed it); a draw that
  changes no cell but moves or hides the cursor (a `Left` in an input)
  still sends one cells-less frame, once (`sent_cursor`, reset by
  `clear`). The client blits the cursor only while `cursor_visible`.
- **`frame_queue`** — the session's bounded outbound stream:
  `channel() -> (FrameSender, FrameReceiver)`, `FrameSink` (what
  `WireBackend` sends into: a `FrameSender` in the server, a plain
  `mpsc::Sender<ServerMsg>` in tests), `RepaintHandle` (`take_repaint`,
  `coalesced`, `queued`). See Gotchas.
- **`glyphs`** — `GlyphWidths`, the probe's pure halves
  (`build_probe_bytes` / `parse_cpr_replies` / `classify`) and
  `NormalizingBackend`.

## Glyph widths (`TermCaps.glyph_widths`)

Some terminals advance two cells for characters ratatui budgets one
for (ambiguous width: `… — → ▾ é` ...). The client measures its tty
once per attach (`kludge-core/src/glyph_probe.rs`, after `Welcome`,
raw mode + alt screen, before `Caps`): one write of `ESC[H` then `CR <glyph> ESC[6n`
per probe char, then `CR ESC[2K`; replies are read for up to 400 ms and
the tty is drained so no stray byte becomes a key event. `classify`
turns the advances into `GlyphWidths { wide_ranges, borders_wide }`;
no responder, a wrong reply count, or a control `a` that isn't one
cell all mean "empty".

The widths are **view state**: each session wraps its `WireBackend` in
`NormalizingBackend` (standalone wraps `CrosstermBackend` the same
way), and `absorb(Attached)` replaces them on every re-attach. In
`draw` it rewrites each diff cell whose symbol is one ratatui cell wide
and starts with a char in a wide range to an ASCII stand-in, keeping
style and skip. ASCII, box-drawing / block elements (U+2500..U+259F),
`skip` cells and genuinely two-cell symbols are never touched; empty
ranges skip the scan entirely. Tables are code points, not literals,
so the glyph source-scan guard stays green. Adding the field bumped
`PROTOCOL_VERSION` to 3. Adding `SessionInfo.buffers`, `Attach::Control`
and the control messages (`EndSession`, `EndDetached`, `Status` →
`Ended`, `Status(ServerStatus)`) bumped it to 4. The split handshake
(`Welcome { client }`, `Caps`, `Attached`) and `ConfigPut` /
`ConfigPutOk` bumped it to 5; `OpenTab` to 6; `EnvPut` / `EnvPutOk` to 7;
`EnvPut.section` and the session child env on `ClientOp::ShellSuspend` /
`SuspendAndRun` (`env`, applied by whichever process runs the op) to 8;
`HttpImport` / `HttpImportOk` to 9; `DbOp` / `BundleImport` to 10;
`SessionInfo.built_tabs` (lazily built tabs, `kludge server status`) to 11;
`ClientMsg::Switch` / `ServerMsg::SwitchTo` (the session switcher) to 12;
`ClientMsg::KgIndex { roots, reset }` / `ServerMsg::KgIndexed(Vec<(PathBuf,
Result<KgIndexStats, String>)>)` (`kludge kg index` against a running
server: the server's shared code index runs it on the control
connection's thread, empty `roots` = every root; `KgIndexStats` is a
plain copy of the index's stats so this crate needs no index
dependency; codec tests `control_messages_round_trip` (the request) and
`welcome_carries_client_settings` (the reply)) to 14;
`ClientMsg::NotesAdd { note: NoteDraft }` / `ServerMsg::NoteAdded { id
}` (`kludge notes add` against a running server, K2: the server's store
and resident model, on the control connection's thread; `NoteDraft` is
a plain copy of the Notes tab's `NewNote`) to 15;
`ClientMsg::OpenFiles` / `OpenFileTarget` and `ServerMsg::Quit { code }`
(the edit session, codec test `edit_session_messages_round_trip`) to 16;
`ClientMsg::EnvEdit` / `EnvEdit` / `ServerMsg::EnvEditOk(EnvEdited)`
(`kludge profile set` / `unset`) to 17; `ClientMsg::HttpCurlImport` /
`CurlImport` / `ServerMsg::HttpCurlImported(CurlImported)` (`kludge http
import --curl`; codec tests `control_messages_round_trip`,
`welcome_carries_client_settings`) to 18; `ServerStatus::json` (the
status as one JSON object: `kludge server status --json`, and `kludge
embeddings check` reading the server's re-embed; codec tests
`control_messages_round_trip`) to 19; `ClientMsg::OpenTab.targets`
(`kludge --tab http --request <path> --profile <p>`, `kl http open`;
codec tests `open_tab_with_targets_round_trips`, `the_protocol_is_20`)
to 20; `ClientMsg::HttpUrlImport(UrlImport { text, definition, source })`
/ `ServerMsg::HttpUrlImported(UrlImported { collection, source,
definition, created, requests, added, updated, removed, kept, paths })`
(`kludge http import <url>`, 7.7: the CLI fetches, the server stores
with `import::import_spec`; the definition's text crosses, the user's
token never does; `UrlImport`'s `Debug` shows the URLs and the text's
length only - codec tests `control_messages_round_trip`,
`a_url_import_debug_never_shows_the_definition`, `the_protocol_is_21`)
to 21; the editor's `debug-set:<json>` target (8.0) to 22;
`CurlImport.entry` / `.profile`, `CurlImported`'s entry result (`kind`,
`matched`, `entry`, `vars`, `headers`, `dropped`, `body`, `updated`; a
hand-written `Debug` naming vars, never values) and
`ClientMsg::HttpEntryDelete { collection, name }` ->
`ServerMsg::HttpEntryDeleted { collection, entry }` / `Refused` (8.1,
HTTP entries: `kludge http import --curl` saving an entry, `kludge http
entries delete`; codec tests `control_messages_round_trip`,
`welcome_carries_client_settings`, `a_curl_import_debug_never_shows_a_value`,
`the_protocol_is_23`) to 23; `KgIndexStats`'s per-reason counts
(`excluded_dirs`, `excluded_files`, `too_large`, `binary`, `secret`,
`generated`) and `files_same_content` (8.3, what an index run kept out
and did not re-embed; codec tests `welcome_carries_client_settings`,
`the_protocol_is_24`) to 24; `HttpProviderSave` (8.4) to 25;
`HttpFlowsAdopt` (8.9) to 26; `ClientMsg::DebugSetEnded { set, app,
reason }` -> `ServerMsg::DebugSetEnded { sessions }` / `Refused` (8.15,
`kludge debug --set <s> --ended <app> [--reason -]`: a launcher tells
the session holding a debug set that an app ended; control-only; the
`Debug` shows the reason's length, never its text - codec tests
`control_messages_round_trip`,
`a_debug_set_ended_debug_shows_the_reason_length_only`,
`the_protocol_is_27`) to 27, with `ClientMsg::DebugSetRelaunch { set,
open }` -> `DebugSetRelaunched { sessions }` and `ClientMsg::DebugSetClose
{ set }` -> `DebugSetClosed { sessions }` and `ClientMsg::DebugSetJoin {
set }` -> `DebugSetHolders { detached, attached }` (`kludge debug --set
<s> --join`: which sessions hold the set, split by whether a client is
attached; nothing handed) (8.15 too, still unreleased, so no bump). An older server meets a 7.4 client at the handshake: `Hello`'s
protocol differs, so it refuses before `Welcome` with the stale-daemon
message (`kludge server restart`) - the new `OpenTab` never reaches it.

## Why the cell types are mirrored

ratatui *does* derive serde for `Cell` behind its `serde` feature, but
`Color`'s `Deserialize` is built on `#[serde(untagged)]` (it accepts
both `"#FF00FF"` and the pre-0.26 `{"Rgb": [...]}` shape). Untagged
enums need a **self-describing** format; bincode is not one, so
decoding would fail at runtime. `Modifier` has the same hazard — it's a
bitflags type whose serde shape depends on `is_human_readable`.

Mirroring is also much denser, which matters when this is the per-cell
payload of every frame: a colour costs 1–4 bytes instead of a 7-byte
`"#FF00FF"` string. And because the mirror types are ours, the protocol
stays stable across ratatui upgrades instead of silently changing shape.

`crossterm::event::Event` **is** sent using its own derives — none of
them rely on `untagged`. A test in `codec.rs` pins that, because the
bitflags fields (`KeyModifiers`, `KeyEventState`) are exactly the kind
of thing that changes shape quietly.

## `Cell::skip` carries the images

`ratatui-image` renders by writing a whole escape sequence into one
cell's `symbol` and marking the cells it visually covers as `skip`.
Inline images therefore survive the trip only because `WireCell` carries
both fields. `cell.rs` has a test that round-trips a Kitty sequence.

## Client-side operations

Some work needs a real tty the server doesn't have. `ClientOp` maps 1:1
onto the `TabAction` variants that tear the TUI down and hand the
terminal to a child process:

| `ClientOp`       | Raised by                                    |
| ---------------- | -------------------------------------------- |
| `SuspendAndRun`  | `TabAction::SuspendAndRun` (DAP installers)  |
| `FzfSelect`      | `TabAction::FzfSelect` (explorer `f`)        |
| `ShellSuspend`   | `!` suspend-to-shell                         |

`SuspendAndRun` and `ShellSuspend` carry `env`: the session's child env
(`SessionCtx::child_env`, its active profile's `env` part). The process
that runs the op (the client, or the standalone frontend) applies it on
top of its own environment - a value overrides, an empty value unsets -
so `!` and installers see the profile like the inline terminal does.
`FzfSelect` doesn't (its producer is an internal file lister).

The server sends `RunOnClient`, blocks that session (buffering input
events so no keystroke is lost or reordered), and waits for `OpResult`.
There is deliberately no timeout — the user may sit in that shell as
long as they like.

## The client's paint loop (kludge-core `client.rs`, 8.2)

The main thread sleeps in the socket read (a 256 KiB `BufReader`), takes
every message already there (`more_waiting`: buffered, or a zero-wait
`poll` on the socket), and paints once. The `kludge-client-input`
thread reads the tty and writes each key (a resize as
`ClientMsg::Resize`) straight to the socket through the shared write
half (`SharedWriter`, one whole message per lock; the paint loop writes
`OpResult` / `Switch` through it too) - a key never wakes the paint
loop, and a frame wakes only it: two thread hops on the client where
there were four. Until 8.1 the loop polled the tty for 16 ms between
drains, so the frame answering a key - which lands a few ms after it -
waited out the rest of that poll (pty smoke: key -> first byte p50
19 ms on any file). A resize: the input thread sends the size, the
server answers with `Redraw`, which re-measures the terminal and
resizes the mirror. A tty error: the input thread stores it in the gate
and shuts the socket, so the paint loop's read returns and reports it.

**No size is lost (8.20.0).** `Caps` carries the size read right before
it is sent, and after every poll (an event or the 50 ms timeout) the
input thread reads the tty's size again and sends `Resize` when it
differs from what the server was told (`input_loop_with`,
`size_to_report`; one `ioctl` per poll). crossterm installs its SIGWINCH
handler only at the first poll, so a resize between the client's start
and that poll was lost: through 8.19.1 the size was read before the
server's start, the handshake and the probes (2 s and more against a
Ply pane before its window shows, which answers no query), and the
session drew 80x24 in a corner of the window for good. Test:
`client::tests::the_input_thread_reports_a_size_the_server_was_never_told`;
pty table in the 8.20.0 CHANGELOG entry.

**Raw mode before any probe (8.20.0).** `ratatui::init` comes first, then
`probe_terminal` (kludge-core main.rs): a `CSI 5 n` with no answer in
600 ms (`glyph_probe::terminal_answers`) skips both probes. Through
8.19.1 `Picker::from_query_stdio` ran first, in cooked mode, against a
tty that answered nothing; its reader thread outlived its 2 s timeout
blocked on stdin, ate the first key the user pressed, and put back the
termios it had found - cooked, echo on - under kludge's raw mode: every
later key echoed over the frame (`^[[B^[[A`) and waited for a newline.
The input thread polls the tty in `INPUT_POLL` (50 ms) slices and checks
an `InputGate` between them: a `RunOnClient` op `pause()`s it (returns
once it is parked - a child gets the tty to itself) and `resume()`s
after; `attach` `stop()`s it before `ratatui::restore()`, so nothing
reads the tty once the shell has it back. Test:
`client::tests::the_input_gate_parks_resumes_and_stops_the_reader`.

The terminal is `ClientTerminal` (crossterm over a 256 KiB
`BufWriter<Stdout>`: std's stdout is a 1 KiB line buffer, which split an
8 KB scroll frame into 8 writes a terminal could paint between), and
`blit` wraps each frame in a synchronized update (DEC 2026,
`BeginSynchronizedUpdate` / `EndSynchronizedUpdate`): a terminal that
supports it keeps the old screen until the whole frame is in; others
ignore it.

## Protocol versioning

`PROTOCOL_VERSION` is bumped whenever anything in `proto` changes shape.
Client and server come from the same binary, so a mismatch means **a
stale daemon is still running after a rebuild** — by far the most common
snag while developing. The handshake refuses with a message naming both
versions and telling the user to run `kludge server restart`.
Protocol 15 (K2, 5.1) added `ServerStatus::index` (`kludge server
status`'s index line).

## Gotchas

- **Sends are best-effort.** A session outlives its client, so frames
  rendered while detached go nowhere. That's the design, not a failure.
- **The outbound queue is bounded, and a dropped frame costs a full
  repaint** (`frame_queue`, the memory rule). Frames are cell diffs
  against the client's mirror, so one cannot simply be dropped. A client
  that stops reading lets at most `MAX_FRAMES` (64) frames or
  `MAX_CELLS` (256k) cells queue; past either, the queue removes every
  queued `Frame` and `Redraw` (all other messages keep their order),
  sets `repaint`, and drops each further `Frame` until a `Redraw`
  arrives. The session's `WireFrontend::redraw_requested` sees
  `take_repaint()` and calls `terminal.clear()`, which sends that
  `Redraw` (the client clears its screen and mirror) and empties
  ratatui's previous buffer, so the next draw sends every cell. The
  client ends on the latest picture, whatever was dropped. Tests:
  `frame_queue::tests::{under_the_bound_every_message_keeps_its_order,
  past_the_bound_frames_coalesce_and_the_rest_keeps_its_order,
  the_cell_bound_holds, a_stalled_client_ends_with_the_last_picture,
  the_receiver_ends_with_the_sender}`.
- **After a resize, always force a full repaint.** ratatui diffs against
  its previous buffer; painting new geometry against the old one leaves
  debris on the client's screen. `WireBackend::resize` records the size,
  and the caller must follow with `Terminal::clear`.
- **A `0x0` terminal is a real thing.** `crossterm::terminal::size` can
  succeed and still report zero on a pty whose window size was never
  set. The client treats that as "unknown" and falls back to 80x24;
  passing it through renders nothing at all.
