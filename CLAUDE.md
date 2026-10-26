# Ermine

Rust re-implementation of qutebrowser on CEF (Chromium); working title was "qute". Plan and rationale:
`~/.claude/plans/this-is-a-passion-sunny-flame.md` (milestones M0..M6, SSO design, research notes).

## Build and run

```sh
cargo xtask bundle            # macOS: bundle/Ermine.app with CEF helpers; Linux: bundle/ermine + libcef.so + resources
./bundle/Ermine.app/Contents/MacOS/ermine https://example.com        # macOS
./bundle/ermine https://example.com                                  # Linux (X11; Wayland runs through XWayland)
RUST_LOG=ermine=debug ...        # key parser / mode / command tracing; ermine=trace for raw key events
cargo test -p ermine-core        # ported qutebrowser tests (keys, parser, split, commands, modes)
```

Binaries must run from the bundle (CEF framework/resources live next to them). First build downloads
CEF (~200 MB) and compiles its C++ wrapper with CMake + Ninja (`brew install ninja`; Arch: `pacman -S
cmake ninja`). `cargo build -p ermine-app` alone is fine for compile checks.

Linux headless testing: `Xvfb :99`, a window manager (`openbox`), and software rendering
`WGPU_BACKEND=gl LIBGL_ALWAYS_SOFTWARE=1` (Vulkan/wgpu cannot present on Xvfb). Drive keys with
`xdotool`, screenshot with `import -window root` (ImageMagick). The Arch box `megabox` (SSH alias) has
all of this installed; sync with `tar | ssh megabox tar x` (no rsync there).

## Layout

- `crates/ermine-core` — engine-agnostic brain, no I/O. Ports of qutebrowser modules with their tests:
  `keys` (KeyInfo/KeySequence, `<Ctrl-x>` syntax, Qt-compatible key codes), `keyparser` (binding
  trie, counts, key mappings, partial timeout), `modeman` (modes, enter/leave rules, forward
  unbound keys), `split` (shlex fork), `command` (arg specs, argparse-style parsing, aliases, `;;`,
  `{url}` variables), `commands` (all 172 qutebrowser commands, generated from its docs),
  `defaults` (295 default bindings, generated), `runner` (command line -> invocations).
- `crates/ermine-app/src/main.rs` — CEF bootstrap, winit loop, `UserEvent` channel.
- `crates/ermine-app/src/shell.rs` — the shell: thread-local `Shell` driven by a thin winit `App`
  handler; CEF pump scheduling; key routing into `ModeManager`; command execution (`execute`);
  CEF client/request handlers; `platform` glue (NSView on macOS, X11 via x11rb on Linux);
  `glib_pump` (Linux).
- `crates/ermine-app/src/keymap.rs` — CEF/winit key events -> core `KeyEvent`; CEF -> egui events.
- `crates/ermine-app/src/ui.rs` — egui/wgpu chrome: tab bar, status bar (mode, message, url,
  keystring), command line.
- `crates/ermine-app/src/mac.rs` — `NSApplication` subclass conforming to CEF's `CefAppProtocol`.
- `crates/ermine-app/src/bin/ermine_helper.rs` — macOS CEF helper process entry.
- `crates/xtask` — `cargo xtask bundle [--release]` (macOS app bundle / Linux flat bundle).
- `scripts/install.sh`, `scripts/release.sh`, `docs/RELEASING.md` — install and release flow,
  same shape as plyterm and kludge (see below).
- `tools/testserver` — local HTTP/TLS server for header injection, Basic auth, client certs.

## Conventions (shared with plyterm and kludge)

- Private repo `dhishumb/ermine`. Users install from GitHub releases with `gh release download`
  (anonymous curl 404s) or build from source; `./scripts/install.sh` is the one entry point:
  macOS `/Applications/Ermine.app` + `~/.local/bin/ermine` launcher, signed with the
  self-signed `ermine-codesign` identity for TCC persistence; Linux `~/.local/lib/ermine` +
  symlink + desktop entry. `--upgrade` leaves `~/.ermine/` alone.
- Home directory is `~/.ermine/` (`ERMINE_DIR`), not XDG: config.toml, Chromium profile under
  `cache/`, sessions, logs. Matches `~/.ply` and `~/.kludge`.
- Every change ships as a version bump: patch fix, minor feature, major break.
  `[workspace.package].version` is the single source of truth (`ermine --version` must match;
  `scripts/release.sh` refuses otherwise). Each user-visible change gets a `CHANGELOG.md`
  `[Unreleased]` entry in the same commit, in the existing voice (what was wrong, what changed,
  why). Releases follow `docs/RELEASING.md` exactly: `release: vX.Y.Z — summary` commit,
  annotated tag, `gh release create` with the CHANGELOG section as notes, `release.sh --upload`
  per platform (macOS here, Linux on `megabox`).
- Commit subjects: `scope: lowercase summary` (`core:`, `shell:`, `ui:`, `linux:`, `mac:`,
  `auth:`, `docs:`, `release:`); the body says why. Commit and push only when asked.
- License is GPL-3.0-or-later (ermine-core ports qutebrowser's GPL code), unlike the MIT
  siblings; do not relicense.
- CI (`.github/workflows/ci.yml`) checks ermine-core only; the app needs CEF and a display.

## Hard-won rules

- Keys are routed synchronously inside CEF's `on_pre_key_event` (main thread): the `Shell` is a
  `thread_local` so callbacks can run the mode manager and execute commands immediately. Never
  round-trip a mode change through the event queue; fast key sequences get a stale mode. CEF's pump
  (`do_message_loop_work`) must therefore run with no `Shell` borrow held (`pump()` in shell.rs).
- Command-line input: on macOS the winit view is first responder in command mode, so keys arrive
  via winit; bound keys (`<Return>` = command-accept, `<Escape>` = mode-leave) are filtered before
  egui sees them. On Linux/X11 the web view keeps X focus (X delivers keys to the focused window's
  descendant under the pointer anyway); keys arrive via CEF and are forwarded to egui. A consumed
  key-down yields no CHAR event on Linux, so `keymap::cef_to_egui` synthesizes the text itself.
- CEF reports Cmd and Ctrl separately; use `Platform::Other` for the core so qutebrowser's Qt-era
  macOS Ctrl/Meta swap is not applied.
- Linux: libcef's X11 event watcher is a GSource on GLib's default main context. With an external
  message pump nobody iterates it (cefclient relies on GTK's loop), so no mouse/keyboard events reach
  Chromium. `glib_pump` iterates the context after every pump and a poller thread watches the
  context's fds to wake the loop. The poller must re-poll after a timeout, not wait for a new fd-set
  generation (that only comes with pumps, which stop when CEF is idle).
- Linux: force `RuntimeStyle::ALLOY` (parity with macOS); CEF's `set_focus(1)` is a no-op when it
  thinks it already has focus, so `platform::focus_child` sets X focus on Chromium's innermost window.
- egui: force `raw_input.focused = true`; otherwise egui drops the text edit's focus whenever winit
  reports the window unfocused (always the case on X11 while the web view holds focus).
- Do not feed egui-winit's `repaint` response for `WindowEvent::RedrawRequested` back into
  `request_redraw`; it loops at 60 Hz. Do not request a redraw on every CEF work event either.
- `TexturesDelta` must be drained (`set.drain()`, `free.drain()`) on every path, including early
  returns, or epaint panics on drop.
- egui 0.37 has no default features: enable `default_fonts` or no text renders.
- wgpu 30: `Instance::new(InstanceDescriptor::new_without_display_handle())`,
  `surface.get_current_texture()` returns `CurrentSurfaceTexture` (enum, not Result),
  `queue.present(frame)`.
- macOS: a CEF browser parented into our NSView is always Alloy runtime style (verified).
- Install `ErmineApplication` (mac.rs) before winit creates `NSApp`; winit 0.30 swizzles
  `sendEvent:` on whatever class is shared, so both cooperate.
- Quitting a parented browser: `close_browser` -> `do_close` (return 0) -> CEF asks the *parent*
  window to close (`performClose:` on macOS) -> winit only reports `CloseRequested`. The shell
  must drop `gfx` and the `Window` itself when a close request arrives while `quitting`; only
  then is CEF's view released and `on_before_close` fires. A 3 s `quit_deadline` exits anyway.
- `open -a Ermine` resolves through Launch Services and may pick `bundle/Ermine.app` from the
  source tree instead of `/Applications` (same bundle id); the installer runs `lsregister -f`,
  but for tests launch the executable by path.
- New windows may open on a secondary display; `screencapture -x a.png b.png c.png` captures all.
- `get_auth_credentials` never fires unless `--disable-chrome-login-prompt` is passed; CEF 156
  otherwise shows Chromium's own "Sign in" dialog, even in Alloy style.
- `on_before_resource_load` only runs for requests that got a `ResourceRequestHandler`; we hand
  one out for navigations only (`is_navigation != 0`), so subresources stay on the fast path.
- `on_select_client_certificate` fires with an empty list when no Keychain identity matches the
  server's issuers; Chromium does not require the identity's CA to be trusted.
- Request hooks verified with `tools/testserver` (header injection, Basic auth round trip,
  client cert from a temporary keychain). Env knobs: `ERMINE_TEST_AUTH`, `ERMINE_TEST_CLIENT_CERT`,
  `ERMINE_TEST_IGNORE_CERT_ERRORS`, `ERMINE_AUTH_SERVER_ALLOWLIST`.

## Testing by driving the real app

macOS: `osascript -e 'tell application "System Events" to keystroke "o"'` after making the process
frontmost (`set frontmost of (first process whose unix id is PID) to true`). Pace keystrokes (sleep
0.5 between a binding and the following text) and avoid long strings with shifted characters; System
Events drops them. Linux: `xdotool key colon; xdotool type --delay 30 "open ..."; xdotool key Return`.
