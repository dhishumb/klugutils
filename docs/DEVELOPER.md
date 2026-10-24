# Hoarder — Developer Guide

Architecture, module map, build instructions, and the platform gotchas that
bit us on the way here.

## Architecture at a glance

```
  hoarder copy|paste|ls|rm|pin|clear|show|status   (cli.rs, client role)
                       │  newline-delimited JSON, one request per
                       │  connection (ipc.rs: Request / Response)
                       ▼
             ~/.hoarder/hoarder.sock (0600)
                       │
┌──────────────────────┴─────────────────────────────────┐
│ hoarder daemon                (no tray, no Dock icon)  │
│  ipc server thread ── store::* directly; Show/Settings │
│                       via main::dispatch_external;     │
│                       Reload → config + hotkeys        │
│ winit event loop (via eframe), main thread             │
│  ├─ one egui viewport "Hoarder panel": frameless,      │
│  │   transparent, AXFloatingWindow subrole, floating   │
│  │   level, not movable, starts hidden, lives forever  │
│  ├─ global hotkeys: toggle, copy, slots 1..9           │
│  │   (global-hotkey; re-registered on Reload)          │
│  └─ app::HoarderApp — draws the centred panel, owns    │
│      UI state, sizes the viewport to its rows,         │
│      thumbnail textures (decoded on a worker thread)   │
└──────────────────────┬─────────────────────────────────┘
                       │ mpsc<Event> + Context::request_repaint
                       │ from the hotkey listener thread and
                       │ the ipc server (main::dispatch)
                       │
    clipboard-rs change watcher (background thread):
    files → text → image (PNG)
                       │
                       ▼
            ┌──────────────────────────┐
            │  store::State            │
            │  (Arc<Mutex<...>>)       │
            │  ├─ items: Vec<Item>     │
            │  │   newest first, Kind: │
            │  │   Text|Image|Files,   │
            │  │   pinned flag         │
            │  └─ secrets: Vec<Ref>    │
            └──────────┬───────────────┘
                       │
                       ▼
                ~/.hoarder/
                ├─ config.json     (plaintext UI prefs)
                ├─ items.json      (XChaCha20-Poly1305)
                ├─ blobs/<id>.png  (XChaCha20-Poly1305, image bytes)
                ├─ secrets.json    (XChaCha20-Poly1305, metadata only)
                ├─ .key            (32-byte AEAD key, mode 0600)
                ├─ hoarder.sock    (CLI socket, mode 0600)
                ├─ hoarder.log(.1) (stderr, appended, rotated at 1 MiB)
                ├─ launchd.log     (launchd's stderr: pre-log-install output only)
                └─ *.json.migrated (pre-2.7 history/permanent, converted once)
                + ~/Library/LaunchAgents/Hoarder.plist (KeepAlive, runs
                  `hoarder daemon`; when "Launch at login" is on)
                + OS keychain (macOS Keychain / Windows Credential Manager;
                  service "Hoarder", one entry per secret value)
```

The window is hidden almost all the time, and eframe only runs a frame
when something asks for one. The hotkey listener thread (blocking on the
`global-hotkey` receiver) and the socket server go through
`main::dispatch`, which pushes an `Event` on an mpsc channel and calls
`Context::request_repaint()`; `HoarderApp::ui` drains the channel at the
top of the frame and shows/hides the viewport with `ViewportCommand`s.
While visible it asks for a repaint every 250 ms to pick up clipboard
and config changes. There is no tray icon (2.8.0): the panel opens with
the hotkey or `hoarder show`, Settings with `Ctrl+,` inside it.

## Module map (`src/`)

| File             | Responsibility                                                                                |
| ---------------- | --------------------------------------------------------------------------------------------- |
| `main.rs`        | Entry: `cli::parse`, then the daemon (`run_daemon`: instance lock, eframe launch, `Event`) or a client command; `Hotkeys` (one manager for the run, `apply` unregisters everything and registers a config's shortcuts, id → event table read by the listener thread), `reload_hotkeys`; `dispatch_external` for the socket server |
| `cli.rs`         | Hand-rolled argument parsing (`parse`, pure) and the client side of `copy/paste/ls/rm/pin/clear/show/status`; bare `hoarder` copies stdin when it is a pipe or file, else runs the daemon |
| `ipc.rs`         | `Request`/`Response`/`WireItem`/`WireKind` (serde, base64 image bytes), the daemon's socket server thread and `request()` for clients; Windows stubs return "unsupported" |
| `app.rs`         | `HoarderApp`: the centred panel (44 pt header, 36 pt rows, 24 pt footer), show/hide, resize-to-content, keyboard handling, the all/pinned/secrets list, paste flow; `rows_on_show` for the native show path |
| `settings.rs`    | The Settings view inside the panel (egui widgets, saves as you type; hotkey edits re-register on leaving the field) |
| `platform.rs`    | `center_panel_origin` / `panel_height` / `visible_rows` (pure placement); macOS: accessory activation policy, all-Spaces + tiler-proof window (decision 16), cursor monitor, native present, Apple Symbols fallback font. Windows: cursor monitor, native present |
| `color.rs`       | CSS-ish color string parser for the custom theme                                              |
| `config.rs`      | `Config` struct + `OnceLock<RwLock<Config>>` accessors (`init`, `get`, `update`), JSON I/O    |
| `store.rs`       | `Item`, `Kind` (text / image / files), `State`, `Snapshot`, `SlotItem`; capture watcher (files → text → image, `pick_payload`); dedupe + eviction; pin/unpin; save-as-secret; `items.json` + encrypted `blobs/`; one-shot `permanent`+`history` → `items` conversion |
| `secrets.rs`     | `SecretRef`, keyring-core store init, per-id keychain CRUD, encrypted metadata I/O            |
| `paste.rs`       | Blocking paste pipeline (worker thread): clipboard write (`set_text` / `set_image` / `set_files`) + synthesized `Cmd/Ctrl+v` via `enigo` when `paste_on_select` is on and Accessibility is trusted (else copy + focus hand-back); `put_on_clipboard` writes an item with capture suppressed |
| `focus.rs`       | Remember the frontmost app before the panel takes focus; re-activate it before pasting (macOS + Windows) |
| `autostart.rs`   | Writes/loads `~/Library/LaunchAgents/Hoarder.plist` (KeepAlive) via `launchctl`; reconciles it with `config.autostart` on launch; unloads it before Quit. macOS only, "unsupported" elsewhere |
| `log.rs`         | `install()`: stderr → pipe → writer thread → `~/.hoarder/hoarder.log`, appended, rotated to `.1` past 1 MiB, every line timestamped to the ms; `flush()` before `_exit`/abort |
| `crypto.rs`      | XChaCha20-Poly1305 AEAD for the JSON files; key in `~/.hoarder/.key` (0600)                   |
| `paths.rs`       | All persistence paths under `~/.hoarder/` (`$HOARDER_HOME` overrides), `blobs/`, the socket name; `atomic_write` (tmp → fsync → rename); legacy migration from `Application Support` |

## Key dependencies

| Crate                   | Why                                                            |
| ----------------------- | -------------------------------------------------------------- |
| `eframe` + `egui`       | UI. Native immediate-mode rendering (glow), no webview         |
| `global-hotkey`         | System-wide shortcuts; events arrive on a crossbeam receiver   |
| `clipboard-rs`          | Cross-platform clipboard reads/writes (text, image, files) + change notifications |
| `image` (png only)      | Thumbnails for image rows; PNG validation for `copy --image`; app icon PNGs in `build.rs` |
| `base64`                | Image bytes inside the socket's JSON                           |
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
cargo test                  # unit tests: store insert/dedupe/cap, ipc, cli parsing, crypto, …
cargo test -- --ignored     # macOS: real daemon in a scratch HOARDER_HOME, driven by the CLI
hoarder --version           # prints the version and exits; used by the installer's smoke test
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

1. `run_daemon` calls `store::start_capture()` after `paths::migrate_legacy()`
   and `config::init()`, then `ipc::serve()`.
2. `start_capture` converts a pre-2.7 `permanent.json` + `history.json`
   into `items.json` if that file does not exist yet
   (`migrate_layout_in`: permanent → `pinned: true` first, then history
   newest first; the old files become `*.migrated`). It loads
   `items.json` (an unreadable one is moved to `items.json.corrupt`, never
   overwritten) and `secrets.json` metadata, applies the caps, advances
   `NEXT_ID` past every persisted id, deletes blobs no item refers to, and
   spawns the watcher thread (`ClipboardWatcherContext::<Handler>`).
3. `capture_current` checks `available_formats()` for the sensitive UTIs
   and `capture_paused`, then reads the clipboard in priority order
   (`pick_payload`, pure and unit-tested; each reader runs only if the
   ones before it came back empty): `has(Files)`/`get_files`, then
   `get_text`, then `has(Image)`/`get_image` → `to_png`. Text beats an
   image because Excel, Keynote and browsers put a rendered picture next
   to copied text. A payload matching the suppressed `Fingerprint` (our
   own clipboard write) is skipped; anything else goes to `push`.
4. `push` applies the size caps (`max_entry_bytes` for text,
   `max_image_bytes` for the PNG), validates image PNGs, writes a new
   image's encrypted blob, then calls the pure `insert`: same content as a
   pinned item or the newest item → no-op; same content deeper in the
   list → moved to the front keeping its id; otherwise a new item. Same
   content means text equality, image `(len, DefaultHasher)` over the PNG
   bytes, or the same path list. `evict` then drops the oldest unpinned
   items past `history_size` (pinned items never count or go), their
   blobs are deleted, `GENERATION` is bumped and `items.json` saved.
   `insert` has no global state so it's unit-tested directly.

### Command line path

1. `main` parses the arguments (`cli::parse`, pure). `daemon` (or no
   arguments with a terminal or `/dev/null` on stdin) runs the daemon;
   everything else is a client and exits with its status (usage error 2,
   failure 1).
2. The client connects to `hoarder.sock`, writes one JSON `Request` line,
   half-closes, and reads one `Response` line. A missing socket or a
   refused connection is "daemon not running".
3. The daemon's `ipc` thread accepts, spawns a thread per connection
   (30 s I/O timeout, request size capped from the config), and answers
   from `store` directly. `Copy` stores through `push(…, explicit)`
   (recorded even while paused) and then `paste::put_on_clipboard`
   writes it with capture suppressed. `Show`/`ShowSettings` go through
   `main::dispatch_external` → `dispatch`, the same path as the hotkeys.
   `Quit` answers, then calls `quit_now`.
4. The socket is bound as `.sock.tmp`, chmodded 0600 and renamed to
   `hoarder.sock`, so it is never reachable with wider permissions; a
   stale socket from a killed daemon is removed first (the daemon holds
   the instance lock, so nothing else owns it).

### Show path

1. The hotkey thread (or `hoarder show` via the socket) calls
   `main::dispatch(Event::Toggle | Show)`. While hidden, `dispatch`
   first calls `platform::present_window(cfg, app::rows_on_show(..))`:
   on the main queue it captures the frontmost app, sets the NSWindow
   frame to `center_panel_origin(cursor monitor, panel_width, rows)`,
   orders it front and runs the activation retries. Then it sends the
   `Event` and calls `request_repaint()`.
2. `HoarderApp::ui` drains the channel. `show()` captures the frontmost
   app again, resets the search state and the view (List), remembers the
   cursor's monitor, and sends `InnerSize` + `OuterPosition` for the
   rows the list will show (`platform::panel_viewport_frame`), then
   `Visible(true)` and `Focus`. The log says `panel shown (N rows)`.
3. Every frame, `fit_to_content` compares (width, rows) with what was
   last applied and, when the filtered row count changed, resizes and
   re-centres on the monitor the panel opened on (so moving the mouse
   while typing never moves it). `InnerSize` goes first: on macOS a
   resize keeps the bottom edge, so the top must be put back.
4. For the first 1 s after showing, "viewport not focused" is ignored;
   after that, losing focus hides the panel (that's how clicking
   elsewhere closes it). `Esc` hides it too.

### Paste path

1. `Enter` or a row click resolves the selected `Row`; a slot hotkey
   resolves `Snapshot::nth(n)` instead. The keystroke is sent only when
   `paste_on_select` is on *and* `accessibility_trusted(false)` (checked
   per paste); otherwise the item is copied, focus is handed back, and
   the footer has told the user to press ⌘v. Secrets then linger 30 s.
2. `paste_item` hides the viewport and calls `focus::restore_prev_app()`
   on the UI thread, then spawns a worker thread.
3. The worker fetches the keychain value for secrets, sleeps 100 ms (the
   hide and the focus hand-back need a moment in the window server),
   writes the value to the OS clipboard via `clipboard-rs`, waits 20 ms,
   and synthesizes `Cmd+v` (`Ctrl+v` off-mac) via `enigo`. Images are
   decrypted from their blob and written with `set_image`, files with
   `set_files` (file URLs); both suppress their own capture (for images,
   the RGBA PNG clipboard-rs will hand back) and move the item to the
   front with `store::touch`, as re-copying a text does.
4. Slot hotkeys only hand focus back when the panel was actually open —
   otherwise the target app is already frontmost and re-activating a
   stale PID would steal the paste.

### Persistence

- `config::update(|c| ...)` mutates the in-memory `Config`, bumps
  `config::generation()`, and writes `config.json` synchronously. Loading
  drops keys earlier versions wrote (`popup_*`, `margin_*`,
  `quit_hotkey`) by rewriting the file when it still has them. The
  panel compares the generation counter once per frame (one atomic
  load) and only clones the `Config` when it moved. The store has the
  same `store::generation()` scheme. Hidden, the panel runs no frames at
  all.
- `Kind::Text` holds an `Arc<str>`, so the per-frame `items()` list is
  pointer copies, and `Snapshot == Snapshot` short-circuits on pointer
  equality for unchanged items. `serde`'s `rc` feature makes it
  serialize as a plain string. Image items hold only metadata (`w`, `h`,
  the blob path relative to the data dir, `len`, `hash`); the bytes are
  read from the blob on paste, `hoarder paste`, and for thumbnails
  (decoded on a worker thread, uploaded as a texture, cached per id and
  dropped when the item goes).
- `save_items` and `save_secrets_metadata` serialize to JSON bytes →
  `crypto::encrypt(&bytes)` → `paths::atomic_write`. They fire on every
  mutation that touches the corresponding `State` slice. With
  `persist_history` off, `save_items` writes the pinned items only. Every file Hoarder writes (`config.json`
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
- `HOARDER_ISOLATED=1` runs a daemon with no clipboard watcher, no
  system-clipboard writes and no global hotkeys. The integration test
  sets it (with `HOARDER_HOME`) so a scratch daemon never feeds test data
  to, or steals hotkeys from, a Hoarder you are actually using.
- `crypto::decrypt` recognizes the `b"HRDR1\0"` magic header. Files that
  don't have it are treated as legacy plaintext-JSON and silently migrated
  on first load (the next `save_*` call rewrites them encrypted).

### Settings as a view

The panel hosts two views in one viewport, switched by `View`.
`View::List` draws three fixed bands — the 44 pt header (search field,
`ALL · PINNED · SECRETS`), the list (36 pt rows, `item_spacing.y = 0`),
the 24 pt footer (key hints or the Accessibility hint) — each in its own
`UiBuilder::max_rect`, so the window height is exactly `panel_height(rows)`;
`View::Settings` draws `settings::Panel` over the whole frame at the full
`panel_rows` height. A hotkey field reports `Action::HotkeysChanged` when
it loses focus after an edit (and a pending edit is applied when Settings
closes); the app then calls `main::reload_hotkeys`. Keyboard shortcuts are consumed at the top of the frame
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
   run` from a terminal and the panel hides, macOS sometimes bounces
   focus back to the launching terminal (the parent process) instead of
   the user's intended target app. Fix: `focus::capture_prev_app` snapshots
   `NSWorkspace.frontmostApplication` *before* the panel steals focus, and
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

6. **The panel lived on one Space**. A window is bound to the Space that
   was active when it was created (at login: usually Desktop 1), so the
   hotkey on any other Space "showed" it somewhere else.
   `platform::configure_window` sets `CanJoinAllSpaces |
   FullScreenAuxiliary` on the NSWindow, reached through
   `raw-window-handle` on the first frame.

7. **The panel opened on the primary monitor**. With several displays the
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
   startup is the one exception, which hid this bug). So the hotkey and socket
   threads go through `main::dispatch`: when the panel is hidden, a
   show/toggle first calls `platform::present_window`, which positions
   the NSWindow / HWND and orders it front natively (on the main thread
   via `dispatch2` on macOS), and only then sends the `Event` and asks for
   a repaint. Slot pastes and the copy chord while hidden are handled on
   the hotkey thread without a frame. `app::VISIBLE` mirrors the app's state for
   this decision. The app must also not loop on `request_repaint_after`
   while hidden.

9. **Focus-loss hides, including right after show**. The viewport reports
   `focused == Some(false)` for a frame or two after `Visible(true)`
   until the OS makes it key. `FOCUS_GRACE` (1 s) covers that; without
   it the panel hid itself immediately.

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

13. **A Unix socket path is at most 103 bytes** (macOS `sun_path`).
    A deep `$HOARDER_HOME` (a sandbox's scratch dir, for instance) makes
    `bind`/`connect` fail with "path must be shorter than SUN_LEN"; both
    errors now say how long the path is. The daemon binds a *shorter*
    temporary name (`.sock.tmp`) and renames it, so the temporary name
    never fails where the real one would fit.

14. **egui's fonts have no `▤`, `⌃`, `⌘`, `⌥`, `⌫` or `⏎`.** The default
    fonts are Ubuntu-Light + emoji fallbacks for proportional text, Hack
    for monospace; only Hack has all of `¶ ▣ ▤`, so the row glyphs are
    drawn with `FontId::monospace`. None of them has the macOS key
    glyphs (checked against the cmaps of all four bundled fonts), so slot
    badges and hints drew boxes until 2.8.0, which adds
    `/System/Library/Fonts/Apple Symbols.ttf` as a fallback to both
    families (`platform::symbol_font`, macOS only).

15. **A borderless winit window is an `AXStandardWindow`, so tilers tile
    it.** tatami (and yabai, AeroSpace) manage a window when its AX role
    is `AXWindow` and its subrole `AXStandardWindow`; measured on
    2026-10-23, the 2.7 popup (style mask Borderless | Resizable |
    Miniaturizable) reported exactly that and escaped tatami only
    because the daemon is an Accessory-policy app. `configure_window`
    now calls `setAccessibilitySubrole(NSAccessibilityFloatingWindowSubrole)`
    (`NSWindow` conforms to `NSAccessibility` in objc2-app-kit 0.3.2),
    `setLevel(NSFloatingWindowLevel)` explicitly (winit's always-on-top
    is the same level, but this is now logged), adds `Transient |
    IgnoresCycle` to the collection behaviour and `setMovable(false)`.
    The log line `window subrole AXFloatingWindow level 3 movable false`
    confirms it; `osascript -e 'tell application "System Events" to tell
    (first process whose unix id is <pid>) to get subrole of every
    window'` must say `AXFloatingWindow` and `tatami list-windows --json`
    must not list the panel. Address the process by pid: `process
    "hoarder"` resolves to whichever `hoarder` System Events finds first.
    The window title is `Hoarder panel` so a title rule can single it out.

## Adding a feature

A typical mini-flow:

1. If it has persisted state, add a field to `config::Config` (remember
   `#[serde(default)]`) and a default in `Default for Config`.
2. If it has clipboard-side logic, add a function in `store.rs`.
   State mutations live there and should always end with
   `save_items()` (and `secrets::save_metadata` for secrets), which
   write through the `crypto` layer. If the CLI needs it, add a
   `Request` variant in `ipc.rs` and a subcommand in `cli.rs`.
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

`cargo test` covers the pure pieces: `store::insert` (ordering, cap,
eviction skipping pinned items, move-to-front dedupe for text / images /
files, pinned no-op), `Snapshot::nth`, store-lock poison recovery, the
`permanent`+`history` → `items` conversion (fixture written with
`crypto::encrypt_with`, idempotent, unreadable files left in place),
every IPC `Request`/`Response` through serde_json and a 1 MiB image
through base64, CLI parsing and `ls` formatting, the stability of
clipboard-rs's PNG re-encode that image suppression relies on, the `crypto` AEAD round-trip / tamper / legacy-plaintext
detection, `paths::atomic_write` (no `.tmp` left; a simulated kill
between tmp write and rename leaves the old file decryptable), the log
sink (append, rotation at 1 MiB + 1 byte, timestamp on every line), the
LaunchAgent plist (keys, escaping, `plutil -lint`), the color parser and
the hotkey spelling normalizer. Tests write only to
`$TMPDIR/hoarder-test-*`. The panel placement (`center_panel_origin`
for a 2560×1440 monitor at (3432, −163)), the row clamp, the config
defaults / clamps / legacy-key cleanup and the capture priority are unit
tests too. Everything touching the window, the pasteboard, or the
keychain is manual:

- Capture 3 strings → panel → see all 3 newest-first on All, the panel
  640×176 (44 + 3 × 36 + 24)
- Filter, ↓/↑, Enter — pastes the right item into a target app
- Click a row — same as Enter
- Pin (`Ctrl+p`) — the row gets a dot on All and shows on Pinned; evict via FIFO — survives
- Save secret (`Ctrl+e` → label → Enter) — moves out of All, into
  Secrets; restart app, secret still there
- Enter on a secret — value pastes (after Accessibility grant)
- `Ctrl+Backspace` on a secret — disappears from both `secrets.json` and
  Keychain Access.app
- Pause capture toggle — header shows `paused`, new copies don't enter
  the list
- Toggle theme switch — panel recolors live without restart
- Hotkey on a second monitor / another Space — panel appears centred there
- With tatami running: the subrole / `list-windows` check in gotcha 15
- Change the toggle hotkey in Settings, leave the field — the log shows
  every shortcut unregistered and registered again; the new chord works
- Verify `~/.hoarder/history.json` is binary (`xxd` shows `HRDR1\0`)
- `grep -c <known-text>` in `~/.hoarder/*.json` returns 0

`cargo test -- --ignored` (macOS, needs the GUI session) runs
`tests/cli_roundtrip.rs`: it starts `hoarder daemon` with a scratch
`HOARDER_HOME` and `HOARDER_ISOLATED=1`, then `copy` (stdin text, an
image file, two files), `paste` (byte-identical PNG), `ls`, `kill -9`,
restart, checks all three items and that `items.json` decrypts, then
`status`, `pin`, `clear`, `rm`.

Windows is type-checked from macOS with
`cargo check --release --target x86_64-pc-windows-gnu`; running it needs a
Windows machine.

## Roadmap

- Windows verification pass on real hardware, plus an install script
- Linux (hotkeys compile; untested)
- Windows transport for the command line (named pipes)
- "Clear all history" button in Settings
