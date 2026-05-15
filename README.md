```
; ; ; ; ; ; ; ; ; ; ; ; ; ; ; ;
 ;   ;   ;   ;   ;   ;   ;   ;
  ; ;     ; ;     ; ;     ; ;
   ;       ;       ;       ;
    & & & &         & & & &
     &   &           &   &
      & &             & &
       &               &
        | | | | | | | |
         |   |   |   |
          | |     | |
           |       |
            : : : :
             :   :
              : :
               :
```

# Hoarder

A tray-resident clipboard manager for macOS, written in pure Rust on top of
[Dioxus 0.7](https://dioxuslabs.com). It captures everything you copy into a
keyboard-driven popup so you can paste any of the last N items, pin the ones
you reuse, and stash the sensitive ones in the OS keychain.

> "copy paste things into nothingness"

---

## Why

Most clipboard managers are GUI-first, mouse-first, and store history as
plaintext on disk. Hoarder is keyboard-first (the popup is just a search bar
+ list), tray-resident (no Dock icon, no Cmd-Tab clutter), and persists
history **encrypted at rest** with a per-install key in `~/.hoarder/.key`.

## Features

- **Global hotkey popup** — `Cmd+Shift+V` (rebindable) opens a focused
  search palette on the right edge of your screen.
- **Slot hotkeys** — `Cmd+Shift+1` through `Cmd+Shift+9` paste a specific
  history slot directly, no UI.
- **Search-as-you-type** filtering with `↑↓` navigation and `Enter` to
  paste.
- **Pinned section** — `Cmd+P` to pin/unpin; survives FIFO eviction and
  app restarts.
- **Secrets section** — `Cmd+E` to move an item out of history into the
  OS keychain. Values are fetched on demand, never persisted in plaintext.
- **In-popup Settings** — `Cmd+,` swaps the popup to a settings panel
  (theme, colors, layout, history size, hotkey, autostart, capture pause,
  password-manager skip).
- **OS-aware light/dark theme** via CSS `prefers-color-scheme`.
- **Sensitive-clipboard skip** — payloads tagged with
  `org.nspasteboard.ConcealedType`, `TransientType`, etc. (1Password,
  Bitwarden, Keychain Access) are never recorded.
- **Encrypted persistence** — `history.json`, `permanent.json`, and
  `secrets.json` are XChaCha20-Poly1305 blobs on disk.
- **Focus restoration** — pastes land in the app you were in before
  opening the popup, not the terminal that launched Hoarder.

## Quick start

```bash
git clone https://github.com/dhishumb/hoarder.git
cd hoarder
cargo run --release
```

First launch:

1. Grant **Accessibility permission** when macOS prompts (System Settings
   → Privacy & Security → Accessibility) — required for synthesized `Cmd+V`.
2. Hit `Cmd+Shift+V` to open the popup.
3. Copy some text, hit `Cmd+Shift+V` again, arrow down, `Enter` to paste.

The tray icon appears in the menubar; right-click it for `Show Hoarder /
Quit`. Settings live inside the popup (`Cmd+,`).

## File locations

Everything lives under `~/.hoarder/`:

| File             | Contents                                          | Encrypted? |
| ---------------- | ------------------------------------------------- | ---------- |
| `config.json`    | UI prefs, hotkeys, sizes, toggles                 | No         |
| `history.json`   | FIFO clipboard ring (default cap: 100, max: 1000) | Yes        |
| `permanent.json` | Pinned items                                      | Yes        |
| `secrets.json`   | Metadata for keychain-backed secrets              | Yes        |
| `.key`           | 32-byte XChaCha20-Poly1305 key, mode `0600`       | —          |

Actual secret **values** are in the macOS Keychain under service `Hoarder`
(one entry per saved secret, keyed by the secret's id).

## Documentation

- [User Guide](docs/USER_GUIDE.md) — every keybind, setting, and flow
- [Developer Guide](docs/DEVELOPER.md) — architecture, modules, and gotchas

## Status

macOS only for now (Linux/Windows code paths exist but aren't tested).
v0.1.0 — usable but not signed/notarized; expect a brief Dock-icon flash at
launch until release polish lands.

## License

TBD — pick one before publishing.
