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

A tray-resident clipboard manager for macOS and Windows, written in pure
Rust on [egui](https://github.com/emilk/egui). It captures everything you
copy into a keyboard-driven popup so you can paste any of the last N
items, pin the ones you reuse, and stash the sensitive ones in the OS
keychain.

> "copy paste things into nothingness"

---

## Why

Most clipboard managers are GUI-first, mouse-first, and store history as
plaintext on disk. Hoarder is keyboard-first (the popup is a search field
over a list of one-line clips, nothing else), tray-resident (no Dock icon,
no Cmd-Tab clutter), and persists history **encrypted at rest** with a
per-install key in `~/.hoarder/.key`.

## Features

- **Control all the way** — `Ctrl+Shift+c` copies in whatever app you're
  in (Hoarder sends the OS copy keystroke), so ⌘ stays free for apps
  that use it as a leader.
- **Global hotkey popup** — `Ctrl+Shift+v` (same on Windows,
  rebindable) opens a focused search palette at the top-right of the
  screen your cursor is on, on any Space / virtual desktop.
- **Slot hotkeys** — `Ctrl+Shift+1` through `Ctrl+Shift+9` paste slot N
  directly, no UI. Bind any pinned item or secret to a slot with
  `Ctrl+1`–`Ctrl+9`; unbound slots follow list order.
- **Names** — `Ctrl+l` gives a pinned clip a short name to search by.
- **Text, images and files** — a copied screenshot or image is kept as
  an encrypted PNG (with a thumbnail in the popup), copied Finder files
  as their paths (pasting them into Finder copies the files again). Rows
  are marked `¶` text, `▣` image, `▤` files.
- **Command line** — `hoarder copy` / `paste` / `ls` / `rm` / `pin` /
  `clear` / `show` / `status`, in the spirit of `pbcopy`/`xclip`:
  `echo hi | hoarder`, `hoarder paste -n 2`, `hoarder copy --image
  shot.png`, `hoarder copy *.pdf`. The CLI talks to the running Hoarder
  over a private Unix socket (macOS; not yet on Windows).
- **Search-as-you-type** filtering with `↑↓` navigation and `Enter` to
  paste.
- **Three tabs** — `clips` (recent history), `pinned`, `secrets`; `Tab`
  cycles through them.
- **Pinned clips** — `Ctrl+p` to pin/unpin; pinned clips get their own tab
  and survive FIFO eviction and restarts.
- **Secrets** — `Ctrl+e` moves a clip out of history into the OS keychain
  (macOS Keychain, Windows Credential Manager). Values are fetched on
  demand, never persisted in plaintext.
- **In-popup Settings** — `Ctrl+,` swaps the popup to a settings panel
  (theme, colors, layout, history size, hotkey, autostart, capture pause,
  password-manager skip).
- **OS-aware light/dark theme**, or custom colors.
- **Sensitive-clipboard skip** (macOS) — payloads tagged with
  `org.nspasteboard.ConcealedType`, `TransientType`, etc. (1Password,
  Bitwarden, Keychain Access) are never recorded.
- **Encrypted persistence** — `items.json`, the image files under
  `blobs/`, and `secrets.json` are XChaCha20-Poly1305 blobs on disk.
- **Paste on select (optional)** — Hoarder can also send the `⌘v`
  keystroke itself (Settings → Paste; needs Accessibility). Off by
  default: selecting copies, you paste.
- **Focus restoration** — pastes land in the app you were in before
  opening the popup, not the terminal that launched Hoarder.

## Install

This is a private repo: clone it and build on your own machine. There are
no release downloads or CI builds. **Requires Rust 1.85+** from
[rustup.rs](https://rustup.rs) and, on macOS, the Xcode command line
tools.

```bash
git clone https://github.com/dhishumb/hoarder.git
cd hoarder
./scripts/install.sh
```

`install.sh` builds the release binary, installs it to `~/.local/bin/hoarder`
(`PREFIX=/usr/local` to change that), and on macOS builds
`/Applications/Hoarder.app` — `LSUIElement=true`, so there is no Dock-icon
flash and no Cmd-Tab entry, just the menubar icon. Launch it from Spotlight
or with `open -a Hoarder`.

On macOS the installer also signs both with a local self-signed certificate
(`hoarder-codesign`, created on the first run with one password prompt).
That gives every build the same code identity, so the Accessibility grant
and your saved Secrets survive upgrades instead of resetting each time.
Skip with `HOARDER_SKIP_CODESIGN=1`; skip the .app with
`HOARDER_SKIP_MACAPP=1`. `./scripts/install.sh --help` lists every knob.

```bash
hoarder --version   # → hoarder 2.0.0
```

### Windows

There is no installer script for Windows yet. Build and run the binary
directly:

```powershell
cargo build --release
.\target\release\hoarder.exe
```

Hoarder lives in the notification area (tray). Turn on **Launch at
login** in Settings (`Ctrl+,`) to register it as a startup app. All
`Cmd` shortcuts in the docs are `Ctrl` on Windows.

### Upgrading

```bash
cd hoarder
git pull
./scripts/install.sh --upgrade
```

Rebuilds, replaces the binary and the .app, and if Hoarder is running
relaunches it on the new build (`HOARDER_NO_RELAUNCH=1` to leave it alone).
Your `~/.hoarder/` is never touched. Upgrading from 1.0.x removes the old
`~/.cargo/bin/hoarder` so it can't shadow the new one, and the first paste
of a saved Secret may show one Keychain prompt — click *Always Allow*.

### Uninstall

```bash
cd hoarder
./scripts/uninstall.sh            # asks before deleting ~/.hoarder/
./scripts/uninstall.sh --purge    # deletes it without asking
```

Stops any running instance, removes the binary, `/Applications/Hoarder.app`,
and the login item.

### Sharing a build

`./scripts/make-dmg.sh` packs the .app into `dist/Hoarder-<version>.dmg`
for a Mac that won't build from source. Note the local signing cert only
exists in your keychain, so on the other machine it behaves like an ad-hoc
signature: it opens, but their Accessibility grant won't persist across
.dmg installs. Cloning and running `scripts/install.sh` there is better.

## First-time setup

```bash
open -a Hoarder     # or: hoarder &
```

1. **Grant Accessibility permission** when macOS prompts at launch
   (System Settings → Privacy & Security → Accessibility) — required for
   the synthesized `⌘v` keystroke. Until granted, items go to the
   clipboard but the paste itself won't fire, and the popup shows a
   banner that opens the right Settings pane.
2. Press **`⌃⇧v`** to open the popup.
3. Copy some text, hit `⌃⇧v` again, arrow-down to it, **`⏎`** — you are
   back in your app with it on the clipboard; **`⌘v`** pastes it.

A tray icon appears in the menubar: left-click toggles the popup,
right-click offers *Quit Hoarder*. Settings lives inside the popup via
**`⌃,`**.

To start automatically on login: open Settings → Startup → "Launch at
login".

## File locations

Everything lives under `~/.hoarder/`:

| File             | Contents                                          | Encrypted? |
| ---------------- | ------------------------------------------------- | ---------- |
| `config.json`    | UI prefs, hotkeys, sizes, toggles                 | No         |
| `items.json`     | Every clip, newest first; pinned ones flagged (history cap: 100 unpinned, max 1000) | Yes |
| `blobs/<id>.png` | Image bytes of image clips                        | Yes        |
| `secrets.json`   | Metadata for keychain-backed secrets              | Yes        |
| `.key`           | 32-byte XChaCha20-Poly1305 key, mode `0600`       | —          |
| `hoarder.lock`   | Single-instance lock (empty)                      | —          |
| `hoarder.sock`   | The command line's socket to the running Hoarder, mode `0600` | — |

Before 2.7.0 history and pins lived in `history.json` and
`permanent.json`; 2.7.0 converts them into `items.json` on its first
start and keeps the originals as `*.migrated`.

Actual secret **values** are in the macOS Keychain under service `Hoarder`
(one entry per saved secret, keyed by the secret's id).

## Documentation

- [User Guide](docs/USER_GUIDE.md) — every keybind, setting, and flow
- [Developer Guide](docs/DEVELOPER.md) — architecture, modules, and gotchas
- [Changelog](CHANGELOG.md) — release notes

## Memory footprint

Hoarder is meant to sit in the menubar for weeks, so it is built to stay
small:

- History is bounded two ways: `history_size` items (default 100, max
  1000) × `max_entry_bytes` per item (default 1 MiB; Settings → Capture →
  *Max item size*). Oversized copies are skipped, not truncated.
- Copying something already in history moves it to the top instead of
  adding a duplicate.
- Entry text is reference-counted, so the UI's filtering and rendering
  never copy clipboard contents; the pollers that keep the popup fresh
  check a change counter rather than cloning state on a timer.
- A lock file under `~/.hoarder/` ensures only one instance runs.

## Status

**v1.2.0** — macOS verified; Linux / Windows code paths exist but aren't
tested. See [CHANGELOG](CHANGELOG.md) for known limitations.

## License

MIT — see Cargo.toml.
