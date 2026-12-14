# tatami — working notes for coding agents

tatami is a tiling window manager: an AeroSpace-like daemon (`tatamid`)
and a thin CLI (`tatami`), in Rust. On macOS it organises windows over
the public Accessibility API (no SIP changes); on Linux it **is** the
X11 window manager (substructure redirect, in dwm's place), not an
organiser on top of one. One core serves both. The user's standing requirement is
**speed and lightness**: std over frameworks, parse once at load, no
dependency for a small need. This file is the rules that are easy to get
wrong; the design is in `docs/` and the plan that started it.

## The loop

```sh
cargo fmt --all --check && cargo clippy --workspace --all-targets --features tatami-core/fake   # silent
cargo test --workspace --features tatami-core/fake                                            # all green
scripts/check-other-os.sh                                                                      # the other OS still compiles
scripts/install.sh --upgrade                                                                   # install, sign, restart the daemon (Linux: swap the WM in place)
```

- Never fix clippy with `#[allow]`; restructure.
- One core, two backends (macOS, X11): `scripts/check-other-os.sh` lints
  the target this machine is not. It is a type-check, so a change to
  shared code or to the other backend still needs `cargo test` and a
  short session on that OS before it is merged.
- Quit Rectangle (and any other WM) before manual tests; two managers fight
  over every frame.
- `tatamid` must be signed with the same identity across builds
  (`scripts/install.sh` does it with `klugutils-codesign` when that
  identity exists, else `tatami-codesign`; `SIGN_IDENTITY` overrides) or
  macOS forgets the Accessibility grant. Changing identity costs one
  Accessibility re-grant.
- macOS (1.10.0): `tatamid` is `Tatami.app`'s executable and
  `~/.local/bin/{tatamid,tatami}` are links into it. The agent must name
  the app's `Contents/MacOS/tatamid`, never the link (`service.rs`
  `program_of`): macOS keeps the grant under the bundle id, so a stale
  row can be reset (grant-once.md design 7). The installer stages,
  signs and verifies the app, renames it into place (`.Tatami.app.prev`
  kept; `--rollback`), and reloads the agent when it ran another program.
- Install with `scripts/install.sh`, never by copying binaries: it keeps
  the hash sidecars that decide whether the daemon needs a restart, and
  it restarts it cleanly (`tatami quit` saves and un-parks first).
- The launchd agent restarts a crash only (`KeepAlive SuccessfulExit =
  false`); keep every deliberate stop an exit 0 (`quit`, a taken socket)
  or launchd respawns it every ten seconds. `enable`/`disable` never
  bootout; `uninstall` does.
- `crates/tatami-config/config.toml` is the user's starter config and is
  tested to parse to `Config::default()`: a new option goes there, with
  its default and a comment, in the same commit.

## Linux (X11)

```sh
scripts/smoke-x11.sh          # headless: Xvfb + tatamid + st, driven by the CLI, xdotool and the probe
scripts/smoke-x11.sh --keep   # same, then left running to poke at
scripts/soak-x11.py 120       # random commands, keys and window deaths for 2 min; a failure prints its seed
scripts/nested-x11.sh         # a session in a Xephyr window, to try by hand
scripts/install-x11-test.sh   # install.sh against a scratch window manager on its own Xvfb
scripts/migrate-test.sh       # --migrate has ended: the installer's refusals in a scratch HOME (no build); both OSes
```

- The installer never stops or kills a Linux tatamid: it is the X
  session, and every window goes with it. A running one is swapped in
  place (it must be from 1.6.0 on); anything else installs, prints the
  way to switch and exits 75. Scripts run with GNU tools there: `sha256_of` (Arch
  has no `shasum`), `sed_inplace`, `stat -c` against `stat -f`.
- Linux's `/proc/self/exe` says `<path> (deleted)` once an install
  replaces the file; the daemon's own path is `own_exe`, never a bare
  `current_exe`.
- A minimum the platform enforces itself (X11's size hints) is declared
  through `Platform::min_size`, not learned through `stubborn`: learned,
  it costs one refused write and a relayout before the neighbour is
  right.
- On X11 `mouse_down` is the leader drag being under way; nothing else
  moves a tile the core did not ask to move.
- Scratch tests on a shared Linux box: a free display (never `:0`), the
  scratch `XDG_RUNTIME_DIR` exported so no CLI reaches the real socket,
  and only processes started from the scratch bin dir.

- `tatami-platform` is empty off macOS and `tatami-x11` is empty off
  Linux (`#![cfg(target_os = …)]`, target-specific dependencies);
  `tatamid/src/os/` is the only place the daemon picks one. A change to
  a macOS-only file cannot be compiled here: say so, and have it built
  on a Mac before it is trusted.
- `tatami-x11` is `#![forbid(unsafe_code)]`. Handlers queue
  `PlatformEvent`s and `deliver` hands them over after the window table's
  borrow ends; never call the sink with `st` borrowed.
- The connection buffers events while it waits for a reply, so the main
  loop pumps before every sleep, not only when the socket is readable.
- X has no tap: a key we receive is a key we grabbed, and the reactor's
  `Pass` cannot be honoured. Which keys are grabbed is `KeyScope`,
  recomputed in `finish()`; a new thing that takes the keyboard must be
  added to `sync_key_scope`.
- Hiding is unmapping. The backend recognises the core's parking spot
  (`parking::is_parked`) in `set_window_frame` and answers with it from
  `window_frame`; every `UnmapNotify` we cause is counted, any other
  means the client withdrew the window.
- The role strings the backend reports (`AXWindow`, `AXStandardWindow`)
  and `resizable = false` for dialogs are how the core's `classify`
  learns "ordinary window" and "float this"; don't add an X-specific
  branch to core for it.
- A hot swap is an `exec` on X11 (one display, one window manager); the
  macOS rule below is about macOS.
- A lost X connection is `exit(1)` at once, with nothing saved on the
  way out: the last `state.json` and `x11-commands` are what the next
  session restores from. Only `shutdown` (quit, a signal) leaves the
  `clean-quit` mark that turns the relaunch off. `launch` gets a window
  class; `launch.rs` maps it to last session's command lines.
- A test client must make a round trip before it exits (the probe
  does): a server may drop what was written just before a hang-up.

## Crates and the dependency direction

`keymap` depends on nothing; `protocol ← config` (and `keymap ← config`);
`protocol ← state`; `core` depends on protocol, keymap, config and state;
`platform ← core`; everything `← tatamid`; `tatami` (CLI) depends on
`protocol` and `config`.

- **protocol**: `Action` is the single vocabulary for keybindings and the
  CLI. Add commands there first; the parser is the contract. Names follow
  AeroSpace so configs port.
- **core** is pure: no macOS types, tested against `fake::FakePlatform`
  (`--features fake`). The `Platform` trait in `core/src/platform.rs` is
  the only door to the OS. Coordinates are AX coordinates (top-left
  origin); the platform crate flips AppKit frames once at its boundary.
- **platform** is where `unsafe` lives, as thin wrappers with a one-line
  `// SAFETY:` each; the only exceptions are three libc calls for uids in
  `tatamid/src/ipc.rs` and `tatami/src/service.rs`. Everything in platform
  runs on the main thread's run loop, except the key tap.
- **The keyboard is never ours to hold.** An active event tap delays
  every keystroke on the Mac until its callback returns, and the main
  thread can block for seconds (each AX call to a hung app waits out
  `AX_TIMEOUT_SECS`). So the tap has its own thread (`event_tap.rs`);
  its callback only hands the key to the main thread and waits at most
  `KEY_BUDGET` (50 ms), then the key passes, and the following keys pass
  without waiting until the main thread answers again. Nothing may be
  added to the tap thread that can wait: no AX, no AppKit, no lock the
  main thread holds while it works, no file or socket. A missed binding
  is the price; a held key is not allowed.
- **keymap** is generic over the action type and has no OS deps. It
  holds both keycode tables (`keycode/mac.rs`, `keycode/evdev.rs`),
  always compiled; a backend picks its own through `Platform::keyname`.
- **x11** is the Linux `Platform` (see above); `core/src/sheet.rs` is the
  sheet's text layout, shared by both backends.

## Rules learned from real behaviour

- AX frame writes return success even when the app ignores them. Always
  read back. Every write is position→size→position (`PosSizePos`): Chrome
  clamps a grow written size-first from the old position, and the three
  writes cost less than one visible retry. Verify at 40/90/250 ms, then
  one late look at 800 ms (`LATE_VERIFY`) before anything is called a
  minimum: slow apps (Teams, Zoom) apply the position first and the size
  late. The "same size" check compares with the frame from before the
  write (`FrameTx::before`), never the live frame. Only the refused
  dimension becomes a minimum; a position-only miss never does. Every
  write, stubborn or not, gets a transaction. Rows water-fill (the others
  shrink to their own minimums) and overlap only when the minimums alone
  don't fit (1.5.0). Don't add special cases per app.
- `AXWindows` only lists windows on the current Space. We assume one
  Space per monitor.
- Keys are **physical**: the tap gives a keycode and a shift flag, so
  `alt+shift+1` is its own chord and `"+"` means shift+`=`. plyterm's
  "punctuation ignores shift" rule does not apply here.
- The event-tap callback must stay fast and must not call AX: queue and
  return. A slow callback gets the tap disabled by macOS (we re-enable,
  but the key is lost).
- A consuming tap needs Accessibility trust; install it only after
  `AXIsProcessTrusted()` and reinstall on `TrustChanged(true)`.
- Our own `raise` echoes: activating an app for one window makes macOS
  report the app's previous key window as focused first. When that one
  is parked on a hidden workspace, taking the event as the user's wish
  switches workspaces behind their back (`last_raise`, `RAISE_ECHO_FOR`
  in `on_window_focused`). Don't widen what a focus event may do without
  that guard.
- macOS cannot be trusted about focus: `NSWorkspace` keeps a stale
  pid -1 record for an app that re-exec'd itself (plyterm) and never
  lists the live pid; the system-wide `AXFocusedApplication` fails; the
  window server's front window can be a floating utility window (Google
  Drive), or for ~350 ms after an activation the window a fullscreen
  Space is sliding over (so an activation asks the app first). Apps are
  therefore enumerated from `CGWindowListCopyWindowInfo` owners too,
  per-app `AXApplicationActivated` is observed, and before
  any chord or command runs `follow_mouse()` makes the pointer's monitor
  the focused one. Don't "fix" focus by trusting one source again.
- The terminate notification is not delivered for every quit either (a
  quit and relaunch of the same bundle, a re-exec). `sweep_dead_apps`
  asks the kernel (`app_alive`, `kill(pid, 0)`) on every rescan and app
  launch. A ghost tile is worse than a missed window, but a `NoWindow`
  answer (AX -25212) to a frame write or a raise of ours is not proof:
  around a screen lock every live window's element is invalid, and
  forgetting on that left real windows unmanaged behind a workspace.
  Only a destroy event, a dead pid, a close the user asked for, or the
  window server no longer listing the window (`live_windows`, checked
  on every rescan; Chromium and Electron skip the destroy notification)
  forgets a window. A list with none of our windows in it is ignored.
  The reverse also happens: a window shown without a create event, or
  missed by a scan from a fullscreen Space (`AXWindows` is per Space),
  is found only by `pick_up_missed` reading that same list. Lock and
  unlock also report screen changes with no screens, then the same
  screens; `on_screens_changed` does nothing for either.
- An app's word on where a window is (the write's success, the frame
  read back, move events) is not the last word: `sweep_misplaced`
  checks the window server's frame on every rescan and lays out again
  a workspace whose window is in view while hidden or parked while
  shown. Don't drop it for "the verify already read the frame back".
- A window in native fullscreen is saved as a tile, and a restore that
  moves things (profile, desk; `restore_inner(.., out = true)`) or a
  change of desk asks it out of fullscreen and holds its slot
  (`Spec::held`, `Managed::unfull`). A start or hot swap must never
  take a window out of fullscreen (`out = false`).
- A new standard window is always a tile; a rule floats one, or the
  window's own word that it is a dialog (`Shape::dialog_like`: `AXModal`,
  or size not settable *and* the zoom button disabled or absent while
  the close button answers). An app still launching says its size is
  not settable and errors on frame writes, and taking either alone as
  "cannot be tiled" left windows floating for good with the keys dead
  to them; silence from AX is therefore never evidence, and a window
  floated on its word is asked again for `SHAPE_RECHECK_FOR` and tiled
  the moment it says otherwise. Errors are retried on a slow clock
  (`ERROR_RETRY`) with the window a tile throughout; a minimum the
  window resized to, or one refused by a window managed 30 s or more,
  is kept for its life; a young window that did not move at all is held
  `STUBBORN_FOR` and asked once more. A window that stops well short of
  its slot has a maximum, learned separately; nothing is re-asked on a
  clock.
- Hidden workspaces park windows with exactly 1pt still on their own
  monitor (`parking.rs`); the corner is chosen so nothing peeks onto a
  neighbour. On quit/SIGTERM everything is un-parked. After a `kill -9`
  the next start un-parks strays.

## Daemon shape (`crates/tatamid`)

- One `RefCell<Daemon>`; every reactor call goes through `step()`, which
  borrows once, handles `Outcome`s, re-arms the single timer, and only
  then does the things that need the `Rc` (reload, exit, tap install).
  The one exception is the key tap: it borrows directly for `on_key`
  (synchronous swallow decision) and passes the key through if the
  daemon is busy, then queues a `drain` through the run loop.
- Platform callbacks only queue and poke; the socket, signal and watcher
  threads only send on the channel and call the waker.
- Persistence: `Outcome::Dirty` → save 1 s after the last change (the
  clock restarts on every change), plus a 5 s periodic save skipped when
  the bytes are unchanged, plus on exit.
  Nothing expensive on this path.
- **Hot swap, macOS (1.6.1).** launchd starts the new daemon, never the
  old daemon, the CLI or an installer: TCC checks Accessibility against
  the responsible process, so a tatamid spawned from a terminal is
  judged as that terminal and the user's tatamid tick never applies
  (2026-11-24: an orphan tatamid outside launchd after a hot swap run
  from a Plyterm shell; the user had re-ticked it many times). The old
  daemon writes the manifest (`written_at`, fresh for 30 s), releases
  the socket and has `launchctl kickstart -k gui/<uid>/com.vgupta.tatami`
  run; launchd's daemon takes the fresh manifest from the fixed path
  (`take_fresh`) and writes `ok`. Never an `exec` over the running
  process either: macOS never shows a menu bar item to a process that
  exec'd itself. No loaded agent means no hot swap.
- **Hot swap, X11.** An `exec` (one display, one window manager); after
  an install `/proc/self/exe` ends in ` (deleted)`, which is stripped.
- **Both.** Never start the new daemon without the `--version` preflight
  (`tatamid …` plus a `handoff N` line). The manifest is JSON, fields
  added with `#[serde(default)]`, `HANDOFF_FORMAT` bumped only for a
  shape an old reader must refuse. The old daemon is frozen
  (`handing_over`) until the new one's `ok` (then exit, nothing
  un-parked) or its failure (then rebind and resume). The installer asks the daemon (`tatami
  hot-swap`) and falls back to the cold restart on `unknown command` or
  `failed`. By hand: `kill -USR1 <exact pid>`, never `pkill -USR1 -x
  tatamid` (SIGUSR1 kills a pre-hot-swap tatamid).

## Protocol

- Frames are `u32 LE length + JSON`. `PROTOCOL_VERSION` bumps on any
  shape change to `Request`/`Response`/`IpcEvent`; a mismatch is an error
  the CLI prints, never an auto-restart (killing the WM is worse than a
  stale CLI).
- State file `state.json` is version 1; add fields with
  `#[serde(default)]`, never repurpose one.

## Tests

- Logic is tested as pure functions (tree, layout, workspace model,
  keymap dispatch, which-key clock, matcher, codec). A test for a fix must
  fail without the fix: sabotage once and watch it go red.
- The platform crate is verified with `cargo run -p tatami-platform
  --example probe -- <monitors|windows|move|events|keys|overlay>`.

## Commits and docs

- Every user-visible change gets a `CHANGELOG.md` `[Unreleased]` entry in
  the same commit, in the existing voice: what was wrong, what changed,
  why.
- After any binding change: `README.md` (keys table), `docs/USER_GUIDE.md`
  (Keys table and the recipes), the preset's header comments and
  `scripts/install.sh`'s next-steps text are hand-written and go stale.
  Grep for the chord and check every claim against `tatami keymap`.
  The which-key sheet and `tatami keymap` are generated and need nothing.
- `docs/ARCHITECTURE.md` describes mechanisms, not history; update it
  when a mechanism changes (focus rules, frame transactions, parking,
  restore), not for every fix.

- One focused commit per change after the loop passes. Subject:
  `scope: lowercase summary` (`core:`, `platform:`, `keys:`, `daemon:`,
  `cli:`, `docs:`). Body says why.
- Releases are semver from 1.0.0: patch for fixes, minor for features,
  major when a config or a saved layout changes meaning. A release is
  one commit `release: X.Y.Z` that bumps `[workspace.package] version`
  in `Cargo.toml` and turns the `[Unreleased]` changelog section into
  `## [X.Y.Z] - date` (leaving an empty `[Unreleased]` above it), tagged
  `vX.Y.Z` and pushed with `git push --follow-tags`. The commit hash is
  stamped into the binaries by `tatami-protocol/build.rs`; nothing to
  edit for a build.
- Comments explain why, at the density of the surrounding code.
