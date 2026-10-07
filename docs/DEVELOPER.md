# Hoarder — Developer Guide

Architecture, module map, build instructions, and the platform gotchas that
bit us on the way here.

## Architecture at a glance

```
┌────────────────────────────────────────────────────────┐
│ main event loop (tao via dioxus-desktop)               │
│  ├─ popup window (frameless, transparent, always-on-top│
│  │   starts hidden, lives forever)                     │
│  ├─ tray icon + muda menu                              │
│  ├─ global hotkeys (configurable toggle + slots 1..9)  │
│  ├─ clipboard-rs change watcher (background thread)    │
│  └─ wry event handler (focus, paste flow)              │
└──────────────────────┬─────────────────────────────────┘
                       │ commands via dioxus event loop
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
                └─ .key            (32-byte AEAD key, mode 0600)
                + macOS Keychain  (service "Hoarder", one entry per secret value)
```

## Module map (`src/`)

| File             | Responsibility                                                                                |
| ---------------- | --------------------------------------------------------------------------------------------- |
| `main.rs`        | App entry, instance lock, Dioxus tree (search + Clips/Secrets tabs), keydown handling, tray    |
| `config.rs`      | `Config` struct + `OnceLock<RwLock<Config>>` accessors (`init`, `get`, `update`), JSON I/O    |
| `clipboard.rs`   | `Entry`, `State`, `Snapshot`, `SlotItem`; capture watcher; pin/unpin; save-as-secret; persist |
| `secrets.rs`     | `SecretRef`, keyring v4 store init, per-id keychain CRUD, encrypted metadata I/O              |
| `paste.rs`       | Async paste pipeline: clipboard write + synthesized `Cmd/Ctrl+V` via `enigo`                  |
| `focus.rs`       | macOS-only: snapshot frontmost app PID, restore via `NSRunningApplication.activate`           |
| `autostart.rs`   | Wraps `auto-launch`; reconciles `config.autostart` with OS state on every launch              |
| `crypto.rs`      | XChaCha20-Poly1305 AEAD for the JSON files; key in `~/.hoarder/.key` (0600)                   |
| `paths.rs`       | All persistence paths under `~/.hoarder/`; legacy migration from `Application Support`        |
| `settings.rs`    | `SettingsPanel` Dioxus component (in-popup, view-swap)                                        |

## Key dependencies

| Crate                   | Why                                                            |
| ----------------------- | -------------------------------------------------------------- |
| `dioxus` (+ `desktop`)  | UI framework. Uses `wry` (webview) + `tao` (windowing)         |
| `clipboard-rs`          | Cross-platform clipboard reads + change notifications          |
| `enigo`                 | Synthesized `Cmd+V` keystroke after paste                      |
| `tray-icon` + `muda`    | Pulled in transitively by `dioxus-desktop`                     |
| `global-hotkey`         | Same; used via `dioxus::desktop::use_global_shortcut`          |
| `keyring` + `keyring-core` | OS-native keychain (Apple/Win/Linux) for secret values      |
| `chacha20poly1305`      | AEAD for the encrypted JSON files                              |
| `auto-launch`           | Login items / autostart                                        |
| `objc2-app-kit`         | macOS focus restoration via `NSWorkspace`/`NSRunningApplication` |
| `serde`/`serde_json`    | All-purpose config + persistence                               |
| `directories`           | Locate the home dir for `~/.hoarder/`                          |
| `tokio`                 | `time::sleep` in the async paste pipeline                      |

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
| `uninstall.sh`    | Stop, remove binary/.app/login item; `--purge` / `--keep` for `~/.hoarder/`.         |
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

### Paste path

1. User presses `Enter` (or a slot hotkey). Dioxus event handler resolves
   the selected `FilteredItem` (or `SlotItem` for direct slots).
2. The popup is hidden synchronously (`set_visible(false)`) and an async
   task is `spawn`ed.
3. The task sleeps 40 ms, calls `focus::restore_prev_app()` (re-activates
   whatever app was frontmost before the popup opened), sleeps another
   60 ms, writes the value to the OS clipboard via `clipboard-rs`, sleeps
   20 ms, and synthesizes `Cmd+V` (or `Ctrl+V` off-mac) via `enigo`.
4. For Secret rows the value is fetched from the keychain via
   `secrets::fetch(id)` before step 3.

### Persistence

- `config::update(|c| ...)` mutates the in-memory `Config`, bumps
  `config::generation()`, and writes `config.json` synchronously. The
  popup polls the generation counter every 400 ms (one atomic load) and
  only clones the `Config` into its Signal when it moved. The clipboard
  state has the same `clipboard::generation()` scheme at 200 ms, so a
  hidden popup costs two atomic loads a second, not a history clone.
- `Entry.text` is `Arc<str>`. The render path clones entries freely
  (snapshot → filtered list → section vectors → row props); with `Arc`
  those are pointer copies, and `Snapshot == Snapshot` short-circuits on
  pointer equality for unchanged entries. `serde`'s `rc` feature makes it
  serialize as a plain string.
- `save_history`, `save_permanent`, `save_secrets_metadata` all
  serialize to JSON bytes → `crypto::encrypt(&bytes)` → file write. They
  fire on every mutation that touches the corresponding `State` slice.
- `crypto::decrypt` recognizes the `b"HRDR1\0"` magic header. Files that
  don't have it are treated as legacy plaintext-JSON and silently migrated
  on first load (the next `save_*` call rewrites them encrypted).

### Settings as a view

The popup hosts two views inside one Dioxus tree, switched by a
`Signal<View>`. `View::Clipboard` renders the search field, the
`clips · secrets` tab switch (`Signal<Tab>`, toggled by `Tab`) and the
list; `View::Settings` renders `settings::SettingsPanel` with the same
root container. The list is deliberately chrome-free: one `ClipRow` /
`SecretRow` per item, a 2px left bar for pinned rows, a hairline between
the pinned block and the rest, and nothing else. Slot hotkeys are not
labelled in the UI; `Snapshot::nth` defines their order. We do **not** open a second native window (we tried; new
webviews silently die on macOS unless force-shown post-init, see "Gotchas"
below).

## Gotchas, in the order we hit them

1. **dioxus window-state restore**. Dioxus writes a `window-state.json`
   to `$TMPDIR` and restores `(x, y, width, height)` to any new window
   whose `WindowBuilder::with_position` was not set. Result: secondary
   windows can land off-screen at the popup's last position. Mitigation:
   always set `with_position` on every `WindowBuilder`.

2. **Tray icon left-click bypass**. `init_tray_icon` hardcodes
   `with_menu_on_left_click(false)`, and dioxus's internal tray handler
   auto-calls `set_visible(true) + set_focus()` on left-click — *before*
   user-level event handlers see it. Solution:
   `Config::with_tray_icon_show_window_on_click(false)` and handle clicks
   ourselves via `use_tray_icon_event_handler`.

3. **macOS Dock icon flash**. Setting `NSApplication.activationPolicy =
   .accessory` via `objc2-app-kit` after the event loop starts hides the
   Dock icon for the rest of the session, but the icon still flashes
   briefly at launch. The release fix is `LSUIElement=true` in
   `Info.plist`, which requires bundling.

4. **`IntoAccelerator for &str` only, not `String`**. Dioxus's
   `use_global_shortcut` can't take a runtime-built string. For the
   configurable toggle hotkey we `Box::leak` the configured `String` once
   at startup to satisfy the `&'static str` bound. Cost: rebinding
   requires a restart.

5. **dioxus `Signal` borrow panics in `match` arms**. `match *signal.peek() {
   Variant { x } => mutator() }` keeps the peek guard alive through the
   match arm, so any `signal.set` inside the arm trips
   `AlreadyBorrowed`. Always copy out: `let v = *signal.peek(); match v
   { ... }`.

6. **`dioxus::document::eval`-as-fire-and-forget**. The returned `Eval`
   future runs synchronously inside `DesktopEvaluator::create` because
   the JS is dispatched to the webview at construction, so `let _ = eval(...)`
   does execute. Good. But the JS itself races macOS focus assignment on
   secondary window shows — `focus_search_input` chains a double
   `requestAnimationFrame` and a 80/200 ms `setTimeout` to be sure.

7. **Keychain entries are bound to the binary identity**. `cargo run
   --release` produces a fresh binary on every code change; macOS
   Keychain Services refuses to hand previously-stored entries back to
   the new binary. So we keep the **AEAD key for files** in a 0600 file at
   `~/.hoarder/.key`, not in the keychain — that survives rebuilds. The
   individual user-defined Secrets *do* live in the keychain. For
   installed builds, `scripts/install.sh` signs with a stable local cert
   so the identity (and therefore the ACL match) is the same across
   upgrades; for `cargo run` dev builds the annoyance remains.

8. **Focus restoration through unbundled launches**. When you `cargo
   run` from a terminal and the popup hides, macOS sometimes bounces
   focus back to the launching terminal (the parent process) instead of
   the user's intended target app. Fix: `focus::capture_prev_app` snapshots
   `NSWorkspace.frontmostApplication` *before* the popup steals focus, and
   `focus::restore_prev_app` re-activates that exact app via
   `NSRunningApplication.activateWithOptions` before the synth-paste
   fires.

9. **Two instances**. Autostart plus a Finder double-click used to give
   you two Hoarders: two clipboard watchers, two histories in RAM, and a
   second set of hotkey registrations that silently failed. `main` now
   takes a `File::try_lock` on `~/.hoarder/hoarder.lock` and exits if it
   can't. The lock is released by the kernel on any exit path, including
   `libc::_exit`.

10. **Autostart path drift**. `auto-launch` registers an absolute path. When
    the binary moves (1.0.x `~/.cargo/bin` → `/Applications/Hoarder.app`)
    the login item points at nothing and `is_enabled()` still says true.
    `config.autostart_path` remembers what was registered; `sync_on_startup`
    re-registers when it differs. When running from a bundle we register
    the `.app`, not the inner executable.

## Adding a feature

A typical mini-flow:

1. If it has persisted state, add a field to `config::Config` (remember
   `#[serde(default)]`) and a default in `Default for Config`.
2. If it has clipboard-side logic, add a function in `clipboard.rs`.
   State mutations live there and should always end with a
   `save_history()`, `save_permanent()`, etc., that writes through the
   `crypto` layer.
3. If it has UI, add it to the popup rsx in `main.rs` and/or the
   settings panel in `settings.rs`. Signals are Copy; capture them into
   closures by move.
4. If it has a keyboard shortcut, add to the input element's `onkeydown`
   match in `main.rs`. Remember the borrow-in-match pattern (gotcha #5).

## Testing

`cargo test` covers the pure pieces: `clipboard::insert_text` (ordering,
cap, move-to-front dedupe, pinned no-op), `Snapshot::nth`, and the
`crypto` AEAD round-trip / tamper / legacy-plaintext detection. Everything
touching the webview, the pasteboard, or the keychain is manual:

- Capture 3 strings → popup → see all 3 newest-first
- Filter, ↓/↑, Enter — pastes the right item into a target app
- Pin (`Cmd+P`), evict via FIFO — pinned item survives
- Save secret (`Cmd+E` → label → Enter) — moves out of Recent, into
  Secrets; restart app, secret still there
- Enter on a secret — value pastes (after Accessibility grant)
- `Cmd+Backspace` on a secret — disappears from both `secrets.json` and
  Keychain Access.app
- Pause capture toggle — header shows `paused`, new copies don't enter
  the list
- Toggle theme switch — popup recolors live without restart
- Verify `~/.hoarder/history.json` is binary (`xxd` shows `HRDR1\0`)
- `grep -c <known-text>` in `~/.hoarder/*.json` returns 0

## Roadmap

- Linux + Windows verification passes (including an install.sh pass there)
- Live hotkey rebinding (would need to drop `use_global_shortcut` in
  favor of `DesktopContext::create_shortcut` + manual handle management)
- Image clipboard support (`clipboard-rs` already exposes it)
- "Clear all history" button in Settings
- Optional encrypted backup / sync
