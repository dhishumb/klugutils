# Hoarder — Developer Guide

Architecture, module map, build instructions, and the platform gotchas that
bit us on the way here.

## Architecture at a glance

```
┌────────────────────────────────────────────────────────┐
│ winit event loop (via eframe), main thread             │
│  ├─ one egui viewport: frameless, transparent,         │
│  │   always-on-top, starts hidden, lives forever       │
│  ├─ tray icon + muda menu            (tray-icon)       │
│  ├─ global hotkeys: toggle, slots 1..9, quit           │
│  │                                   (global-hotkey)   │
│  └─ app::HoarderApp — draws the popup, owns UI state   │
└──────────────────────┬─────────────────────────────────┘
                       │ mpsc<Event> + Context::request_repaint
                       │ from three bridge threads
                       │ (hotkey / tray click / tray menu receivers)
                       │
    clipboard-rs change watcher (background thread)
                       │
                       ▼
            ┌──────────────────────────┐
            │  clipboard::State        │
            │  (Arc<Mutex<...>>)       │
            │  ├─ history: VecDeque    │
            │  ├─ permanent: Vec       │
            │  └─ secrets: Vec<Ref>    │
            └──────────┬───────────────┘
                       │
                       ▼
                ~/.hoarder/
                ├─ config.json     (plaintext UI prefs)
                ├─ history.json    (XChaCha20-Poly1305)
                ├─ permanent.json  (XChaCha20-Poly1305)
                ├─ secrets.json    (XChaCha20-Poly1305, metadata only)
                ├─ .key            (32-byte AEAD key, mode 0600)
                ├─ hoarder.log(.1) (stderr, appended, rotated at 1 MiB)
                └─ launchd.log     (launchd's stderr: pre-log-install output only)
                + ~/Library/LaunchAgents/Hoarder.plist (KeepAlive; when
                  "Launch at login" is on)
                + OS keychain (macOS Keychain / Windows Credential Manager;
                  service "Hoarder", one entry per secret value)
```

The window is hidden almost all the time, and eframe only runs a frame
when something asks for one. The three bridge threads block on the
`global-hotkey` / `tray-icon` / `muda` receivers, push an `Event` on an
mpsc channel and call `Context::request_repaint()`; `HoarderApp::ui`
drains the channel at the top of the frame and shows/hides the viewport
with `ViewportCommand`s. While visible it asks for a repaint every 250 ms
to pick up clipboard and config changes.

## Module map (`src/`)

| File             | Responsibility                                                                                |
| ---------------- | --------------------------------------------------------------------------------------------- |
| `main.rs`        | Entry, instance lock, eframe launch, hotkey + tray registration, bridge threads, `Event`      |
| `app.rs`         | `HoarderApp`: show/hide, keyboard handling, the clips/pinned/secrets list, paste flow         |
| `settings.rs`    | The in-popup Settings view (egui widgets, saves as you type)                                  |
| `platform.rs`    | macOS: accessory activation policy, all-Spaces window, cursor monitor. Windows: cursor monitor |
| `color.rs`       | CSS-ish color string parser for the custom theme                                              |
| `config.rs`      | `Config` struct + `OnceLock<RwLock<Config>>` accessors (`init`, `get`, `update`), JSON I/O    |
| `clipboard.rs`   | `Entry`, `State`, `Snapshot`, `SlotItem`; capture watcher; pin/unpin; save-as-secret; persist |
| `secrets.rs`     | `SecretRef`, keyring-core store init, per-id keychain CRUD, encrypted metadata I/O            |
| `paste.rs`       | Blocking paste pipeline (worker thread): clipboard write + synthesized `Cmd/Ctrl+v` via `enigo` |
| `focus.rs`       | Remember the frontmost app before the popup takes focus; re-activate it before pasting (macOS + Windows) |
| `autostart.rs`   | Writes/loads `~/Library/LaunchAgents/Hoarder.plist` (KeepAlive) via `launchctl`; reconciles it with `config.autostart` on launch; unloads it before Quit. macOS only, "unsupported" elsewhere |
| `log.rs`         | `install()`: stderr → pipe → writer thread → `~/.hoarder/hoarder.log`, appended, rotated to `.1` past 1 MiB, every line timestamped to the ms; `flush()` before `_exit`/abort |
| `crypto.rs`      | XChaCha20-Poly1305 AEAD for the JSON files; key in `~/.hoarder/.key` (0600)                   |
| `paths.rs`       | All persistence paths under `~/.hoarder/` (`$HOARDER_HOME` overrides); `atomic_write` (tmp → fsync → rename); legacy migration from `Application Support` |

## Key dependencies

| Crate                   | Why                                                            |
| ----------------------- | -------------------------------------------------------------- |
| `eframe` + `egui`       | UI. Native immediate-mode rendering (glow), no webview         |
| `global-hotkey`         | System-wide shortcuts; events arrive on a crossbeam receiver   |
| `tray-icon` (+ `muda`)  | Tray icon and its right-click menu                             |
| `clipboard-rs`          | Cross-platform clipboard reads + change notifications          |
| `enigo`                 | Synthesized `Cmd+v` / `Ctrl+v` keystroke after paste           |
| `keyring-core` + native store crates | OS keychain (Apple / Windows) for secret values   |
| `chacha20poly1305`      | AEAD for the encrypted JSON files                              |
| `objc2-app-kit`         | macOS: activation policy, Spaces, NSScreen, focus restoration  |
| `windows`               | Windows: monitor lookup, foreground window                     |
| `raw-window-handle`     | Reach the NSWindow behind the eframe viewport                  |
| `serde`/`serde_json`    | All-purpose config + persistence                               |
| `directories`           | Locate the home dir for `~/.hoarder/`                          |

## Build & run

```bash
# Dev
cargo run --release --manifest-path Cargo.toml

# Release (still unsigned)
cargo build --release
./target/release/hoarder
```

First launch creates `~/.hoarder/` (with `.key`) and `config.json` with defaults.

```bash
cargo test            # unit tests: clipboard insert/dedupe/cap, crypto round-trips
hoarder --version     # prints the version and exits; used by the installer's smoke test
```

### Install scripts (`scripts/`)

Modelled on the plyterm / kludge installers: non-interactive, idempotent,
env-var knobs, no CI or release artifacts (the repo is private; every
machine builds its own binary).

| Script            | Role                                                                                 |
| ----------------- | ------------------------------------------------------------------------------------ |
| `install.sh`      | Build → `~/.local/bin/hoarder` → sign → smoke test → `Hoarder.app` → relaunch. `--upgrade` skips the first-run notes. |
| `uninstall.sh`    | Unload the LaunchAgent, stop, remove binary/.app/login item; `--purge` / `--keep` for `~/.hoarder/`. |
| `bundle-app.sh`   | `dist/Hoarder.app` with `LSUIElement=true`; `--install` copies to `/Applications`.   |
| `make-dmg.sh`     | `dist/Hoarder-<v>.dmg` for a Mac that won't build from source.                       |
| `codesign-lib.sh` | Sourced by the above. Creates/uses the `hoarder-codesign` self-signed cert.          |

Signing with one stable self-signed identity is what makes the
Accessibility (TCC) grant and Keychain ACLs survive upgrades — both key
on the binary's designated requirement, which is identical across builds
signed by the same cert. Ad-hoc signatures (`codesign -s -`) embed the
cdhash and change every build. See gotcha #7.

## Code flow walkthroughs

### Capture path

1. `main` calls `clipboard::start_capture()` after `paths::migrate_legacy()`
   and `config::init()`.
2. `start_capture` loads `permanent.json` and `secrets.json` metadata,
   restoring state and advancing `NEXT_ID` past the max persisted id, then
   spawns a thread that builds a `ClipboardWatcherContext::<Handler>`.
3. `Handler::on_clipboard_change` reads `available_formats()` first. If
   any UTI matches the sensitive list and `config.skip_sensitive_clipboard`
   is on, the payload is dropped. Otherwise `get_text()` is called and
   `push_text` runs.
4. `push_text` drops payloads over `config.max_entry_bytes`, then calls the
   pure `insert_text` helper: identical to the newest entry or to a pinned
   entry → no-op; already deeper in history → moved to the front keeping
   its id; otherwise a new entry. It evicts past `history_size`, drops the
   lock, bumps the `GENERATION` counter, and calls `save_history()`.
   `insert_text` has no global state so it's unit-tested directly.

### Show path

1. A hotkey / tray thread sends `Event::Toggle` and calls
   `request_repaint()`.
2. `HoarderApp::ui` drains the channel. `show()` snapshots the frontmost
   app (`focus::capture_prev_app`), resets the search state, asks
   `platform::popup_position` for the top-right of the monitor under the
   cursor, and sends `OuterPosition`, `Visible(true)` and `Focus`
   viewport commands.
3. For the first 500 ms after showing, "viewport not focused" is ignored;
   after that, losing focus hides the popup (that's how clicking
   elsewhere closes it).

### Paste path

1. `Enter` or a row click resolves the selected `Item`; a slot hotkey
   resolves `Snapshot::nth(n)` instead.
2. `paste_item` hides the viewport and calls `focus::restore_prev_app()`
   on the UI thread, then spawns a worker thread.
3. The worker fetches the keychain value for secrets, sleeps 100 ms (the
   hide and the focus hand-back need a moment in the window server),
   writes the value to the OS clipboard via `clipboard-rs`, waits 20 ms,
   and synthesizes `Cmd+v` (`Ctrl+v` off-mac) via `enigo`.
4. Slot hotkeys only hand focus back when the popup was actually open —
   otherwise the target app is already frontmost and re-activating a
   stale PID would steal the paste.

### Persistence

- `config::update(|c| ...)` mutates the in-memory `Config`, bumps
  `config::generation()`, and writes `config.json` synchronously. The
  popup compares the generation counter once per frame (one atomic
  load) and only clones the `Config` when it moved. The clipboard state
  has the same `clipboard::generation()` scheme. Hidden, the popup runs
  no frames at all.
- `Entry.text` is `Arc<str>`, so the per-frame `items()` list is pointer
  copies, and `Snapshot == Snapshot` short-circuits on pointer equality
  for unchanged entries. `serde`'s `rc` feature makes it serialize as a
  plain string.
- `save_history`, `save_permanent`, `save_secrets_metadata` all
  serialize to JSON bytes → `crypto::encrypt(&bytes)` →
  `paths::atomic_write`. They fire on every mutation that touches the
  corresponding `State` slice. Every file Hoarder writes (`config.json`
  and `.key` too) goes through `atomic_write`: `<file>.tmp` (0600),
  fsync, rename over the old file, fsync the directory. A crash mid-save
  leaves the previous file, which still decrypts, never a truncated one.

### Supervision and logging

- `main` takes the instance lock, *then* calls `log::install()`, so a
  second launch never touches the running copy's log. A copy started by
  the LaunchAgent (`XPC_SERVICE_NAME == "Hoarder"`) that finds the lock
  taken waits for it instead of exiting (see gotcha 12).
- The panic hook logs `hoarder: panic: <msg> at <location>` and a forced
  backtrace, flushes the log and aborts; release builds use
  `panic = "abort"`. With "Launch at login" on, launchd restarts Hoarder
  within 5 s.
- The capture thread rebuilds the clipboard watcher a second after
  `start_watch` returns. Store locks recover from poison
  (`clipboard::lock`), and a `heartbeat items=N captures=M` line every
  10 minutes shows whether capture is still moving.
- `crypto::decrypt` recognizes the `b"HRDR1\0"` magic header. Files that
  don't have it are treated as legacy plaintext-JSON and silently migrated
  on first load (the next `save_*` call rewrites them encrypted).

### Settings as a view

The popup hosts two views in one viewport, switched by `View`.
`View::List` draws the search field, the `clips · pinned · secrets` tab
row and the list; `View::Settings` draws `settings::Panel` inside the same
rounded frame. Keyboard shortcuts are consumed at the top of the frame
with `InputState::consume_key` so the search `TextEdit` never sees them
(`lock_focus(true)` keeps `Tab` from moving egui focus). The search box
re-takes focus whenever nothing else has it. Slot hotkeys are not
labelled in the UI; `Snapshot::nth` defines their order.

## Gotchas, in the order we hit them

1. **macOS Dock icon flash**. Setting `NSApplication.activationPolicy =
   .accessory` via `objc2-app-kit` after the event loop starts hides the
   Dock icon for the rest of the session, but the icon still flashes
   briefly at launch. The release fix is `LSUIElement=true` in
   `Info.plist`, which requires bundling.

2. **Keychain entries are bound to the binary identity**. `cargo run
   --release` produces a fresh binary on every code change; macOS
   Keychain Services refuses to hand previously-stored entries back to
   the new binary. So we keep the **AEAD key for files** in a 0600 file at
   `~/.hoarder/.key`, not in the keychain — that survives rebuilds. The
   individual user-defined Secrets *do* live in the keychain. For
   installed builds, `scripts/install.sh` signs with a stable local cert
   so the identity (and therefore the ACL match) is the same across
   upgrades; for `cargo run` dev builds the annoyance remains.

3. **Focus restoration through unbundled launches**. When you `cargo
   run` from a terminal and the popup hides, macOS sometimes bounces
   focus back to the launching terminal (the parent process) instead of
   the user's intended target app. Fix: `focus::capture_prev_app` snapshots
   `NSWorkspace.frontmostApplication` *before* the popup steals focus, and
   `focus::restore_prev_app` re-activates that exact app via
   `NSRunningApplication.activateWithOptions` before the synth-paste
   fires. Windows does the same with `GetForegroundWindow` /
   `SetForegroundWindow`.

4. **Two instances**. Autostart plus a Finder double-click used to give
   you two Hoarders: two clipboard watchers, two histories in RAM, and a
   second set of hotkey registrations that silently failed. `main` now
   takes a `File::try_lock` on `~/.hoarder/hoarder.lock` and exits if it
   can't. The lock is released by the kernel on any exit path, including
   `libc::_exit`.

5. **Autostart path drift**. The LaunchAgent records an absolute path. When
   the binary moves (1.0.x `~/.cargo/bin` → `/Applications/Hoarder.app`)
   the agent points at nothing while the plist still exists.
   `config.autostart_path` remembers what was registered; `sync_on_startup`
   re-registers when it differs. Register the executable, never the
   `.app` directory: launchd execs the path directly.

6. **The popup lived on one Space**. A window is bound to the Space that
   was active when it was created (at login: usually Desktop 1), so the
   hotkey on any other Space "showed" it somewhere else.
   `platform::configure_window` sets `CanJoinAllSpaces |
   FullScreenAuxiliary` on the NSWindow, reached through
   `raw-window-handle` on the first frame.

7. **The popup opened on the primary monitor**. With several displays the
   primary one is often the laptop screen off to one side.
   `platform::cursor_monitor` (NSScreen + `NSEvent.mouseLocation` /
   `MonitorFromPoint`) picks the monitor under the cursor.
   `ViewportCommand::OuterPosition` takes egui points which eframe
   multiplies by `pixels_per_point`; on macOS winit divides by the same
   factor again, so points pass through, while on Windows the value is
   physical pixels — `native_to_viewport` hides that difference.

8. **Hidden windows never get a frame**. `Context::request_repaint()`
   only makes eframe call winit's `request_redraw`, and AppKit does not
   deliver redraws to a window that is ordered out (the first frame after
   startup is the one exception, which hid this bug). So the bridge
   threads go through `main::dispatch`: when the popup is hidden, a
   show/toggle first calls `platform::present_window`, which positions
   the NSWindow / HWND and orders it front natively (on the main thread
   via `dispatch2` on macOS), and only then sends the `Event` and asks for
   a repaint. Slot pastes and quit while hidden are handled on the bridge
   thread without a frame. `app::VISIBLE` mirrors the app's state for
   this decision. The app must also not loop on `request_repaint_after`
   while hidden.

9. **Focus-loss hides, including right after show**. The viewport reports
   `focused == Some(false)` for a frame or two after `Visible(true)`
   until the OS makes it key. `FOCUS_GRACE` (500 ms) covers that; without
   it the popup hid itself immediately.

10. **enigo must synthesize on the main thread (macOS)**. Mapping a
    letter to a key code goes through Text Services Manager, which
    `dispatch_assert_queue`s the main queue and traps (`SIGTRAP`) from any
    other thread — the process dies with nothing in the log. The Dioxus
    build got away with it because its tokio tasks ran on the main
    thread. `paste::synthesize_chord` now hops to the main queue via
    `platform::on_main_thread` (`dispatch2` `exec_sync`); the sleeps
    around it stay on the worker thread.

11. **The `keyring` facade pulls in a database**. `keyring` 4 depends on
    an embedded SQL keystore unconditionally, which drags in a C `zstd`
    build that needs a cross C compiler. We depend on `keyring-core` plus
    the one native store crate per platform (`apple-native-keyring-store`,
    `windows-native-keyring-store`) instead.

12. **KeepAlive restarts every exit, including clean ones.** Measured
    2026-10-23: a `KeepAlive` job that exits 0 is started again every
    `ThrottleInterval` (5 s). Hence: a LaunchAgent copy that loses the
    instance lock waits on it instead of exiting; `quit_now` calls
    `autostart::before_quit`, which boots the agent out first; and a copy
    that *is* the job never boots itself out from the Settings toggle
    (`launchctl bootout` would kill it) — the plist change applies at the
    next login. Before 2.6.0 the `auto-launch` crate wrote the same
    `Hoarder.plist` without `KeepAlive`; `sync_on_startup` rewrites it.
    With `HOARDER_HOME` set, the LaunchAgent is never touched.

## Adding a feature

A typical mini-flow:

1. If it has persisted state, add a field to `config::Config` (remember
   `#[serde(default)]`) and a default in `Default for Config`.
2. If it has clipboard-side logic, add a function in `clipboard.rs`.
   State mutations live there and should always end with a
   `save_history()`, `save_permanent()`, etc., that writes through the
   `crypto` layer.
3. If it has UI, add it to `app.rs` (`draw_header` / `draw_list`) or the
   settings panel in `settings.rs`. Settings widgets mutate the cached
   `Config` and call `config::update` in the same frame.
4. If it has a keyboard shortcut, add a `consume_key` arm to
   `HoarderApp::handle_keys`. Consume it there — if the `TextEdit` sees
   the key first it will eat it.
5. Anything OS-specific goes in `platform.rs` or `focus.rs`, with a
   no-op fallback for the other platforms, and must pass
   `cargo check --target x86_64-pc-windows-gnu`.

## Testing

`cargo test` covers the pure pieces: `clipboard::insert_text` (ordering,
cap, move-to-front dedupe, pinned no-op), `Snapshot::nth`, store-lock
poison recovery, the `crypto` AEAD round-trip / tamper / legacy-plaintext
detection, `paths::atomic_write` (no `.tmp` left; a simulated kill
between tmp write and rename leaves the old file decryptable), the log
sink (append, rotation at 1 MiB + 1 byte, timestamp on every line), the
LaunchAgent plist (keys, escaping, `plutil -lint`), the color parser and
the hotkey spelling normalizer. Tests write only to
`$TMPDIR/hoarder-test-*`. Everything touching the window, the
pasteboard, or the keychain is manual:

- Capture 3 strings → popup → see all 3 newest-first on Clips
- Filter, ↓/↑, Enter — pastes the right item into a target app
- Click a row — same as Enter
- Pin (`Ctrl+p`) — clip moves to the Pinned tab; evict via FIFO — survives
- Save secret (`Ctrl+e` → label → Enter) — moves out of Clips, into
  Secrets; restart app, secret still there
- Enter on a secret — value pastes (after Accessibility grant)
- `Ctrl+Backspace` on a secret — disappears from both `secrets.json` and
  Keychain Access.app
- Pause capture toggle — header shows `paused`, new copies don't enter
  the list
- Toggle theme switch — popup recolors live without restart
- Hotkey on a second monitor / another Space — popup appears there
- Verify `~/.hoarder/history.json` is binary (`xxd` shows `HRDR1\0`)
- `grep -c <known-text>` in `~/.hoarder/*.json` returns 0

Windows is type-checked from macOS with
`cargo check --release --target x86_64-pc-windows-gnu`; running it needs a
Windows machine.

## Roadmap

- Windows verification pass on real hardware, plus an install script
- Linux (tray + hotkeys compile; untested)
- Live hotkey rebinding (re-register on config change instead of restart)
- Image clipboard support (`clipboard-rs` already exposes it)
- "Clear all history" button in Settings
