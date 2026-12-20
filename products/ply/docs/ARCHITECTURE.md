# plyterm architecture

How the code is organised, what each crate owns, and the reasoning
behind the non-obvious choices. Read this when you want to change
something below `ply-gui::app.rs` — most user-facing changes don't
need it.

## Process model

Two long-running processes plus on-demand workers:

```
                       ┌──────────────┐
                       │  plyterm (GUI)  │   one per OS window
                       │  winit/wgpu  │
                       └──────┬───────┘
                              │ postcard frames over Unix socket
                              │ (~/.ply/plyd.sock)
                       ┌──────▼───────┐
                       │   plyd      │   one per user account
                       │  (daemon)    │
                       └──────┬───────┘
                              │ PTY master ↔ slave per pane
                              │
                       ┌──────▼───────┐  ┌──────────────┐
                       │ user shell   │  │ ply-ai      │   pane commands
                       │   (zsh/…)    │  │ (when ⌘i)    │
                       └──────────────┘  └──────────────┘
```

- **GUI** owns the wgpu surface, glyph atlas, input dispatch, and
  the ANSI parser. It's stateless across runs: the next launch
  re-attaches to the daemon's view of the world.
- **Daemon** owns the PTYs and keeps a `ply-term` state machine per
  pane. On attach it sends a clean re-render of each screen
  (`Term::dump_state`) rather than raw output bytes, the way tmux
  does — so a client never starts mid-escape-sequence. Layouts (tree,
  names, each pane's cwd, its last screen) persist to the encrypted state. A daemon
  restart respawns every shell in its saved directory with a fresh
  prompt.
- **ply-ai** is just another process the daemon spawns into a pane.
  No special integration — the GUI uses the existing `SplitPane`
  protocol with a `cmd` override.
- **Remote windows** (`ply attach --host H`): the window's transport is
  `ssh -T -o BatchMode=yes … H ply __bridge` instead of the Unix socket
  (`client::Transport`); the frames are the same. `ply __bridge`
  (`bridge.rs`) on H reads the window's `Hello` and refuses with one
  `Error` frame, before connecting, unless the window speaks the running
  plyd's protocol: plyd publishes `<version> <protocol>` in `version`
  beside its socket at start and after a hot-swap adopt, and removes it
  on shutdown (a file older than the socket is a dead daemon's and is not
  trusted). The window's own `Hello` never reaches plyd: the bridge
  greets it with a `Hello` of plyd's own release and protocol, as the
  file says, so a window of another release (same protocol) is served
  and a plyd never sees a release that would make it step aside. Past
  the gate the bridge copies bytes both ways, adding none. `ply ls`,
  `send`, `run`, `rename` and `close-pane` take `--host` and go through
  the same ssh and gate (`cli::Remote`), one ssh per command. A remote window never starts, stops, swaps or
  follows a daemon, never touches this machine's attach lock,
  open-windows record or last session, and refuses the actions that read
  this machine's disk for a remote pane (`remote::refusal`). A dropped
  link reconnects with one ssh at a time (`client::remote_delay`: 0.5 s
  doubling to 5 s for the first minute, then to one a minute, for up to
  a day; a key in the window tries now, once a second at most) and
  re-attaches the same session. A refusal is final: the bridge's, and
  ssh's own when it reads as an authentication or host-key failure
  (`remote::ssh_failure`), so a revoked key is one failed login on the
  other machine, not thousands. The one exception is "no plyd running"
  (or one bound and not yet publishing its release), which is how a plyd
  restarting looks: a window that was attached waits on it for two
  minutes from the first time it is said, at the first minute's pace
  (`client::DAEMON_WAIT`), and a first attach still fails at once.

## Crate map

```
crates/
├── ply-core/         # PaneId, Color, NamedColor, Cell, Flags
├── ply-protocol/     # postcard wire types (ClientMsg, ServerMsg, …)
├── ply-mux/          # Session/window/pane tree + layout math
├── ply-config/       # ~/.ply/config.toml schema + defaults
├── ply-term/         # vte-based ANSI parser + grid + scrollback
│                      # + Kitty graphics decoder
├── ply-palette/      # `:`-prefix command parser
├── ply-finder/       # file walker / ripgrep / nucleo fuzzy
├── ply-daemon/       # plyd main + connection handlers + storage
├── ply-gui/          # plyterm main + renderer + app event loop
└── ply-ai/           # ply-ai REPL + provider clients
```

Dependency rules:

- Nothing in `ply-protocol`, `ply-core`, `ply-mux`, or
  `ply-config` knows about rendering or PTYs. They are leaf libs
  consumed by everyone.
- `ply-term` is the parser; it has zero networking / PTY code.
- Both `ply-daemon` and `ply-gui` depend on `ply-term`. The daemon
  parses to keep screen state for attach / resync; the GUI parses to
  render. (Version-mismatch restart in the handshake means a parser
  change bounces the daemon automatically on next launch.)
- `ply-ai` depends only on `ply-protocol` (pane ids in the
  `PLY_AI_ORIGIN_PANE` handshake) — it runs and tests standalone
  with no GUI / daemon.

## Rendering pipeline (`ply-gui::render`)

Per frame, in order:

1. **Pre-pass: image bucket + coverage.** Walk `decoded_images`,
   group by pane, sort each pane's group by `z_index`. Compute
   per-pane `HashSet<(col, row)>` of cells under any image so the
   bg-rect + glyph passes can skip them.
2. **Pane pass**: `update_pane` for each pane. Per-row content
   hash → if unchanged, reuse the cached buffer. Otherwise, mark
   row for parallel reshape. Within the loop, push:
   - cell bg rects (suppressed for covered cells),
   - cursor decorations (block fill / bar / underline / hollow),
   - copy-mode cursor outline,
   - underline rects only when there's a visible glyph and the
     cell isn't covered.
3. **Parallel reshape**: rayon `par_iter_mut` over rows flagged in
   the previous step. Each rayon worker uses a thread-local
   `FontSystem` since cosmic-text isn't Sync. p95 ~60 ms maximised.
   Glyph x comes only from shaper advances, so after the first shape
   `RowShaper::shape` sums each cell's glyph advances and, for any
   cell more than 0.5 px off `cols × cell_width` (fallback fonts),
   gives that cell its own span at `font_size × expected / actual`
   (clamped 0.25–2.5, wide enough for powerline arrows) and shapes once more. Rows that already fit take
   one pass. `PLY_GLYPH_SNAP=off` skips it.
4. **Solid quads**: `quads.update` — uploads `Vec<Rect>` to a
   single vertex buffer; one draw call.
5. **Image pipeline**: `image_pipeline.prepare` writes vertex data
   for the per-frame `Vec<ImageDraw>`; per-image `BindGroup` is
   bound at draw time. Drawn between bg quads and text glyphs.
6. **Text**: `glyphon::TextRenderer` renders the per-row buffers
   into the atlas; one draw call.
7. **Overlays**: tab strip (top, bottom, or none with the sidebar /
   hidden settings — `Chrome` holds the geometry every offset and
   hit-test reads), palette, finder card, which-key sheet, the hidden
   bar's tab popup and mode badge, the ⌘t / ⌘s tab sidebar
   (`sidebar.rs` holds its list and key state machine; it is also the
   only session picker — the `sessions` action opens it searching, with
   any `tab_bar` — and the finder card's tree is left only for `move
   pane to`), help overlay —
   each contributes more rects + text areas. The sheet, the popup and
   the sidebar lay over the grid rather than reserving rows (the PTY
   must not resize because ⌘ paused), so pane text is clipped out from
   under them: the sheet by the rows' bottom bound, the popup and the
   sidebar by splitting each row they cross into the stretches either
   side. The sidebar is the terminal's own glass (its background at
   `bg_opacity`), so while it is up the frame clears to nothing and the
   window's background is drawn as rects round the panel
   (`window_bg_around`); two layers of it would add up to a near-opaque
   panel.

   `Chrome` takes the side padding (`[window] padding`) and the
   top / bottom padding (`padding_y`, 0 by default) separately, so with
   no title bar row 0 sits on the window's top edge and the bottom keeps
   only the sub-row remainder. Tiled panes have no frames: panes tile
   with no gap, so per-pane frames ran side by side into a doubled
   line. `pane_dividers` draws one `t`-thick line (whole device px,
   `t` = the scale factor rounded) centred on each boundary between
   tiled slots (a stack's slot includes its title bars), running on
   through the padding to the edge of the area the grid owns, and none
   along the window's edges. The focused pane's sides are drawn over in
   the accent, as far as each side goes; where a focused side meets the
   window's edge a two-row accent bracket runs along that edge into the
   pane (not along a tab strip's hairline), so a single divider still
   says which side has focus. One tiled pane gets no lines. Only floats
   keep a frame, `pane_border`, 1 physical px outside the cell rect and
   kept inside the window. Tiled cells are drawn first, then the
   dividers, then the floats. `edge_bleed` runs a program-painted
   background in the grid's first and last columns on through the side
   padding to the window's edge, so an editor's theme doesn't leave a
   strip of translucent window background down each side. The bell's
   flash is a separate frame on the window's edges
   (`bell_flash_border`).

### Why per-row buffers?

A whole-pane single `Buffer` triggered `set_rich_text` over ~5000
cells on every keystroke (600 ms+ release). Switching to one
buffer per row + an FNV content hash gates reshape to just the
rows that actually changed. Combined with rayon parallelism, this
took p95 frame time from 269 ms → ~60 ms on the worst-case
maximised grid.

### Why thread-local FontSystem?

`cosmic_text::FontSystem` isn't `Sync` and `set_rich_text` /
`shape_until_scroll` both take it as `&mut`. Serialising behind
a Mutex would erase the parallelism. Each rayon worker gets its
own; `prewarm_font_systems()` runs at startup so the first heavy
frame doesn't pay the initial font-scan cost.

## ANSI parser (`ply-term::Term`)

`vte` 0.13 tokenises the byte stream into events; plyterm handles them:

- `Perform::print` writes a cell.
- `Perform::execute` handles control characters (BEL, BS, CR, LF,
  HT, …).
- `Perform::csi_dispatch` implements cursor moves, SGR, DA1/DA2,
  DSR, XTVERSION, DECSCUSR, DECSET/DECRST, scroll regions, …
- `Perform::osc_dispatch` handles OSC 0/1/2 (title), OSC 10/11/12
  (color queries), OSC 52 (clipboard — sniffed downstream in the
  GUI, not in the parser).
- `Perform::esc_dispatch` covers ESC ( <final> (SCS for charset
  switches; emacs needs `ESC ( 0` → DEC Special Graphics).

### APC pre-filter

vte 0.13 maps every byte of an APC payload (`\e_…\e\\`) to
`Action::Ignore`. The Kitty graphics protocol rides inside APCs,
so we'd lose every image transmission to the parser.

Solution: an `ApcScanner` state machine inside `Term::feed`
pre-filters the byte stream. False ESC + `_` sequences flush the
buffered bytes back to vte in order. Real APCs accumulate into
the scanner's own buffer; on terminator we split into `(keys,
payload)` and run the Kitty graphics handler.

### Kitty graphics phases

Implemented in five layered passes:

1. **APC pre-filter** + key parsing (`i`, `m`, `f`, `a`, `s`, `v`).
2. **Decode pipeline** — base64 + image-crate decode on a rayon
   worker; emits `UserEvent::ImageDecoded` into the GUI's event loop.
3. **Textured-quad render** — one `wgpu::Texture` per image,
   per-image `BindGroup`, drawn between bg quads and glyphs.
4. **Placement protocol** — `r=` / `c=` cell sizing, `z=` order,
   `a=d` delete, cell coverage hashing (so glyphs don't overdraw).
5. **Query / transmit-store / LRU** — `a=q` OK responses, `a=t`
   transmit-only with `hidden=true`, `a=p` place-by-id flipping
   `hidden=false` + updating coords, 256 MiB byte-budgeted LRU
   over `decoded_images`.

Code lives in `ply-term/src/term.rs` (parsing) and
`ply-gui/src/{app.rs,render.rs,image_pipeline.rs}` (rendering).
See [`feedback_kitty_apc_filter.md`](../../.claude/projects/-Users-vgupta-source-rust-term/memory/feedback_kitty_apc_filter.md)
in the auto-memory for phase-by-phase implementation notes.

## Multiplexer (`ply-mux` + `ply-daemon::mux`)

`PaneTree` is a tree of leaves, splits, and stacks (`Stack { panes,
active }`: one slot, only the active member gets a content rect from
`layout`; `stack_bars` yields the one-row title bars of the rest). Leaves are
`PaneId`s; splits carry a `SplitDir` (vertical line → side-by-side
panes, horizontal line → stacked) and a ratio.

`Tree::layout(rect)` walks the tree into a `Vec<(PaneId, Rect)>`.
`Tree::resize(pane, dir, delta)` finds the nearest ancestor split
matching `dir` and bumps its ratio.

The daemon's `Session` holds:

- `windows: Vec<Window>` + `active` — tabs. Each `Window` has its own
  `tree: PaneTree`, `focused`, `zoomed: Option<PaneId>`, `sync` flag,
  and a `floating` list of `(PaneId, Rect)` drawn above the tree
  when `floating_visible`. A pane belongs to exactly one window,
  either in its tree or its floating list.
- `Window::master` — dwm tiling. The tree stays the source of truth;
  `Session::apply_layout` (which every mutation path reaches before it
  persists or broadcasts) calls `Window::retile`, and
  `PaneTree::retile_master` rebuilds the tree in master shape from its
  *units* (leaves and whole stacks, in order) only when the shape is
  off — so a resized stack keeps its ratios. Arrivals go through
  `Window::place`, which inserts at the head (the master) in this mode
  — or at the tail when `[layout] new_pane = "stack"` — and splits off
  the anchor otherwise. `Window::masters` is dwm's nmaster: the shape
  check and the rebuild take it, so the first *n* units form the left
  column; it is set from `[layout] masters` when the mode comes on and
  moved by `IncMasters`. `Window::new` reads `[layout] tiling` so a
  tab starts in the mode (the default), and `LayoutSnapshot::protocol`
  stamps every saved layout: `Mux::rebuild_windows` converts the free
  tabs of a layout stamped below 16 once, on both the restore and the
  hot-swap path, and leaves a current daemon's "off" alone.
- `client_focus: HashMap<conn, PaneId>` — per attached client. The
  session's `active` / `Window::focused` are the default (last
  activity) used for new attaches and persistence; every op takes the
  connection id and every `Layout` is sent as `snapshot_for(conn)`,
  so two windows on one session keep independent focus.
- `client_sizes` — the session runs at the smallest attached window.
- `PaneTree::from_preset` rebuilds a window's tree for the `layout`
  command (even / main / tiled shapes).
- `panes: HashMap<PaneId, Arc<Pane>>` — actual PTY-owning struct,
  shared across windows.
- `pane_names: HashMap<PaneId, String>` — user-visible labels.
- `events_tx: broadcast::Sender<SessionEvent>` — what the GUI
  subscribes to.

A pane's PTY reader thread loops on `read`, feeds the daemon-side
`Term`, and broadcasts `Output { pane, seq, bytes }` — feed and
publish under the one term lock, so events are in the order the
daemon's screen saw them. `Pane::resize` publishes `Resized` the same
way, and a dump (`Pane::dump`) records the `seq` it reflects. A client
that attaches, or falls behind, gets `PaneResized` + `PaneReplay`
per pane and its connection task then drops queued events at or below
that `seq` — nothing is applied twice. Each connection drains the
broadcast into a backlog of its own (`connection::Backlog`) and writes
the window from it, so a window that stops reading (a stalled link
behind a bridge) holds at most `BACKLOG_MAX` (4 MiB) of output; past
it the queued output is dropped and the window is resynced. A frame
that can't be written for `STALL_MAX` (5 minutes) drops the
connection. The rest is
forwarded as `ServerMsg::PaneOutput` / `PaneResized`, and the GUI's
main thread feeds its per-pane `Term` replica; `PaneResized` is the
only thing that sizes a replica, never the `Layout` that follows it.

Persistence: `Storage` (SQLCipher, `state.db`; the key in the keychain,
`keystore.rs`) saves layouts (`postcard::to_allocvec` of
`LayoutSnapshot`, including per-pane cwd) on every mutation and every
5 s when the snapshot changed, and each pane's screen every 30 s and on
a clean shutdown. A state it can't open leaves persistence off for the
run; see `docs/security.md`.

### Daemon upgrade (hot-swap)

plyd owns every PTY, so stopping it ends every shell. Instead it
replaces its own code in place (`mux::hot_swap`): same pid, so the
shells stay its children and `waitpid` / `tcgetpgrp` keep working.
Three triggers share the one path — `SIGUSR1` (the installer, no
socket needed), `ClientMsg::UpgradeDaemon` (the palette's `upgrade`),
and a `Hello` from another release when the plyd on disk is no longer
the file this image started from (sha256 taken at startup). It only
ever execs its own path (`current_exe`, or `PLYD_EXEC_PATH` in tests).

1. Preflight: `<path> --version` must say `plyd …` and `handoff 1`,
   so a truncated file or a plyd from before hot-swap is refused
   before anything is touched.
2. `persist_with_replay` and collect each session's panes, one
   session lock at a time; then, synchronously, lock every pane's term
   and dump it (`Term::dump_state`, scrollback included).
3. Write the handoff manifest (`handoff.rs`: magic, framed postcard)
   next to the socket; clear `FD_CLOEXEC` on the PTY masters and the
   listening socket only; `execv` itself with `--adopt <manifest>`,
   with SIGTERM/SIGINT/SIGUSR1 blocked across the exec.
4. The new image installs its signal handlers, unblocks them, wraps
   the inherited listener (clients that connected meanwhile wait in
   its backlog, so `ply` never sees a refused connect and never spawns
   a second daemon) and rebuilds each session from its saved layout
   with pane ids kept, attaching `pty_adopt::AdoptedMaster` /
   `AdoptedChild` to the inherited fds and pids. It writes `ok <ver>`
   to `swap-status` for the installer.

If anything fails before the exec returns, it is all undone (CLOEXEC
restored, manifest removed, `failed <why>` in `swap-status`) and the
old image keeps serving. Clients see EOF and reconnect (`client.rs`,
connect-only with backoff); a window of the release the daemon was
swapped *from* is served rather than stepped aside for.

The window then follows (`ply-gui::follow`, since 3.14.1). The
reconnect's `Hello` carries the daemon's release (a refusal over another
protocol names it too: `… (plyd X)`); if that differs from the window's,
or the `ply` at the path the window started from is no longer the file
it runs (dev, inode, size, mtime noted at startup), the window asks that
binary `--version` and, if it is the daemon's release, `execv`s it in
place: same pid, `-f attach <session>`, every other fd close-on-exec,
and its geometry, focused pane and keyboard focus in `PLY_FOLLOW_*`. The
daemon build (`<release> <file id>`) goes along as `PLY_FOLLOWED`, and
one already tried is never tried again, so a binary that can't serve the
daemon leaves the window up, saying so, rather than looping. Windows
from before 3.14.1 can't; the installer relaunches them (on Linux from
`/proc`: the window's environment and session, `setsid`, then SIGTERM to
the old one once the new one is attached). Known gap: a
chunk the old reader had already `read()` but not fed when the terms
were locked is lost from the daemon's screen — at most one per pane,
healed by the program's next repaint.

### Finished-task notices (`ply-daemon::notices`, since 3.19.0)

The daemon's own terms do the noticing, so it works for panes no window
is attached to. Each term, with `record_notices` on, queues a
`ply_term::Notice` when an `OSC 133 D` closes a command its `C` started
(exit, milliseconds since the `C`, command line) and when a program
sends `OSC 9` / `777;notify` / `99`; its bell count is drained too. The
PTY reader publishes them as `SessionEvent::Notice` on the pane's
session bus, and the session's supervisor decides (`notices::decide`):
a pane a focused window shows gets nothing; any other gets a mark
(`Mark::Done` / `Failed` / `Attention`, latest wins) in the daemon-wide
`Notices`, and a desktop notice when `[notify]` wants one (a command
past `min_seconds`; attention at most every 10 s per pane). "Shows"
uses each attached connection's own tab (`Session::win_for`) and
`Window::shown_panes` (a zoom shows one pane, a stack its active member,
floats only while their layer is up); "focused" comes from the window
(`ClientMsg::WindowFocus`, after every attach and on every change).
Marks clear when a focused window shows the pane (attach, focus, any
`Layout` event) or the pane exits. The window that gets the notice
decides how it shows (`ply-gui` `notify::deliver`): in front, a toast
it draws itself (`toast.rs`, laid out in cells by `render.rs`
`compose_toasts`, one of the holes grid text is cut around); in the
background, the desktop banner and a toast waiting for focus. The
window checks plyd's "not looking" against its own view: a notice about
any pane of the tab it shows while it has the keyboard (behind a zoom,
a stack or a hidden float too, which plyd's per-pane rule counts as
unseen; or crossing a tab switch on the wire) is dropped, and so is a
waiting one whose tab is on screen when focus returns. A toast goes on
Esc (the newest only), a click, its tab coming on screen in the focused
window, or its mark clearing (another focused window showed it, or the
pane is gone) — never by being pushed out by newer ones (up to 16 kept,
the newest three drawn); plyd sends notices while either kind is on
(`Notify::notices`).

Programs that report nothing (Claude Code between turns, a REPL, a TUI)
are caught going quiet, like tmux's monitor-silence. Each `Pane` has a
`notices::Activity`: the PTY reader stamps it once per chunk read and
`write_input` once per write, and output within `ECHO` (1 s) of input
is the program answering a keystroke and isn't counted. A busy stretch
is counted output with no gap over `[notify] quiet_seconds`; once
nothing has counted for `quiet_seconds`, the stretch ends, and if it
ran `min_seconds`, no `Done` came within `quiet_seconds` of its end and
the pane's foreground isn't the shell at its prompt, `Pane::check_quiet`
publishes `Happened::Quiet` (mark ✓, desktop at most every 30 s per
pane) through the same supervisor path. No timer of its own: the
session's 500 ms `sync_tick` in `periodic_flush` asks each pane, reads
`[notify]` only when a stretch is open, and calls `Pane::status` (two
syscalls) only when one ends. `Activity` is not in the hot-swap
manifest; a stretch open across a swap is simply not reported.

Connections that attach (windows) get `ServerMsg::Marks` (every mark,
whenever it changes) from `connection::pump_notices`; a desktop notice
(`ServerMsg::Notice`) goes to one window only, the focused one or else
the first attached, whatever session each is on (none open: the mark
only, and the rate limit isn't spent), which posts it as Plyterm through
the UserNotifications framework when it runs from Plyterm.app
(`ply-gui::notify_macos`) and otherwise runs `osascript` / `notify-send`
(`ply-gui::notify`, rate-limited, never blocking). One-shot CLI
connections never attach and never see either. Protocol 28 (30 added
`NoticeKind::Quiet`); the usual handshake keeps a window and a daemon
of different protocols from ever talking (a window follows the daemon
to its build). Across a hot-swap each `HandoffPane` carries the
running command's start and line and the pane's mark (appended fields;
a 3.18 manifest decodes with neither, through `HandoffPaneV1`).

## AI sidecar (`ply-ai`)

`lib.rs` (providers + streaming), `repl.rs`, `config.rs`,
`history.rs`, `main.rs`.

- **Provider enum** — `Ollama`, `Aalpaca` (Ollama wire plus identity
  header, auto-start and policy-denial reporting), `Anthropic`,
  `Openai` (any compatible gateway), `Copilot` (token exchange via
  `gh`). Runtime-dispatched; no `Box<dyn ...>` or `async-trait`.
  Profiles in `[ai]` pick the default per environment.
- **Streaming primitives** — `bytes_stream` from reqwest plus a
  shared `drive_sse` that handles SSE-event framing across partial
  HTTP chunks. NDJSON (Ollama) is a separate parser; ends with
  `done: true` instead of `[DONE]`.
- **System prompt** — `DEFAULT_SYSTEM_PROMPT` describes plyterm's
  features without hardcoding chords. The GUI writes the live keymap
  (`Keymap::help_sections`) plus `ply_palette::COMMAND_REFERENCE`
  to `~/.ply/run/keymap.txt` and passes `PLY_AI_KEYMAP`;
  `system_prompt_with_reference` appends it, so "how do I X in
  plyterm?" is answered from the user's actual bindings. Ollama
  requests set `num_ctx = 8192` to fit it.
- **Terminal context** — the GUI writes `~/.ply/run/ctx-<pane>.txt`
  (cwd, last exit status, last command output, screen) at spawn and
  at every prompt of the origin pane (`PLY_AI_CONTEXT`); the REPL
  sends it with each turn, outside the stored history. `/paste` and
  `/run` go back through the daemon's `SendInputTo`.
- **History** — JSONL appended per-session under
  `~/.ply/ai_history/<session>.jsonl`. Sanitised filenames; load
  is forgiving (malformed lines are warn-logged, skipped).

## Performance notes

Key timings on an M-series MacBook, release build, maximised plyterm
window:

| Scenario                            | p50    | p95    |
| ----------------------------------- | ------ | ------ |
| Idle redraw                         | < 1 ms | < 2 ms |
| Single char typed (cached row)      | ~4 ms  | ~6 ms  |
| Doom emacs splash (heavy reshape)   | ~28 ms | ~60 ms |
| `nvim :%y +` over 5 K-line file     | ~32 ms | ~70 ms |
| Kitty graphics PNG (256×256)        | ~5 ms  | ~9 ms  |

The instrumentation tag is `PLY_LATENCY=1 ply` — that opts in a
per-frame `tracing::info!(render_us=…, "frame")` line.

## Conventions

- Internal lib calls return `anyhow::Result<…>`; boundary types
  (protocol) carry their own error enums.
- Naming: `super_key()` for ⌘ (winit's term), `alt_key()` for ⌥;
  "Cmd" + "Option" in user-facing docs.
- Coordinates: row-major, top-to-bottom, 0-indexed inside the
  parser; CSI uses 1-indexed (we convert at the boundary).
- Colors: 8-bit RGB `[u8; 3]` in config, converted to
  `glyphon::Color` (`u8` channels) and `wgpu::Color` (linear `f64`)
  at boundaries.
