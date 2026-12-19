# Ermine

A keyboard-driven browser in the spirit of qutebrowser, written in Rust on Chromium (CEF).
qutebrowser's keys, modes, commands and settings, plus:

- **Panes**: a tab holds several pages side by side, tiled like dwm; panes move between tabs.
- **Scripting** in Python, Node and Rust over a JSON-RPC socket, with qutebrowser's
  userscripts unchanged.
- **Corporate sign-in that works**: Kerberos/NTLM, client certificates, proxies and PAC,
  Entra ID device sign-in on macOS, sign-ins that survive restarts.

Status: 3.9.1, interfaces frozen as of 1.0.0 (`docs/INTERFACES.md`). Runs on macOS (Apple
silicon) and Linux (X11; Wayland through XWayland; a Secret Service such as GNOME Keyring
keeps its keys, and the ⌘ chords are Ctrl+Alt there). `CHANGELOG.md` lists what changed in
each release.

## Features

- All of qutebrowser's commands, default bindings and settings, with its tests ported.
- Hints that reach into web components, dialogs, popovers and dropdowns (`f`, `;p`, `gI`).
- Lynx-style link keys beside them: Shift+Down/Up highlight the next or previous link,
  Shift+Right follows it, Shift+Left goes back.
- Tabs with tiled panes: zoom, promote, break out, move and merge; one window (or several, `window.single = false`) and private tabs.
- Bookmarks with folders, quickmarks, history with completion, sessions with panes.
- Caret mode, marks, macros, the which-key sheet and a searchable list of every binding.
- `:spawn`, qutebrowser userscripts, greasemonkey scripts, user stylesheets.
- Ad blocking (EasyList and host lists), downloads with a progress bar.
- Your editor for text fields and the config (`$VISUAL`/`$EDITOR`; a terminal editor in
  Ghostty on macOS, in a Ply tab or another terminal on Linux).
- `ermine://` pages: start page, help, bookmarks, tabs, history, settings, log.
- `config.toml` with per-site overrides, `:set` saved to `autoconfig.toml`,
  `ermine --check-config`.

## Build and install

```sh
git clone https://github.com/dhishumb/ermine.git && cd ermine
git checkout v3.9.1
./scripts/install.sh          # builds the release bundle, installs it
ermine --version              # -> ermine 3.9.1
```

Prerequisites (Rust, CMake, Ninja; libraries on Linux), upgrading, signing on macOS and
uninstalling are in [docs/INSTALL.md](docs/INSTALL.md). On macOS, from the release tarball instead (the repository is private, so it needs
`gh auth login`; Linux builds from source as above):

```sh
VERSION=3.9.1
TRIPLE=aarch64-apple-darwin
gh release download v${VERSION} --repo dhishumb/ermine -p "*${TRIPLE}.tar.gz*"
tar xzf ermine-${VERSION}-${TRIPLE}.tar.gz && cd ermine-${VERSION}-${TRIPLE}
ERMINE_BUNDLE=. ./scripts/install.sh
```

To upgrade, run the same script with `--upgrade` (from a tarball, `ERMINE_BUNDLE=.
./scripts/install.sh --upgrade`). Ermine can stay open: the installer saves its windows,
restarts it on the new version and reopens them, tabs and panes included.

`:jump` (`<Space>o`), `:pr` (`<Space>p`) and `:term` (`<Space>T`) come with the bundle
([extras/README.md](extras/README.md)).

Coming from 0.x: run `ermine --check-config`; it lists every name 1.0.0 removed that your
config still uses, with what to write instead.

## First steps

```
:help                 the help index; ermine://help/cheatsheet has the keys by task
o  O                  open a URL or search, here or in a new tab
j k  gg G  H L        scroll, top and bottom, back and forward
f  F  ;p              follow a link, in a new tab, in a new pane
J K  d u              next and previous tab, close and undo
⌘d  ⌘hjkl  ⌘w         new pane, move between panes, close a pane (Linux: Ctrl+Alt)
/  n N                find on the page
i  Esc                type into the page, back to normal mode
m  M  gM  gb          quickmark, bookmark, bookmark into a folder, open a bookmark
<Space>?              every binding, searchable
```

## Documentation

[docs/README.md](docs/README.md) indexes everything: the [cheat sheet](docs/CHEATSHEET.md),
the [user guide](docs/GUIDE.md), [configuration](docs/CONFIG.md),
[coming from qutebrowser](docs/QUTEBROWSER.md), [troubleshooting](docs/TROUBLESHOOTING.md),
the generated references for commands, settings and keys, [SSO](docs/SSO.md) and
[RPC](docs/RPC.md). In the browser, `:help` shows the same pages.

## Layout

- `crates/ermine-core`: engine-agnostic core (keys, modes, commands, config), no I/O.
- `crates/ermine-app`: the browser: CEF bootstrap, winit loop, egui chrome, commands.
- `crates/ermine-rpc`, `crates/ermine-cli`: the RPC protocol and client, `ermine-cli`.
- `sdks/python`, `sdks/node`, `examples/`: SDKs and example scripts.
- `crates/xtask`: `cargo xtask bundle [--release]`; `scripts/`: install and release.

`CLAUDE.md` has the architecture and the hard-won rules; `docs/RELEASING.md` the release
steps.

## License

GPL-3.0-or-later. `ermine-core` is a port of qutebrowser modules and their tests, and the
command table and default bindings come from qutebrowser's documentation and
configuration; qutebrowser is GPL-3.0, so this repository is too.
