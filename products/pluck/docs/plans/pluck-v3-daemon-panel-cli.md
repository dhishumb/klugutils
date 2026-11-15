# Pluck v3: supervised daemon, centre panel, xclip-style CLI, rebrand

## Goal

Hoarder is unreliable in daily use (the popup is often not seen, history
appears to vanish, nothing relaunches it after a crash) and its shape — a
tray icon with a text-only corner popup and no command line — no longer
matches what it is for. Rebuild it as a launchd-supervised background
daemon with a centred command-palette panel and an `xclip`-style CLI that
handles text, images and files, under a new name, without losing the
existing history, pins or secrets.

## Design

### What the evidence says about the current failures

Checked on 2026-10-23 against the installed 2.5.1:

- The installed process (pid 7545) has run since 2026-10-11 without
  crashing; there are no Hoarder crash reports in `DiagnosticReports`.
  The LaunchAgent copy that started at login was SIGTERM'd by
  `install.sh --upgrade` (`launchctl list` shows `-15`) and launchd has
  no `KeepAlive`, so nothing restarts it if it ever does die.
- `~/.hoarder/hoarder.log` is truncated on every launch (`File::create`
  in `route_stderr_to_log`, which runs *before* the instance lock), so a
  second launch from Spotlight wipes the evidence of the first. The log
  holds 3 interactions for 12 days: the user has mostly stopped trying.
- The popup is placed at the top-right of the monitor the cursor is on
  (log: `position popup at (5624, -127)` on a 3-monitor desktop) and
  hides itself 1 s after losing focus. On a wide desktop a 360×200
  window in a far corner is easy to miss, which reads as "nothing
  popped up". A centred panel on the cursor's monitor fixes this by
  construction.
- Persistence is `std::fs::write` straight onto `history.json`: truncate
  then write. A crash or power loss mid-write leaves a file the AEAD
  cannot decrypt, `load_history` returns `None`, and history starts
  empty — "nothing in the buffer from the past". Atomic write (tmp +
  rename) removes this failure mode.
- The clipboard watcher is one unsupervised thread. If `start_watch`
  returns, or any `Mutex::lock().unwrap()` hits a poisoned lock, capture
  stops silently while the process keeps running and the popup keeps
  showing stale history.

The redesign addresses each of these structurally (supervision, append
log, centred panel, atomic writes, watcher restart loop) rather than by
tuning timings.

### Decisions

1. **Name: Pluck** (confirmed by the user, 2026-10-23). Binary `pluck`, bundle `Pluck.app`, bundle id
   `com.dhishumb.pluck`, data dir `~/.pluck`, keychain service `Pluck`,
   LaunchAgent label `com.dhishumb.pluck`. Reason: a short verb for the
   gesture (pluck an item, it lands where you were); `pluck` is unused on
   this machine and in Homebrew; no collision with security tooling (as
   `sliver` has) or editor vocabulary (`yank`). Alternatives if the user
   prefers: `tuck`, `cue`, `stash` (all free here), or `clippro` (the
   parent directory name). The name lives in one place (`src/brand.rs`
   constants + `APP_NAME`/`BUNDLE_ID`/`CLI` variables at the top of each
   script) so changing it is a one-file edit before milestone 5.

2. **One binary, three roles, chosen by subcommand.**
   - `pluck daemon`: the long-lived process. Owns the clipboard watcher,
     the store, global hotkeys, the hidden panel window (eframe) and a
     Unix-socket server. No tray icon. Started and kept alive by launchd.
   - `pluck <cmd>`: the CLI client (`copy`, `paste`, `ls`, `rm`, `pin`,
     `clear`, `show`, `status`, `daemon start|stop|restart|install|uninstall`).
     Talks to the daemon over the socket; never touches the store files
     itself.
   - `pluck settings`: a normal windowed app (own eframe process, Regular
     activation policy so it has a Dock icon while open). Edits
     `config.json` and tells the daemon to reload. This is the thing the
     user sees in Spotlight/Finder — it replaces the tray icon.
   Reason: the daemon must be tiny and boring so it never dies; the UI the
   user interacts with least (settings) must not be able to take it down;
   the CLI needs a daemon to talk to anyway. One binary keeps install and
   signing simple and TCC attribution consistent.

3. **Role selection when launched with no arguments.** From a terminal
   (`pluck`) → `show` the panel. Launched by LaunchServices (Finder,
   Spotlight, Dock) → `settings`. Detection: LaunchServices sets the
   environment variable `__CFBundleIdentifier` to the launched app's own
   id; a terminal shell inherits the *terminal's* id (verified: this
   session has `com.dhishumb.plyterm`). Rule: `__CFBundleIdentifier ==
   BUNDLE_ID` or a `-psn_` argument → settings; otherwise show. Reason:
   no second launcher binary, no plist tricks, works for every launch path.

4. **Supervision by launchd, not by us.** The LaunchAgent plist
   (`~/Library/LaunchAgents/com.dhishumb.pluck.plist`) has `RunAtLoad`,
   `KeepAlive` (true), `ThrottleInterval` 5, `ProcessType` Interactive,
   `ProgramArguments` = `[/Applications/Pluck.app/Contents/MacOS/pluck,
   daemon]`, `StandardErrorPath` = `~/.pluck/daemon.log`. The daemon sets
   a panic hook that logs the message and backtrace, then aborts
   (`panic = "abort"` in the release profile), so a half-dead process
   becomes a 5-second restart with intact data instead of a zombie that
   shows stale history. The `auto-launch` crate is dropped; "Launch at
   login" in Settings becomes install/uninstall of this plist via `pluck
   daemon install|uninstall`. The quit hotkey goes away: with KeepAlive a
   hotkey quit would relaunch instantly. Stopping is `pluck daemon stop`
   (bootout) or Settings → Quit daemon. The instance lock stays as a
   safety net for a hand-started `pluck daemon`.

5. **Logging that survives.** `daemon.log` is opened in append mode (also
   when launchd already redirected stderr), rotated at 1 MiB to
   `daemon.log.1`, every line prefixed with a local timestamp. `pluck
   status` prints the last restart time and count of `daemon ready` lines
   so restarts are visible without reading the log.

6. **Watcher restart loop.** The capture thread runs
   `loop { start_watch(); log; sleep 1 s }` instead of returning. All
   `state().lock().unwrap()` become `lock().unwrap_or_else(|p|
   p.into_inner())` so a poisoned mutex degrades to "last good state"
   rather than cascading panics. The daemon logs a one-line heartbeat
   every 10 min (`items=N, captures since start=M`) so a silent capture
   stall shows up in the log.

7. **Store: one list of typed items.** `Item { id, kind, captured_at,
   label, slot, pinned }` with `Kind::Text(Arc<str>) | Image { w, h, png:
   PathBuf } | Files(Vec<PathBuf>)`. The separate `history`/`permanent`
   lists and files merge into one `items.json` ordered newest first;
   `pinned` items are exempt from eviction. Secrets stay as they are
   (keychain value + encrypted metadata) under `secrets.json`. Image PNG
   bytes live in `~/.pluck/blobs/<id>.png` encrypted with the same AEAD
   (`crypto::encrypt`), capped by `max_image_bytes` (default 20 MiB);
   files are stored as paths and pasted back as file URLs via
   `set_files`, so pasting into Finder copies the files. Capture priority
   on a clipboard change: files → text → image; `html`/`rtf` are not kept.
   Text wins over image because Excel, Keynote and browsers put a
   rendered image next to copied text, and the user wants the text;
   an image is recorded only when the payload has no text. (Amended
   2026-10-23 after the Milestone 2 review; M2 shipped files → image →
   text and M3 corrects it.)
   Dedupe: text by content (as today); images by (byte length, 64-bit
   hash of bytes); files by the path list. All saves are atomic: write
   `<file>.tmp`, `fsync`, `rename`.

8. **IPC: Unix domain socket, newline-delimited JSON.** Socket at
   `~/.pluck/pluck.sock` (mode 0600, stale socket removed on daemon
   start). One request → one response per connection, serde-derived
   `Request`/`Response` enums in `src/ipc.rs`; image bytes travel
   base64-encoded. Requests: `Show`, `ShowSettings`, `Copy{kind}`,
   `Get{index|id}`, `List{limit}`, `Remove{id}`, `Pin{id}`, `Clear`,
   `Status`, `Reload`, `Quit`. Reason: no dependency beyond std + serde;
   works from shell scripts and other tools; a daemon restart invalidates
   nothing. Windows gets a `cfg` stub (`ipc::connect` returns
   "unsupported") so the crate still compiles there; a named-pipe
   transport is a follow-up, stated in the README.

9. **CLI semantics mirror xclip/pbcopy.**
   - `pluck copy` reads stdin as text (`--image` reads PNG bytes);
     `pluck copy FILE...` stores a Files item (paths made absolute);
     `pluck copy --image FILE.png` stores it as an image. Also puts the
     item on the system clipboard, like `pbcopy`.
   - `pluck paste [-n N]` writes item N (default newest) to stdout; text
     as-is, images as PNG bytes, files as one path per line.
     `--clipboard` puts it on the system clipboard instead.
   - `pluck ls [-n N]` one line per item: index, kind glyph, age, preview.
   - `pluck rm N`, `pluck pin N`, `pluck clear`, `pluck show`,
     `pluck status`, `pluck settings`, `pluck daemon …`, `--version`,
     `--help`. Argument parsing stays hand-rolled (`src/cli.rs`), as the
     project does today, to avoid a `clap` dependency.

10. **Panel: centred, thin, resizes to content.** Positioned on the
    monitor the cursor is on: width `panel_width` (default 640 pt), top
    edge at 30 % of that monitor's height (Spotlight-like; dead centre
    covers what the user is looking at), height = 44 (search) +
    min(rows, `panel_rows` default 8) × 36 + 24 (key-hint footer).
    Rows show a kind glyph, label, preview; image rows show a 28 pt
    thumbnail (PNG decoded with the `image` crate into an egui texture,
    cached per id). Tabs become `ALL · PINNED · SECRETS`; all existing
    keys stay (`Tab`, `↑↓`, `Enter`, `Ctrl+p/e/l/,/1–9/Backspace`,
    `Esc`). Esc and focus loss close it (1 s grace kept). `popup_width/
    popup_height/margin_top/margin_right` are replaced by `panel_width/
    panel_rows`; stale keys are dropped by `sanitize`.

11. **Paste lands where the cursor was, by default.** `paste_on_select`
    defaults to **true** again — the panel's whole point is select →
    text appears in the previous app. The 2.5.0 problems were a stale
    Accessibility entry and focus hand-back, both since fixed and
    retained. If Accessibility is not trusted the daemon falls back to
    copy + focus hand-back and the panel footer shows "⌘v to paste ·
    click to enable Accessibility". Secrets keep today's behaviour.

12. **Settings window content.** Sections: General (launch at login,
    paste on select, trim line breaks), Capture (history size, text and
    image size caps, skip sensitive, pause), Hotkeys (show, copy chord,
    slot modifier), Appearance (theme, custom colours, panel width, rows),
    Daemon (status: running / pid / uptime / items / last restart;
    buttons Restart, Open log, Quit daemon), About (version, data dir,
    socket path). Saving writes `config.json` and sends `Reload`; the
    daemon re-registers hotkeys and re-reads the config on `Reload`, so
    hotkey changes apply without a restart.

13. **Migration from Hoarder, once, on first daemon start.** If
    `~/.pluck` has no `items.json` and `~/.hoarder` exists: copy `.key`
    (so old blobs decrypt), convert `permanent.json` (→ `pinned: true`)
    and `history.json` (→ `pinned: false`) into `items.json`, copy
    `secrets.json`, move each keychain value from service `Hoarder` to
    `Pluck` (fetch, save, delete; on failure keep reading that one from
    `Hoarder` via a `service` field on the ref), copy `config.json`
    through `sanitize`. `~/.hoarder` is left in place; the installer
    stops the old LaunchAgent and process. `uninstall.sh --purge` removes
    both. Reason: zero data loss is a hard requirement of the rename.

14. **Install flow.** `scripts/install.sh` (same plyterm/kludge pattern):
    build, assemble and sign `/Applications/Pluck.app`, make
    `~/.local/bin/pluck` a **symlink** to the bundle binary (one binary,
    so `--upgrade` cannot leave CLI and daemon on different versions and
    TCC sees one code identity), write the LaunchAgent plist, `launchctl
    bootout` the old `Hoarder` label and `pkill -x hoarder`, `bootstrap`
    + `kickstart` the new label, smoke-test with `pluck status`. The
    first-run notes tell the user the hotkey, `pluck --help`, and that
    the Accessibility prompt will appear on the first paste.

15. **Dropped**: `tray-icon`, `auto-launch` dependencies; the tray menu
    and its two bridge threads; the quit hotkey; the top-right
    positioning code; `Hoarder-*.dmg` files and `dist/` from the repo
    (they are build outputs; `make-dmg.sh` stays).

16. **Tiling window managers must never tile the panel, and it must sit
    above the tiles.** The user runs tatami (`~/source/rust/aerospace`)
    everywhere. tatami's `classify` manages a window only when its AX
    role is `AXWindow` and its subrole is `AXStandardWindow` (or
    `AXDialog` with a matching rule); yabai and AeroSpace apply the same
    subrole test. Measured on 2026-10-23: the current Hoarder popup
    (winit, `decorations(false)`, style mask Borderless|Resizable|
    Miniaturizable) reports **`AXStandardWindow`**, so any tiler that
    observes the process would tile it. It escapes tatami today only
    because the daemon is an Accessory-policy app. The panel therefore
    declares itself, in `platform::configure_window`, right after the
    collection behaviour:
    - `window.setAccessibilitySubrole(NSAccessibilityFloatingWindowSubrole)`
      (NSWindow conforms to `NSAccessibility`; objc2-app-kit 0.3.2 exposes
      the setter) so every subrole-based tiler skips it;
    - `window.setLevel(NSFloatingWindowLevel)` explicitly (winit's
      `always_on_top` already maps to `kCGFloatingWindowLevel`; keep it
      explicit and logged) so it draws above tiled windows;
    - collection behaviour adds `Transient | IgnoresCycle` to the existing
      `CanJoinAllSpaces | FullScreenAuxiliary`, so it is not a
      Mission Control / ⌘` cycle participant;
    - `setMovable(false)`; the panel is placed by us on every show.
    The Settings window is a normal titled, resizable window and *should*
    be tiled like any app window; it sets none of the above. The daemon
    keeps the Accessory activation policy. The README documents the
    optional belt-and-braces tatami rule for the panel only
    (`[[rules]] app_id = "com.dhishumb.pluck" title_regex = "^Pluck panel$"
    ignore = true`); the panel's title is `Pluck panel`, the settings
    window's is `Pluck Settings`, so a title rule can tell them apart.

### Out of scope for this plan

Windows CLI transport (named pipes), Linux, rich-text/HTML capture,
sync between machines, an image viewer in the panel beyond thumbnails.

## Files

New:
- `src/brand.rs` — `APP_NAME`, `CLI`, `BUNDLE_ID`, `AGENT_LABEL`,
  `KEYCHAIN_SERVICE`, `DATA_DIR_NAME`, legacy constants for migration.
- `src/cli.rs` — argument parsing, role selection, client commands.
- `src/ipc.rs` — `Request`/`Response`, socket path, server (daemon side)
  and `request()` (client side), base64 helpers.
- `src/daemon.rs` — daemon entry: lock, log, panic hook, migration,
  store load, watcher supervisor, hotkeys, socket server, eframe run.
- `src/store.rs` — replaces `clipboard.rs`: `Item`, `Kind`, capture
  handlers for files/image/text, dedupe, eviction, atomic persistence,
  blob dir.
- `src/launchagent.rs` — write/remove the plist, `launchctl` bootstrap /
  bootout / kickstart / status (macOS; stubs elsewhere).
- `src/migrate.rs` — one-shot Hoarder → Pluck conversion.
- `src/log.rs` — append + rotate + timestamp prefix, `install()`.
- `src/panel.rs` — replaces `app.rs`: centred panel, typed rows,
  thumbnail cache.
- `src/settings_app.rs` — the standalone settings window (eframe,
  Regular activation policy, status via IPC).
- `tests/cli_roundtrip.rs` — `#[ignore]` macOS integration test driving
  a real daemon in a temp `PLUCK_HOME`.
- `docs/plans/pluck-v3-daemon-panel-cli.md` — this file.

Modified:
- `Cargo.toml` — package name `pluck`, version 3.0.0, remove `tray-icon`
  and `auto-launch`, add `image` (png only) and `base64`; release profile
  `panic = "abort"`.
- `src/main.rs` — becomes a thin dispatcher into `cli`, `daemon`,
  `settings_app`.
- `src/config.rs` — `panel_width`, `panel_rows`, `max_image_bytes`,
  `paste_on_select: true` default; drop `popup_*`, `margin_*`,
  `quit_hotkey`, `autostart`, `autostart_path`; `PLUCK_HOME` override.
- `src/paths.rs` — `~/.pluck`, `blobs/`, socket and log paths,
  `PLUCK_HOME` env override for tests.
- `src/platform.rs` — `center_panel_origin` replaces
  `native_popup_origin`; `set_activation_policy(Regular|Accessory)`;
  `configure_window` sets the `AXFloatingWindow` subrole, floating
  level, `Transient | IgnoresCycle`, not movable (decision 16).
- `src/paste.rs` — paste `Kind::Image`/`Kind::Files` via `set_image` /
  `set_files`; fallback path when Accessibility is missing.
- `src/secrets.rs` — service name from `brand`, optional per-ref legacy
  service.
- `src/settings.rs` — sections per decision 12; no quit hotkey row;
  launch-at-login calls `launchagent`.
- `src/focus.rs`, `src/crypto.rs`, `src/color.rs` — rename of log
  prefixes only.
- `build.rs` — icon for `Pluck.app`; no tray glyph.
- `scripts/install.sh`, `scripts/uninstall.sh`, `scripts/bundle-app.sh`,
  `scripts/codesign-lib.sh`, `scripts/make-dmg.sh` — new name, symlink
  install, LaunchAgent handling, Hoarder teardown, `--purge`.
- `README.md`, `docs/USER_GUIDE.md`, `docs/DEVELOPER.md`, `CHANGELOG.md`
  — rewritten for v3.
- `.gitignore` — add `*.dmg`, `dist/`.

Removed:
- `src/app.rs`, `src/clipboard.rs`, `src/autostart.rs`, `Hoarder.app/`,
  `Hoarder-1.0.*.dmg`, `dist/`.

## Tests that must pass

Unit (`cargo test`, all platforms; today's 19 must keep passing, moved
into the new modules where they belong):
- `store`: newest-first insert; eviction skips pinned items; cap of zero
  behaves as one; text dedupe moves to front keeping id; image dedupe by
  (len, hash); files dedupe by path list; `nth` slot resolution (explicit
  slot wins, then pinned, then history, then secrets).
- `store::persist`: `atomic_write` leaves no `.tmp` behind and, if the
  process is killed between tmp write and rename (simulated by a test
  hook), the previous file is intact and decryptable.
- `migrate`: a fixture `~/.hoarder` (encrypted `history.json` with 3
  items, `permanent.json` with 1, `secrets.json` with 1 ref, `config.json`
  with `popup_width`) converts to `items.json` with 4 items (1 pinned),
  1 secret ref, a sanitized config without `popup_width`; running it
  again is a no-op.
- `ipc`: every `Request`/`Response` variant round-trips through
  serde_json; an image payload of 1 MiB survives base64 both ways.
- `cli`: `pluck` with `__CFBundleIdentifier=com.dhishumb.pluck` →
  `Role::Settings`; with `com.dhishumb.plyterm` → `Role::Show`; `-psn_0_1`
  → `Settings`; `copy a b` → `Copy(Files)`; `paste -n 3` → `Paste{3}`;
  unknown flag → usage error with exit code 2.
- `log`: a 1 MiB + 1 byte log rotates to `.1` and the new file starts
  with the next line; each line starts with `YYYY-MM-DD HH:MM:SS`.
- `platform::center_panel_origin`: for a 2560×1440 monitor at
  (3432, −163) and width 640, rows 8 → origin x = 3432 + (2560−640)/2,
  y = −163 + 0.30 × 1440; height = 44 + 8×36 + 24.
- `config`: defaults have `paste_on_select == true`; a config with legacy
  `popup_width` loads and saves back without it.

Integration (`cargo test -- --ignored`, macOS, needs a display; run by
the builder before each milestone commit):
- Start `pluck daemon` with `PLUCK_HOME=<tmp>`; `echo hi | pluck copy`;
  `pluck paste` prints `hi`; `pluck ls` shows one text item.
- `pluck copy --image fixture.png`; `pluck paste --image > out.png`;
  bytes identical.
- `pluck copy /tmp/a /tmp/b`; `pluck paste` prints the two absolute
  paths; `pbpaste -Prefer public.file-url` is non-empty.
- `kill -9 <daemon>`; start it again; `pluck ls` still shows all three
  items and `items.json` decrypts.
- `pluck status` reports `running`, pid, item count.

- Tiler check, with tatami running: show the panel via `osascript` and
  run `osascript -e 'tell application "System Events" to tell process
  "pluck" to get subrole of every window'` → `AXFloatingWindow`;
  `tatami list-windows --json` does not list the panel; the panel is
  drawn above the tiled windows on that monitor and the tiles do not
  re-layout when it appears or disappears. Open `pluck settings`:
  `tatami list-windows --json` lists it as `tiled`.

Manual (recorded in the CHANGELOG entry):
- 20 presses of `Ctrl+Shift+v` via `osascript` with the cursor on each
  of the three monitors: 20/20 show the panel centred on that monitor
  and key within 150 ms (`activate attempt 0: active=true key=true` or
  one retry).
- Enter on an item pastes into TextEdit with Accessibility granted;
  with it revoked, the item is on the clipboard, focus is back in
  TextEdit, and the footer shows the Accessibility hint.
- Opening `Pluck.app` from Spotlight opens Settings with a Dock icon;
  closing it leaves the daemon running (`pluck status`).
- `launchctl kill KILL gui/$UID/com.dhishumb.pluck` → daemon back within
  5 s, hotkey works, items intact.

## Measurement

Success is shown by, after a week of normal use on the user's machine:

| Signal | How to read it | Target |
| --- | --- | --- |
| Unexpected restarts | `grep -c 'daemon ready' ~/.pluck/daemon.log` minus intentional restarts (upgrades, Settings → Restart) | 0–1 per week |
| Lost items | `pluck ls` after each `copy` in the integration run; spot checks that today's copies are present after a reboot | 0 |
| Panel misses | `grep -c 'hotkey Show' daemon.log` vs `grep -c 'panel shown' daemon.log` | equal |
| Show latency | timestamp delta between `hotkey Show` and first `active=true key=true` | p95 ≤ 150 ms |
| Corrupt store files | `pluck status` reports `items.json: ok`; never a `decrypt failed` line in the log | 0 |

Noise to control for:
- **Accessibility state.** Check `accessibility: trusted` in the log
  before judging any paste result; a stale TCC entry looks like a timing
  bug (see memory note `drive-hoarder-end-to-end`). Reset with
  `tccutil reset Accessibility com.dhishumb.pluck` if the toggle is on
  but pastes don't land.
- **Competing hotkey owners.** Nothing else may bind `Ctrl+Shift+v`
  during the 20-press test; registration failures are logged at start.
- **Secure Keyboard Entry** (Terminal) must be off during paste tests.
- **Old Hoarder** must be fully stopped (`launchctl list | grep -i
  hoarder` empty, no `hoarder` process); two clipboard watchers skew
  capture counts and both would fight for the same hotkey.
- **tatami** stays running during every manual check (it is the real
  environment); its `list-windows --json` is the oracle for "not
  managed". A re-layout of the tiles when the panel shows is a failure
  even if the panel itself looks right.
- **Monitor layout** held constant within a latency run; positions are
  computed per show, so switching displays mid-run is fine for
  correctness but muddles latency.
- The latency numbers come from the daemon's own log timestamps, so the
  log must be at second resolution or better (decision 5 uses
  millisecond timestamps for `hotkey`/`panel shown`/`activate` lines).

## Builder brief

You are rebuilding `~/source/rust/clippro/hoarder` (Rust 2024, egui/eframe
0.36, macOS primary, Windows must still compile) from a tray-resident
clipboard popup into **Pluck**: a launchd-supervised daemon, a centred
panel, an `xclip`-style CLI and a standalone Settings window. Read
`docs/DEVELOPER.md`, `src/main.rs`, `src/app.rs`, `src/clipboard.rs`,
`src/platform.rs`, `src/paste.rs` first; everything about focus
hand-back, activation retries, Spaces behaviour, the Accessibility
banner, secrets and encryption is correct today and must be carried
over, not reinvented. Decisions 1–16 above are settled (the name Pluck was confirmed by the
user on 2026-10-23); do not reopen them. Work in five milestones, each ending in `cargo test`, `cargo
clippy --all-targets -- -D warnings`, a CHANGELOG entry, a version bump
in the `vX.Y.Z: summary` style, and `git add -A && git commit && git
push origin main` (the repo owner wants every change pushed without
asking). Never force-push.

**Milestone 1 — reliability on the existing app (v2.6.0, still Hoarder).**
Append-mode log with rotation and timestamps (`src/log.rs`), opened
*after* the instance lock succeeds; atomic writes for every JSON file
(`write tmp → fsync → rename`); watcher restart loop; `lock()` poison
tolerance; panic hook + `panic = "abort"` in `[profile.release]`;
`KeepAlive`, `ThrottleInterval` and `StandardErrorPath` on the
LaunchAgent (write it ourselves in `autostart.rs`, drop `auto-launch`).
Tests: `log` rotation, `atomic_write`, poison tolerance. This milestone
ships value even if the rest slips.

**Milestone 2 — store and IPC (v2.7.0).** `src/store.rs` with
`Item`/`Kind`, typed capture (files → image → text via clipboard-rs
`has`/`get_files`/`get_image`/`get_text`), encrypted blob dir, merged
`items.json`, dedupe and eviction rules from decision 7, the
`permanent`+`history` → `items` migration for the *current* `~/.hoarder`
layout. `src/ipc.rs` server thread in the daemon and `request()` client.
`src/cli.rs` with `copy/paste/ls/rm/pin/clear/show/status`; `hoarder`
with no args and stdin not a tty copies stdin (xclip habit). Paste path
handles `Image` (`set_image`) and `Files` (`set_files`). Panel rows
render the kind glyph; images show a thumbnail (`image` crate →
`ColorImage` → cached texture). Tests: store, ipc, cli parsing, the
`#[ignore]` round-trip test.

**Milestone 3 — centred panel, no tray (v2.8.0).** Replace
`native_popup_origin` with `center_panel_origin` (decision 10); resize
the viewport to content each show; `panel_width`/`panel_rows` config
with `sanitize` dropping the old keys; `paste_on_select` default true
with the no-Accessibility fallback and footer hint; tabs `ALL · PINNED ·
SECRETS`. Remove `tray-icon`, the tray bridge threads, `Event::Quit` and
the quit hotkey; `Reload` request re-registers hotkeys. `platform::configure_window` additionally applies decision 16
(`AXFloatingWindow` subrole, `NSFloatingWindowLevel`, `Transient |
IgnoresCycle`, not movable, title `Pluck panel`); verify with the tiler
check in the tests section while tatami is running. Tests:
`center_panel_origin`, config default/migration. Manual: the 20-press
check on three monitors; record the result in the CHANGELOG.

**Milestone 4 — Settings app and role selection (v2.9.0).**
`src/settings_app.rs`: eframe window, decorated, 520×620, Regular
activation policy (`platform::set_activation_policy`), sections per
decision 12, Daemon section reads `Status` over IPC and drives
`launchagent` (restart / quit / open log). `cli::role()` implements
decision 3 (`__CFBundleIdentifier`, `-psn_`). `src/launchagent.rs`
owns the plist and `launchctl` calls; `hoarder daemon
start|stop|restart|install|uninstall|status`. Tests: role selection.
Manual: Spotlight → Settings with a Dock icon; daemon unaffected.

**Milestone 5 — rebrand and migration (v3.0.0).** Introduce
`src/brand.rs` and route every user-visible string, path, label and
service name through it; package name `pluck`; `~/.pluck`,
`com.dhishumb.pluck`, keychain `Pluck`; `src/migrate.rs` per decision 13
(copy `.key`, convert, move keychain items, sanitize config, leave
`~/.hoarder` in place, idempotent). Scripts: rename, symlink install,
bootout `Hoarder` + `pkill -x hoarder`, bootstrap/kickstart the new
label, `uninstall.sh --purge` removes `~/.pluck`, `~/.hoarder` and both
bundles. Delete `Hoarder.app/`, the `.dmg` files and `dist/` from git
and ignore them. Rewrite README (lead with the CLI and the panel; keep
the "private repo, build locally" install story), USER_GUIDE, DEVELOPER
(new architecture diagram: launchd → daemon ⇄ socket ⇄ cli/settings).
Tests: `migrate` fixture round-trip, idempotence. Manual: run
`scripts/install.sh` on this machine; confirm `pluck status`, that the
old history, pins and the existing secret are present, and that
`launchctl list | grep -i hoarder` is empty.

Conventions: log prefix `pluck:` (`hoarder:` until milestone 5), one
`eprintln!` per state change, no new async runtime, no `clap`, keep
`cfg(target_os = "windows")` paths compiling with stubs and say so in
the README. The `PLUCK_HOME` (`HOARDER_HOME` before M5) environment
variable overrides the data dir for tests and must be honoured by paths,
socket, log and lock. When something in this brief conflicts with what
the code actually does, keep the behaviour the CHANGELOG documents as a
fix (focus hand-back timing, activation retries, Enter-release wait,
trim-newlines) and note the conflict in the commit message.
