# Changelog

## v1.0.3 — 2026-05-16

- **Tray right-click menu trimmed to just "Quit Hoarder".** The custom
  *Show Hoarder* and *Settings…* items were silently broken: muda
  emits the click but the event never reaches our handler on macOS.
  Predefined items (the new Quit) work because they dispatch via
  `NSApplication.terminate:` at the AppKit layer. Rather than ship
  broken menu items, we surface those actions through the paths that
  *do* work:
  - **Show**: left-click the tray icon, or press `⌘⇧V`.
  - **Settings**: in-popup Settings button, or press `⌘,`.
- Removed `use_tray_menu_event_handler` block and dead imports.

## v1.0.2 — 2026-05-16

- **Fix: in-popup Settings button** was firing inconsistently. Added
  `type="button"` to prevent default form-submit semantics, hooked
  `onmousedown` in addition to `onclick` so the view-switch latches
  even if one event is intercepted by macOS focus handling, and added a
  diagnostic `hoarder: settings button clicked` log line so the click
  path is verifiable. The `⌘,` shortcut also remains as a guaranteed
  alternative.

## v1.0.1 — 2026-05-16

- **macOS `.app` bundle** via `./install.sh --app` (or
  `scripts/bundle-app.sh` directly). Includes `LSUIElement=true` in
  `Info.plist` — eliminates the brief Dock-icon flash at launch and
  removes Hoarder from `⌘-Tab` switcher cleanly.
- **Generated app + tray icons** — `build.rs` draws a "stacked
  clipboard" mark procedurally at compile time. Tray icon is a 64×64
  monochrome template image embedded as raw RGBA in the binary. App
  icon is a colored rounded-square `.icns` built into the bundle.
- **`uninstall.sh`** also removes `/Applications/Hoarder.app` and any
  repo-local bundle.

## v1.0.0 — 2026-05-15

First public release. Hoarder is a tray-resident clipboard manager for
macOS, written in Rust on top of Dioxus 0.7 desktop.

### Features

- **Global hotkey popup** — configurable, defaults to `⌘⇧V`. Frameless,
  transparent, always-on-top window anchored to the top-right of the
  primary screen.
- **Slot hotkeys** — `⌘⇧1` through `⌘⇧9` paste a specific item directly
  without showing the popup.
- **Search filter** — type to filter the list by case-insensitive
  substring. `↑↓` navigate; `⏎` pastes; auto-scroll keeps the selection
  in view.
- **`Tab` / `⇧Tab`** to jump between Pinned, Recent, and Secrets
  sections.
- **Pinned section** — `⌘P` pins / unpins; pinned items survive FIFO
  eviction and app restarts.
- **Secrets section** — `⌘E` moves a clipboard item out of the on-disk
  buffer and into the macOS Keychain. Only label metadata persists on
  disk (encrypted); values are fetched on demand and synthesized into
  the previously focused app via `⌘V`.
- **In-popup Settings** — `⌘,` swaps the popup to a settings view.
  Appearance (OS-aware theme or custom), layout (live width/height,
  margins), capture (history size 1–1000, pause toggle, sensitive
  clipboard skip, persistence toggle), startup (autostart at login),
  keybinds (toggle hotkey, restart required).
- **OS-aware theme** — popup respects macOS Light/Dark via CSS
  `prefers-color-scheme` by default; custom mode lets you override.
- **Sensitive clipboard skip** — payloads tagged with community UTIs
  (`org.nspasteboard.ConcealedType`, `TransientType`, etc.) by password
  managers like 1Password and Bitwarden are never captured.
- **Encrypted persistence** — `history.json`, `permanent.json`, and
  `secrets.json` are XChaCha20-Poly1305 blobs on disk, keyed by a
  32-byte secret in `~/.hoarder/.key` (mode `0600`).
- **Focus restoration** — captures the frontmost app PID before stealing
  focus and re-activates it via `NSRunningApplication.activate` before
  the synth-paste fires, so pastes land in the right app even when the
  binary was launched from a terminal.
- **Three ways to quit** — right-click tray → Quit Hoarder (native
  `NSApplication.terminate:`), Settings → Quit Hoarder button, or
  `⌘⇧Q` from anywhere. All paths terminate via `libc::_exit(0)` on
  macOS to bypass any stuck `atexit` handlers.
- **All data under `~/.hoarder/`** — `config.json`, `history.json`,
  `permanent.json`, `secrets.json`, `.key`. Legacy installs are
  migrated once from `~/Library/Application Support/Hoarder/`.

### Known limitations

- macOS only verified; Linux / Windows code paths exist but untested.
- Unsigned binary — brief Dock-icon flash at launch until the app is
  bundled with `LSUIElement=true` in `Info.plist`.
- Toggle hotkey rebinding requires restart.
- Saved-secret values are bound to the binary identity in the macOS
  Keychain; in development each `cargo install` rebuild produces a new
  binary that can't read previously-stored secret values. Metadata is
  preserved; users would re-save secrets after upgrading. Solved by a
  signed app bundle.
- Plaintext-typed passwords look like regular clipboard text and *are*
  captured unless you pause capture before copying them, or `⌘E` them
  into Secrets immediately.
