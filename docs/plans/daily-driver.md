# Daily driver — the plan to replace Ghostty + zellij with plyterm

Status: proposed 2026-09-12; **Phases 0–5 implemented the same day**
(commits `8a88504`…`5ca54fb` on `main`), plus follow-ups: pane swap
(zellij move mode), scrollback search, keymap-generated help, live
`theme` command, finder preview, min-size across attached clients,
`[font] ligatures`, floating panes (per-window layer, persisted;
protocol v6), per-client focus (each attached client has its own
active window + focused pane), layout presets (protocol v7), Ghostty
theme import, `[window] cols/rows`, OSC 52 read side. Still open: 5.4
scrollback recall (waits on aalpaca). The AI sidecar defaults to Ollama until aalpaca is
ready. The Phase 1 manual checklist (`vt-checklist.md`) has not been
run by a human yet — that is the next step, in daily use. Supersedes the post-1.0 backlog in
`project_backlog` / the v1.0.0 milestone notes. Everything below came
out of a full code audit of v1.0.0 (every finding was verified against
the source before it made this list).

## The target

Vikram's current setup is Ghostty (0.75 opacity, xterm-256color) with
zellij auto-started from `.zshrc`, a `Ctrl-g` modal keymap (pane / tab /
resize / session modes), tabs with number jumps, floating + stacked
panes, fullscreen toggle, sync-tab, break-pane; LazyVim, Doom emacs,
powerlevel10k. The apps that must work flawlessly: nvim, emacs,
lazygit, htop, fzf, yazi, bat, delta, git, brew.

**Definition of done for the whole plan:** `.zshrc` no longer starts
zellij, Ghostty is not in the Dock, and plyterm has been the only terminal
for two consecutive weeks without a fallback.

Phases are ordered by "what makes the switch survivable soonest". Each
phase has its own definition of done and is shippable on its own.

---

## Phase 0 — Hygiene (half a day)

Clears the deck so every later phase lands on green CI.

- Drop the unused `vt100` workspace dependency (`Cargo.toml`).
- `cargo clippy --workspace --all-targets -D warnings` clean (~38
  warnings, all in `ply-gui`; most are `cargo clippy --fix`-able).
- Add `cargo fmt --check` and `cargo clippy -D warnings` steps to
  `.github/workflows/ci.yml`. Add `rustfmt.toml` (edition 2024
  defaults) so the check is deterministic.
- De-flake `crates/ply-daemon/tests/pane_exit.rs`: raise the total
  budget from 20 s and make the frame loop poll on elapsed time, not
  iteration count. It fails under parallel `cargo test` load today.
- Docs: remove the four references to `/tmp/ply_kitty_probe.py`
  (nothing writes it); document `⌘⇧m` and `⌘t`; fix the USER_GUIDE
  claim that `rename` renames the pane (it renames the session); fix
  the `⌘⇧Q` vs `⌘⇧X` mismatch in `ply-ai`'s system prompt; rename
  the `sdiff` vocabulary in `app.rs` comments to `delta`.
- Fix the reachable panic in `render.rs` where the staged diff path is
  byte-sliced at a fixed offset (use `char_indices`).

**Done when:** CI is green with clippy + fmt enforced; `cargo test
--workspace` passes ten times in a row.

---

## Phase 1 — Terminal correctness (nvim, emacs, lazygit usable)

The tier-1 blockers. Every item here is something you hit in the
first hour. Order within the phase matters: 1.1 and 1.2 first because
nvim's startup handshake corrupts the screen without them.

### 1.1 CSI intermediate gating + keyboard-protocol replies
`crates/ply-term/src/term.rs` `csi_dispatch` ignores intermediates
for `u`, `m`, `s`. Today `CSI > 1 u` (nvim / fish / helix push Kitty
keyboard flags) runs restore-cursor and `CSI > 4 ; 2 m` (xterm
modifyOtherKeys) is applied as SGR underline + faint.

- Route on `intermediates.first()` before the final-byte match:
  `>` / `<` / `=` / `?` / `!` / `$` prefixed sequences get their own
  arms; unknown ones are logged at `debug` and dropped (today they are
  silently dropped with no log, which makes triage impossible).
- Implement Kitty keyboard protocol **level 1** (disambiguate escape
  codes): `CSI > flags u` push, `CSI < u` pop, `CSI = flags ; mode u`
  set, `CSI ? u` query → reply `CSI ? flags u`. Keep a per-screen
  (main / alt) flag stack as the spec requires.
- Accept and ignore `CSI > 4 ; n m` (modifyOtherKeys) and `CSI > n m`
  resets rather than mis-applying them.
- Answer DECRQM (`CSI ? Ps $ p`) for the modes we track so apps can
  probe cleanly.

### 1.2 Key encoding with modifiers
`crates/ply-core/src/input.rs` `key_to_bytes` emits no modifier
parameters and ignores DECCKM even though the parser tracks
`TermMode::APPLICATION_CURSOR`.

- Legacy xterm encoding: arrows / Home / End / F-keys as `CSI 1 ; m X`,
  tilde keys as `CSI n ; m ~`, where `m` = 1 + shift(1) + alt(2) +
  ctrl(4). Ctrl+Shift+letter and Alt+Enter follow the same table.
- Honour DECCKM: arrows / Home / End become `ESC O A` etc. when
  application cursor mode is on.
- When the Kitty keyboard level-1 flag is active, emit `CSI code ; m u`
  for the keys the spec says to disambiguate (Esc, Enter, Tab,
  Backspace, ctrl+letters that collide with C0).
- Add F13–F20 and the keypad.
- Tests: one row per (key, mods, mode) triple in `input.rs`.

### 1.3 Mouse forwarding to the PTY
The parser tracks ?9 / ?1000 / ?1002 / ?1003 / ?1006 and `input.rs` has
an SGR encoder, but `app.rs` only uses it for wheel scroll. Clicks,
drags and motion never reach the application.

- In `WindowEvent::MouseInput` / `CursorMoved`: if the focused pane's
  parser has a mouse mode on **and** Shift is not held, encode
  press / release / drag / motion per the active mode and send
  `SendInput`. Shift held → plyterm's own selection, as every other
  terminal does.
- ?1006 SGR is the only encoding worth supporting; fall back to
  X10-style only when ?1006 is off (cap at 223 columns).
- Wheel in an app with mouse mode on sends button 64/65, not arrow
  keys (arrow fallback stays for alt-screen apps without mouse mode).
- Test: an integration test that feeds `\e[?1000h\e[?1006h` then
  synthesises a click and asserts the exact bytes.

### 1.4 Focus events (?1004)
Mode bit exists, never emitted. On `WindowEvent::Focused` send
`CSI I` / `CSI O` to the focused pane if its parser has the flag. Also
send `CSI I` to a pane when focus moves to it inside plyterm and `CSI O`
to the one it left — nvim's autoread and lazygit's refresh depend on
this.

### 1.5 Synchronized output (DEC 2026)
No `2026` anywhere in the tree. Add `TermMode::SYNC` set by
`CSI ? 2026 h`; while set, `Term::feed` still parses but the revision
counter (what the renderer keys reshape on) is not bumped and the
renderer skips the pane. `CSI ? 2026 l` or a 1 s safety timeout
releases it. This is the single biggest fix for TUI flicker.

### 1.6 Split in the current pane's cwd, restore in the saved cwd
`crates/ply-daemon/src/mux.rs` spawns every pane in the **daemon's**
cwd (`std::env::current_dir()`).

- On `SplitPane`, resolve the source pane's foreground process cwd:
  macOS via `proc_pidinfo(PROC_PIDVNODEPATHINFO)` on the PTY's
  foreground pgrp (libproc), Linux via `/proc/<pid>/cwd`. Fall back to
  the OSC 7 cwd once Phase 4 shell integration lands.
- Add `cwd: HashMap<PaneId, PathBuf>` to `LayoutSnapshot` (serde
  default so old redb rows still load) and spawn restored shells
  there.
- The first pane of a fresh session spawns in `$HOME`, never in
  wherever `plyd` happened to be started.

### 1.7 Protocol version that actually protects you
`PROTOCOL_VERSION` has been `1` since v0.1.0 while enum variants were
appended; postcard encodes by index, so a stale daemon decodes garbage
and the GUI exits with no message. That is the "kill plyd after
upgrade" symptom.

- Bump `PROTOCOL_VERSION` to 2 and make it a release-checklist item in
  `docs/RELEASING.md` (any change to `ClientMsg` / `ServerMsg` bumps).
- Compare `Hello.version` strings on both sides. If the GUI is newer
  and no other client is attached, the daemon persists and exits; the
  GUI shows "restarting plyd for v1.1.0" in the hint bar and
  re-spawns it. If another client is attached, the GUI refuses to
  attach with a readable error instead of dying.
- Test: `handshake.rs` gains a version-mismatch case (nothing exercises
  the rejection path today).

### 1.8 Render the attributes we already parse
Strikethrough, blink (render as steady, never blink) and hidden are
stored on `Cell` and never drawn. Underline styles 4:1–4:5 collapse to
one flat line; SGR 58/59 underline colour is unparsed. Add curly and
double underline quads, underline colour, strikethrough, and hidden
(draw bg only). This is what makes LSP diagnostics in nvim readable.

### 1.9 Wide-character edge cases
A width-2 glyph printed in the last column overwrites it with no
continuation cell instead of wrapping first; VS16 (`❤️`) stays width 1;
a zero-width char at column 0 is dropped. Fix all three; add the
`unicode-segmentation` crate so ZWJ emoji stay in one cell.

### 1.10 Login shell default on macOS
`PLY_LOGIN_SHELL` is opt-in, so `/etc/zprofile` (`path_helper`) never
runs. Default to a login shell on macOS, configurable via
`[shell] login = false`. Also expose `[shell] program = "/bin/zsh"`.

**Done when:** LazyVim (with its default Ctrl+Arrow / Shift+Arrow /
mouse maps), Doom emacs, lazygit, htop, fzf `--mouse`, yazi and
`less` all pass a written checklist in `docs/plans/vt-checklist.md`;
splitting a pane lands in the same directory; upgrading plyterm and
relaunching never kills the window.

---

## Phase 2 — Snappiness (the stated design goal)

The per-row hash cache and rayon reshape already got the big win.
What remains is unconditional per-frame work and a presentation path
that can stall input.

### 2.1 Dirty flag and idle-zero-work
- `App` gains `needs_frame: bool`; set by parser revision change,
  layout / overlay state change, selection change, cursor blink
  toggle. `RedrawRequested` with no dirty flag does nothing.
- Cursor blink: only schedule a wake when the focused pane's cursor
  style has `blink` set and the cursor is visible. Steady-cursor apps
  (nvim, most TUIs) currently pay a full frame twice a second.
- The cell walk in `update_pane` runs twice per frame over every cell
  regardless of `needs_reshape`. Fold the hash pass into the row
  reshape and skip the rect pass for unchanged rows (cache each row's
  bg / underline rects alongside its glyph buffer).

### 2.2 Cached overlay strips
Hint bar, palette, finder and help overlays call `set_rich_text` +
`shape_until_scroll` (Advanced shaping) every frame. Introduce one
`ShapedStrip { text, spans, cache_key, buffer }` helper with the
`title_last`-style change check; the four hand-rolled copies in
`render.rs` collapse into it (~400 lines).

### 2.3 Batch the parse
Every 8 KiB PTY chunk is one winit user event, one `feed`, one
`request_redraw`. In `user_event`, drain every pending `ServerMsg`
from a channel before parsing, and parse all of them before
requesting one redraw. Keep parsing on the main thread for now;
measure before moving it.

### 2.4 Presentation
- `PresentMode::Mailbox` where the adapter supports it, else Fifo with
  `desired_maximum_frame_latency: 1`. Config knob `[window] vsync`.
- Handle `SurfaceError::Lost | Outdated` by reconfiguring the surface.
  Today the error is logged and every following frame fails
  identically, so display sleep can wedge the window.
- Debounce surface reconfigure during a live window drag (one per
  frame, not one per `Resized` event).

### 2.5 Daemon hot path
- Move `plyd` to a multi-thread tokio runtime; PTY `write_all` on a
  keystroke is a blocking call on the single runtime thread today.
- Coalesce PTY reads: keep reading until `WouldBlock` or a 4 ms window
  closes, then emit one `Output` event.
- `Lagged` on the broadcast channel today drops bytes and continues;
  replace with "send `PaneReplay` of the ring buffer to this client"
  so a slow GUI resyncs instead of showing a corrupt screen. Give the
  supervisor its own channel so a burst can never drop `PaneExit`.
- `periodic_flush` rewrites every session's replay ring every two
  seconds, idle or not; dirty-flag it.
- `BufWriter` on the socket writer; one flush per drained batch, not
  per frame.

### 2.6 Finder
- Nucleo re-rank moves off the UI thread with a 30 ms debounce.
- Ripgrep spawns an uncancelled thread per keystroke; add a
  cancellation token and debounce.
- Stream scan results in batches of 2k rather than one event at 50k.
- Cache the file walk per cwd for the life of the window; invalidate
  on `⌘p` if the cwd changed or 60 s elapsed.

### 2.7 Small things on hot paths
`std::env::var_os` is called on every `PaneOutput`, every keystroke
and every frame; hoist to `OnceLock` as `render.rs` already does.

**Done when**, measured with `PLY_LATENCY=1` on the maximised grid:
idle frames do zero work; a typed character is on screen in p95 under
4 ms; `yes | head -c 200M` drops no bytes and keystrokes stay
responsive during it; `nvim` on a 5k-line file scrolls without tearing.

---

## Phase 3 — Multiplexer parity with the zellij config

Sessions → panes is not enough. This phase adds the window layer and
the keymap model so `Ctrl-g` muscle memory carries over.

### 3.1 Windows (tabs) inside a session
- `Session { windows: Vec<Window>, active: usize }`,
  `Window { name, tree, focused }`. `LayoutSnapshot` becomes versioned
  (`v: u8`) with a migration from the single-tree shape.
- Protocol: `NewWindow`, `CloseWindow`, `FocusWindow(n)`,
  `NextWindow` / `PrevWindow`, `RenameWindow`, `MoveWindow`.
- The tab bar shows windows of the current session; sessions stay in
  the `⌘o` picker. Number keys jump to tab n.

### 3.2 Zoom / fullscreen
Per-window `zoomed: Option<PaneId>`; layout returns the one pane at
full rect. Toggle keeps the tree intact.

### 3.3 Sync input
Per-window `sync: bool`; `SendInput` fans out to every pane in the
window. Hint bar shows a `SYNC` chip.

### 3.4 Pane movement
Break pane to a new window, swap with neighbour, and layout presets
(even-horizontal, even-vertical, main-vertical, main-horizontal, tiled;
`layout next` cycles — shipped). Floating
panes shipped after the rest of the phase (`float` / `embed` /
`floating` / `new floating pane` / `move float` / `grow float`);
stacked panes are out of scope.

### 3.5 Keymap from config, with a prefix mode
- `[keys]` table in `config.toml`. Two entry styles: direct chords
  (`"cmd+d" = "split right"`) and prefix modes
  (`[keys.pane] "d" = "split down"`, entered by `prefix = "ctrl+g"`).
- Every keybind maps to a palette command name, so the palette gains
  parity for free (today it covers 6 of ~18 chords). The `:` prefix
  the docs describe should actually be accepted.
- Ship `keymap = "zellij"` and `keymap = "plyterm"` presets; the zellij
  preset mirrors `~/.config/zellij/config.kdl` mode-for-mode.
- Hint bar renders the active mode's bindings from the table.

### 3.6 Multi-client correctness
Per-client focus and viewport (shipped: `Session::client_focus`, keyed
by connection; every layout is sent as `snapshot_for(conn)`); window
size is the min over attached clients (tmux semantics) rather than
last-writer-wins.

### 3.7 Socket hardening
Runtime dir 0700, socket 0600, `getpeereid` check on accept. Any local
user can drive your shells today.

### 3.8 Config surface
Font family + fallback chain, scrollback size (10k is hardcoded),
window padding, cursor shape, bell (visual / audible / off), initial
window size, theme file import (Ghostty format first, since you have
one). All shipped: `[window] cols/rows`, `[theme] preset` takes a
Ghostty theme name or file, `theme <name>` in the palette too.

### 3.9 Reflow on resize
Rewrap the visible grid and history on width change instead of
truncating. Alt screen stays truncate-only.

**Done when:** every action in the zellij config has a plyterm equivalent
bound under `Ctrl-g`; two plyterm windows on one session behave; the
`.zshrc` zellij auto-start line is deleted.

---

## Phase 4 — Utilities that earn their keep

- **Shell integration** (OSC 133 A/B/C/D + OSC 7): ship a small zsh
  hook sourced when `$PLY` is set. Gives prompt marks (jump to
  previous / next prompt, select last command's output, exit-status
  colouring in the gutter) and a reliable cwd. This is also what
  Phase 5 uses for "last command + output" context.
- **Copy-mode injections** (`delta`, `gtrash`) only fire when the
  pane is at a prompt (OSC 133 state); otherwise they'd be typed into
  whatever TUI is running. Preflight the binary and show a hint if
  missing.
- **OSC 8 hyperlinks** with `⌘`-click; file:line patterns in output
  open in `$EDITOR` the same way the finders do.
- **Finder preview pane** (bat-style, first 40 lines) for `⌘p` / `⌘f`.
- OSC 52 read side, since nvim's clipboard provider probes it
  (shipped; `[clipboard] osc52_read`).

---

## Phase 5 — aalpaca as the AI backend

`~/source/alpaca` is a pure-Rust local LLM runner exposing an
Ollama-compatible API on `127.0.0.1:11435`, with a policy engine,
hash-chained audit log, and embeddings (`nomic-embed-text`) behind
`/api/embed`. The integration stays over HTTP so aalpaca's policy and
audit sit in front of every request and `ply-ai` keeps zero
dependency on the aalpaca workspace.

### 5.1 Zero-code first step (do this today)
`[ai.providers.aalpaca] kind = "ollama", url = "http://127.0.0.1:11435"`
already works because aalpaca speaks the same `/api/tags` +
`/api/chat` NDJSON wire that `ply-ai` uses. Set it as the home
profile default and verify streaming end-to-end.

### 5.2 A first-class `kind = "aalpaca"` provider
- Sends `x-aalpaca-user = $USER` and an optional
  `x-aalpaca-workload-tier` from config so the audit chain attributes
  requests to the plyterm session (append `plyterm:<session>` to the user).
- Auto-starts `aalpaca serve` when the port is closed, the same way
  the GUI auto-spawns `plyd`, and waits on `/healthz`.
- Reads `/healthz/<model>` for the banner: model, backend (metal /
  cpu), and whether the model is resident.
- Renders policy denials (403 with a JSON body) as a readable line
  rather than a stream error, and surfaces the audit record id so a
  denied request can be looked up.

### 5.3 Terminal context for the model
Today the sidecar receives only a copy-mode selection and the session
name via env. Add a context file the GUI writes for the pane that
spawned the sidecar at `~/.ply/run/ctx-<pane>.json`: cwd, last N
lines of the grid, and (after Phase 4) the last command, its output
and exit status. The GUI rewrites it on every prompt boundary;
`ply-ai` re-reads it before each request and exposes `/ctx` to show
what would be sent. Explicit `/ctx off` for when you don't want
scrollback leaving the pane. Nothing is sent to a cloud provider by
default; this is the reason aalpaca is the default backend.

### 5.4 Scrollback recall via aalpaca embeddings
Index each command block (prompt-to-prompt, from OSC 133) per session
through `/api/embed`, stored in a small redb table alongside the
session state. `/recall <query>` returns the top-k blocks;
automatic top-3 retrieval into the system prompt when the question
mentions "earlier" / "before" / a command name. Bounded: 2k blocks
per session, LRU beyond that.

### 5.5 Proposals, never auto-run
When the model's reply contains a fenced shell block, the sidecar
renders it with a `⌘⏎ paste into pane` affordance that types it at
the prompt of the originating pane (only when that pane is at a
prompt). Diff blocks open in a `delta` split. The model never executes
anything itself; aalpaca's audit log plus plyterm's explicit paste is the
whole trust story.

### 5.6 Later: in-process aalpaca-core
`aalpaca-core` is an embeddable crate (`Aalpaca`, `ChatContext`,
`Identity`). A `ply-ai --embedded` feature could skip HTTP for
lower first-token latency. Deferred: it pulls the Metal kernels into
plyterm's build and loses the daemon's model residency across plyterm
restarts. Revisit only if 5.2 latency is a problem.

**Done when:** `⌘i` in a pane opens a sidecar on aalpaca with the
pane's cwd and last command already in context, `/recall` finds a
command from yesterday, and every request shows up in aalpaca's audit
chain tagged with the plyterm session.

---

## Sequencing summary

| Phase | Theme                         | Estimate  | Unblocks                          |
|-------|-------------------------------|-----------|-----------------------------------|
| 0     | Hygiene                       | ½ day     | green CI for everything after     |
| 1     | Terminal correctness          | 1–2 weeks | nvim / emacs / lazygit daily use  |
| 2     | Snappiness                    | 1 week    | the design goal, measured         |
| 3     | Multiplexer parity            | 2 weeks   | deleting zellij from `.zshrc`     |
| 4     | Utilities + shell integration | 1 week    | prompt marks, safe injections     |
| 5     | aalpaca integration           | 1 week    | local-first AI with real context  |

5.1 is a config change and can happen any time. Phases 1 and 2 are
the switch; 3 is what makes it stick; 4 and 5 are why it's better than
what it replaced.
