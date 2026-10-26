# Changelog

All notable changes to Ermine are documented here. Format adapted from
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); Ermine follows
[semantic versioning](https://semver.org/spec/v2.0.0.html). Every change ships as a version
bump: patch for fixes, minor for new commands, bindings, settings or SSO mechanisms, major for
config or protocol breaks. Pre-1.0, breaking changes may land in minors and say so here.

## [Unreleased]

## [0.2.0] — 2026-10-26

Tabs. Each tab is its own Chromium browser in a native child view; switching shows one and
hides the rest, so it is instant and keeps page state. Also deterministic test driving from
the command line.

### Upgrading

`ERMINE_BUNDLE=. ./scripts/install.sh --upgrade` from the tarball, or `git checkout v0.2.0 &&
./scripts/install.sh --upgrade` from source. Quit Ermine first. Nothing else to do.

### Added

- **Tabs**, with qutebrowser's commands and bindings: `open -t`/`-b`/`-r`, `O`, `tab-next`/
  `tab-prev` (`J`/`K`, counts, wrapping), `tab-close` (`d`, `--prev`/`--next`/`--opposite`/
  `--force`, pinned tabs refuse unless forced, the last tab is kept), `undo` (`u`, with depth),
  `tab-focus` (`g0`/`g$`/`<Alt-N>`, `last` via `<Ctrl-Tab>`, negative indices), `tab-select`
  by index or title/URL substring, `tab-move` (`gm`/`gl`/`gr`, `+`/`-`/absolute), `tab-only`
  (`co`, `--prev`/`--next`/`--pinned close`), `tab-clone` (`gC`, `--bg`), `tab-pin`, `tab-mute`
  (`<Alt-m>`). The tab bar lists tabs with index, pinned/muted markers and a loading indicator,
  highlights the current one and selects on click; the statusbar shows `[n/N]`. Switching
  tabs drops back to normal mode (`tabs.mode_on_change = normal`). Window-level commands
  (`tab-give`, `tab-take`, `open -w`, `undo --window`) report that windows are not here yet.
- **Commands on the command line**, as in qutebrowser: `ermine [URL] ':open -t x' ':tab-prev'`
  runs each `:command` once the first tab exists. With the new `:later <ms> <command>` this
  drives a whole session from a script, which is how the tab work is tested on both platforms.
- Startup log lines (`RUST_LOG=ermine=info`): time to the first chrome frame and to each tab.

### Fixed

- **Cmd-Q is handled by the shell on macOS** before the mode manager sees it. Cocoa's menu key
  equivalent was unreliable with Chromium's view as first responder: the page sometimes
  consumed the event and nothing quit.
- **Closing a tab no longer tries to close the window.** For a parented view CEF answers
  `close_browser` by asking the top-level window to close, which is wrong for a tab. The macOS
  shell now takes over the close and removes Chromium's view itself; X11 lets CEF destroy its
  own child window. Closing tabs never touch a view that is on its way out.
- **Clean exit.** The shell is dropped before CEF shuts down; dropping it during thread-local
  destruction panicked inside winit's destructors after the quit fix in 0.1.0.

## [0.1.0] — 2026-10-26

First tagged build: the architecture spike plus the ported qutebrowser core, under the
project's name (the working title was "qute"). Usable for browsing with qutebrowser's
bindings in a single tab; not yet a daily driver.

### Upgrading

First install. From a release tarball: `ERMINE_BUNDLE=. ./scripts/install.sh`. From source:
`./scripts/install.sh` (builds the release bundle first). Configuration lives in `~/.ermine/`
(`ERMINE_DIR` relocates it); nothing is read from it yet.

### Added

- **Chromium in a native window.** CEF 156 renders pages in a child view inside a winit
  window; the tab bar, status bar and command line are drawn with egui on wgpu in the same
  window. CEF is pumped from the winit loop (external message pump), so an idle browser uses
  no CPU. macOS ships as `Ermine.app` with the five CEF helper apps; Linux as a flat bundle
  with `libcef.so` next to the binary (X11; Wayland through XWayland).
- **qutebrowser's modal input, ported with its tests** (`crates/ermine-core`): key syntax
  (`<Ctrl-x>`, Qt-compatible key codes), binding trie with counts, key mappings and the
  partial-match timeout, modes with qutebrowser's enter/leave rules, shell-style splitting,
  the command parser with aliases, `;;` chains and `{url}` variables, all 172 commands with
  their argument specs, and all 295 default bindings. 74 tests, most translated from
  qutebrowser's own suites.
- **Commands that work today:** `open` (with search and `-s`), `home`, `back`, `forward`,
  `reload`, `stop`, `scroll*`, `zoom*`, `yank`, `search` with `search-next`/`search-prev`,
  `jseval`, `mode-enter`/`mode-leave`, `cmd-set-text`, `command-accept`, `cmd-repeat-last`,
  `repeat`, `run-with-count`, `message-*`, `fullscreen`, `navigate`, `print`, `devtools`,
  `view-source`, `quit`. Everything else parses and reports "not implemented yet".
- **Request hooks for corporate SSO**, verified against a local test server: header
  injection on navigations, HTTP Basic/Negotiate challenges routed to the app, client
  certificate selection from the Keychain, certificate error override. Credentials come from
  environment variables until prompts exist (`ERMINE_TEST_AUTH`, `ERMINE_TEST_CLIENT_CERT`,
  `ERMINE_TEST_IGNORE_CERT_ERRORS`); `ERMINE_AUTH_SERVER_ALLOWLIST` sets Chromium's Kerberos
  allowlist.
- **CLI:** `ermine [URL]`, `--version`, `--help`; `RUST_LOG=ermine=debug` traces keys, modes
  and commands.
- **Install and release tooling** in the plyterm/kludge style: `scripts/install.sh`
  (`/Applications/Ermine.app` plus `~/.local/bin/ermine` on macOS, signed with a stable
  self-signed identity so privacy grants survive upgrades; `~/.local/lib/ermine` plus a
  symlink and a desktop entry on Linux), `scripts/release.sh` (per-platform tarball with
  SHA-256, `--upload` to the GitHub release), `docs/RELEASING.md`.

### Fixed

- **Quitting never finished.** Cmd-Q, the close button and `:quit` asked CEF to close the
  browser; CEF answered by asking the parent window to close, winit reported that as another
  close request, and nothing ever released the browser view, so the window stayed on screen
  with no way out short of `kill`. A close request that arrives while quitting now drops the
  window, which releases CEF's view and completes the shutdown; a 3 s deadline exits
  regardless if CEF never reports the browser closed.

### Known limitations

- One tab per window; `tab-*` commands and `undo` are not implemented.
- No `config.toml`, `:set`, `:bind`, completion, hints, history, sessions or downloads yet.
- Auth prompts are environment-driven; no UI for passwords or certificate choice.
- Linux needs X11 (CEF cannot parent into a Wayland surface yet).
