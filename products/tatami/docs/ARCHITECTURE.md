# tatami architecture

How the code is organised, what each crate owns, and why the
non-obvious choices were made. `CLAUDE.md` has the rules; this is the map.

## Process model

```
┌─ tatamid: one per user (launchd agent com.vgupta.tatami) ─────────┐
│ main thread: NSApp run loop, Accessory policy (no Dock icon)      │
│   Rc<RefCell<Daemon>> → Reactor<MacPlatform>: all WM state        │
│   ▲ AX observers, NSWorkspace notes, event tap, menu, CF timer    │
│   ▲ CF source "waker" ◄─ mpsc<MainMsg> ◄─┬─ tatami-ipc, -conn     │
│                                          ├─ tatami-signals        │
│                                          └─ config watcher        │
└──────────────────────────────▲────────────────────────────────────┘
                               │ Unix socket: u32 LE length + JSON
               tatami <argv…>  ·  tatami subscribe <topics>
```

All state lives on the main thread. The other threads own nothing:
each sends a `MainMsg` (`Ipc`, `ReloadConfig`, `Shutdown`, `HotSwap`)
and calls the waker, which signals the CF source and wakes the run
loop. AppKit and AX stay on the thread they demand, with no lock
anywhere.

Nothing the user needs waits on the main thread. On macOS the key tap
waits for it 50 ms at most (`event_tap.rs`); on X11 the watchdog lets
go of the keyboard and the pointer when a pass of the loop runs past a
second (below). A stop signal is the signal thread's to finish
(`signals.rs`): the main thread gets 2 s to take it up and 10 s to
have exited, else the signal thread exits 0 itself, and a second stop
signal exits at once; what is lost is the last save and the un-park,
which the next start makes good. The commands the main thread runs and
waits for (`tatamid --version` before a hot swap, `tatami service
enable`) are killed after 5 s (`child.rs`).

### Lifecycle under launchd

`tatami service` (`tatami/src/service.rs`) owns the agent plist. It runs
the daemon at login and `KeepAlive` is `SuccessfulExit = false`: a crash
is restarted, a `quit` (exit 0) is not, so quitting means quit until
`tatami service start` or the next login. `enable`/`disable` write or
remove the plist without touching a running daemon (bootstrapping only
when nothing runs), which is what the menu's "Start at login" calls
through the `tatami` next to `tatamid`; the daemon reports the plist's
presence back to the reactor (`set_start_at_login`) for the checkmark.
A second daemon that finds the socket taken exits 0 for the same reason:
a failing exit would have launchd respawn it every ten seconds.

### Daemon upgrade (hot swap)

The daemon hands over to the `tatamid` on disk (`tatamid/src/main.rs`
`hot_swap`, manifest in `handoff.rs`, launchd in `launchd.rs`): the
layout crosses in a manifest; no window moves and hidden workspaces
stay parked. Three triggers share the path: `SIGUSR1` (no socket
needed), the `hot-swap` command (`tatami hot-swap`, `alt+s u`, the
menu; it answers first and swaps on the next run-loop pass so the reply
gets out), and the installer, which uses the command and falls back to
a cold restart.

On macOS the new daemon is always launchd's. macOS charges a process's
Accessibility to its responsible process, which a child inherits and
keeps after it is reparented to launchd: a tatamid spawned by the
installer, the CLI, or a daemon that a terminal started is that
terminal's, the grant ticked for tatamid does not apply, and
`launchctl print` calls the agent "not running" beside it (1.4.0 to
1.5.0 left the user's Mac that way). One launchd starts is its own
responsible process, signed as `com.vgupta.tatami`, and keeps the
grant. Nor is it an `exec` over the running process: macOS never shows
a menu bar item to a process that exec'd itself (verified with a
two-line AppKit program). On Linux it is an `exec` (one display, one
window manager; see Linux below).

1. Preflight: `<own_exe> --version` must print `tatamid …` and a
   `handoff <format>` line this build hands off to. A truncated file or
   a build from before hot swap is refused before anything is touched.
   macOS: the launchd agent must be loaded (`launchctl print`), or the
   swap is refused and the daemon keeps serving.
2. `state.json` is written, and the manifest (`handoff` next to the
   socket, mode 0600, whole-file rename): format, version, the `enable`
   flag, the layout as a `SavedState` (so a disabled `restore` does not
   lose it) and the time it was written.
3. From here the old daemon is frozen (`handing_over`): `step` returns
   at once, the key tap passes every key through, requests are answered
   "a hot swap is in progress".
   - macOS: the socket file is unlinked (`IpcServer::release`) so the
     new daemon binds its own, and a watcher thread runs `launchctl
     kickstart -k gui/<uid>/com.vgupta.tatami` (in its own process
     group, since launchd cleans up a stopped job's) and polls
     `swap-status`. When launchd ran the old daemon, `-k` stops it with
     SIGTERM, which a daemon handing over answers with a bare
     `exit(0)`: no save, no un-park. When it did not (an orphan), the
     old one waits for the new one's word.
   - Linux: the same path is exec'd with `--adopt <manifest>` and the
     listening socket as its standard input.
4. The new daemon takes the manifest: named by `--adopt` (Linux, or a
   swap from a build before 1.6.1), or, started by launchd with its
   fixed arguments, from the fixed path, only when written within 30 s
   (`handoff::take_fresh`; an older one is left from a swap that failed
   and is removed and ignored). It runs the ordinary start-up with the
   manifest's layout in place of `state.json` (the restore matcher finds
   every window by pid and window id; `new_with(.., launch = false)`
   relaunches nothing and `forget_pending` drops any placeholder at once,
   the manifest being seconds old), creates its own AX observers, event
   tap and menu bar item, and writes `ok <version>` to `swap-status`.
5. On `ok` an old daemon still running exits with `process::exit(0)`:
   no save, no un-park, no socket removal, since all of it is the new
   daemon's now (and exit 0 keeps launchd from restarting the job). On
   `failed` or fifteen seconds of silence, the manifest is removed,
   `swap-status` says why, the old daemon binds the socket again (or
   exits, when the new one came up late and holds it) and resumes with
   a rescan and relayout.

The installer never starts tatamid itself on macOS (only with
`TATAMI_NO_SERVICE=1`): a cold restart is `tatami quit` and `launchctl
kickstart`, a daemon from before 1.6.1 (which would spawn its successor)
gets that instead of a swap, and a tatamid running beside a loaded
agent that launchd calls "not running" is moved under launchd even
when the binary is unchanged.

The pid changes, so a `kill -USR1` needs a fresh `pgrep`; the socket
path and the state files do not.

`tatami` is a thin client: argv goes to the daemon as one `Request`,
untouched, and is parsed by the same `Action` parser the keymap uses,
so every command is bindable. Only `help`, `--version`, `socket-path`,
`keymap(s)`, `service` and `doctor` run locally. `subscribe` keeps the
connection open and prints one JSON line per event.

## Crates

```
tatami-protocol            tatami-keymap               no internal deps
tatami-state  (protocol)   tatami-config (protocol, keymap)
tatami-core   (protocol, keymap, config, state)
tatami-platform (core, protocol)
tatamid (all of the above)    tatami (protocol, config)
```

- **protocol**: geometry, `Action` (the one command vocabulary, in
  AeroSpace's names), `Request`/`Response`/`IpcEvent`, the frame codec,
  the socket path, and `private` (dirs 0700, files 0600, `tighten` on
  daemon start; `docs/security.md`). Add a command here first. Never
  touches macOS.
- **keymap**: chords, the keycode table, `Keymap<A>`, `KeyState`, the
  `WhichKey` clock. Generic over the action type and dependency-free,
  so every rule is tested with string actions and a fake clock.
- **config**: `config.toml` and the presets (`keymaps/tatami.toml` is
  embedded); builds `Keymap<Action>` once. A bad binding is a warning
  and is skipped; a TOML error keeps the config already loaded. The
  template (`config.toml` in the crate) names every key the parser
  accepts, tested against the structs' serde fields and `[keys]`'s
  match arms; tatamid and the installer keep it, under a header, as
  `config.example.toml` beside the user's file, which is never
  rewritten for it.
- **state**: the `state.json` schema, atomic save/load, profile and
  desk paths and the window matcher. Knows files, not trees.
- **core**: tree, layout, workspace model, parking, the `Platform`
  trait and the `Reactor`. Pure: no macOS types, tested against
  `fake::FakePlatform` (`--features fake`). Never depends on platform.
- **platform**: `MacPlatform`. All framework FFI and nearly all
  `unsafe`, one `// SAFETY:` per block. The rest of the `unsafe` is
  libc: `geteuid`/`getpeereid` in `tatamid/src/ipc.rs`, `getuid` in
  `tatami/src/service.rs`.
- **tatamid**: wiring: run loop, `step()`, autosave, IPC, signals,
  config watcher, profiles and desks, the log's trim
  (`logtrim`: an hour; warnings, errors and the desk's session, desk, layout and restore lines a day). **tatami**: the CLI, `service`,
  `doctor`.

## The reactor

`Reactor<P: Platform>` (`core/src/reactor.rs`, with `commands.rs` and
`restore.rs`) owns the platform and every piece of WM state. Time comes
in through every entry point as `now`; nothing inside reads the clock
to decide, so tests are deterministic. Entry points:

- `on_platform_event`: apps, windows, screens, trust, and `Command`
  (a menu pick, run like a CLI request).
- `on_key` + `drain` (below); `handle_request` (parse argv,
  `follow_mouse()`, run one `Action`).
- `on_timer` / `next_due`: which-key clock, frame verifies, restore
  deadlines, the 3 s window-server scan for unannounced apps, drag
  settle, flash expiry; `next_due` is the earliest.
- `reload_config`, `snapshot` / `restore`, `shutdown`, `set_enabled`.

Each returns `Outcome`s: `Dirty` (persist, debounced), `Broadcast`
(an `IpcEvent` for subscribers), `Exec` (`exec-and-forget`, run via
`/bin/sh -c`; from a key, with `TATAMI_LAUNCH_PID` set to the started
program's own pid, which Ply takes for a person's launch), `Exit`,
`ReloadConfig`. Overlay, status text, menu and
the `ModeChanged` event are applied once per call in `finish()`.

The daemon's `step()` is the door: one `try_borrow_mut` of the
`RefCell<Daemon>` (a re-entry is skipped with a warning), the closure,
the outcomes, any platform events queued meanwhile, autosave, then the
single timer re-armed from `next_due`. Tap install (once trusted),
reload and shutdown need the `Rc`, so they run after the borrow drops.
Platform callbacks push onto a `VecDeque` and step only if the daemon
is free; otherwise the running step picks the event up. Keys:

```
CGEventTap callback (main thread: return fast, never call AX)
  └─ sink: try_borrow_mut → Reactor::on_key → KeyState::on_input
       ├─ queue actions, note overlay change → Swallow | Pass
       └─ MainLoop::perform(step(drain))       next pass of the loop
drain: follow_mouse() → run_one(action) each → finish()
```

`on_key` is the one call outside `step`; if the daemon is busy the key
passes to the app rather than vanish. `KeyState` applies `mode`,
`normal` and `help` itself; they are filtered out of the queue.

## Windows, the tree and layout

**Adoption** (`classify`). Role must be `AXWindow`. Rules come from
`Config::rules_in_effect()`, the user's `[[rules]]` then the built-ins
(float System Settings, Calculator, Archive Utility, Installer, Digital
Color Meter); the first match wins, so a user rule replaces the
built-in. `ignore` drops the window. Subrole must be `AXStandardWindow`
(or `AXDialog` if a rule matched). Then `adopt` asks the window
server's list (`live_windows`, read once a step, `live_cache`) for the
window's layer: one listed above the normal layer (an app's own
notification calling itself a standard window, a palette, a window kept
on top) is not managed at all (`left_alone`, said once); one not listed
yet is managed (silence is no evidence). X11 lists nothing, so this
never fires there. Native fullscreen is left alone
until it exits (`check_native_fullscreen` reads `AXFullScreen` from the
window's own element: on its own Space it is missing from the app's
`AXWindows`; asked on any frame event that covers a whole monitor,
before the in-flight check, and on every rescan for such tiles; focus
on it is recorded, a direction leads back to its workspace's
`ws_target`, and `workspace` naming the visible workspace raises that
target, which brings the desktop Space back. Focused last on its
workspace, it is that workspace's `native`, and `focus_ws` raises it
in place of the tiles, so switching back brings its Space back;
focusing anything else of the workspace clears it.
`move-node-to-workspace` takes it out of fullscreen
(`Platform::set_fullscreen`) with its workspace already the target, and
`check_native_fullscreen` tiles it there once it is back. A snapshot
saves it as a tile appended to its workspace's root. A restore that
moves things (`restore_inner` with `out`: a profile, a desk) matches it
like any window, marks the spec `held` for it (no other window takes
the slot, no deadline prunes it), gives it the spec's workspace and
asks it out with `leave_fullscreen`; so does a change of desk for
every fullscreen window, before the monitors are synced. The ask is
repeated by `sweep_native_fullscreen` while `Managed::unfull` has tries
left (`LEAVE_FULLSCREEN_TRIES`; an unanswered try, behind a lock, is
not counted), and back on the desktop the window takes the held slot
through `try_restore_slot`. Past the last try, or when the window
goes, `drop_held` prunes the slot. A start matches it too but only
takes the workspace: nothing leaves fullscreen for a restart); a float
rule floats, and so does a window no rule
names whose `Shape` says dialog (`AXModal`, or size not settable with
the zoom button disabled or absent while the close button answers; an
unanswering app proves nothing); the rest tile, after the focused leaf
(at start-up, left to right). On a platform whose
`Platform::fullscreen_gives_way` is true (X11), a new tile that takes
the focus on a workspace with a window in Tatami's fullscreen takes
that window out of it first (`fullscreen_gives_way` in `adopt`), so
both are tiled: X stacks the fullscreen window over the workspace and
the newcomer would have the keyboard unseen. Dialogs (floating) and
windows on other workspaces leave it alone; macOS keeps its fullscreen.
The X11 backend ignores a `_NET_WM_STATE` request that asks for the
state the window already has (a launcher's redundant remove moves no
focus), and never sets the keyboard focus on a window whose
`WM_HINTS` input is false (read at manage and on every change). A window floated on its own word carries
`shape_until` and `recheck_shapes` (every rescan, for
`SHAPE_RECHECK_FOR`) tiles it as soon as `Platform::window_shape` says
otherwise. A rule's `workspace` targets the workspace of that name,
wherever it lives (`model.find`); for a window that just appeared
(`adopt(.., fresh = true)`) with no such workspace, `rule_ws_make` makes
it on the window's monitor, kept, while a window a scan finds (a start,
a hot swap) goes where it opened. The window is attached there with no
switch and no focus of ours (a float carried to the workspace's monitor,
`carry_float`); only the platform's own focus event for it shows its
workspace, as for any parked window.

**One window each** (`[workspaces] one_window_each`, `one_each_now`):
`laptop` is in force while the only monitor reports `builtin`
(`MonitorInfo::builtin`: macOS `CGDisplayIsBuiltin`, X11 an output named
`eDP*`, `LVDS*`, `DSI*`), `always` always. `one_each_on` caches it at
start, on screen changes and reloads. In force, `adopt` gives a fresh
tiled window with no rule workspace a new workspace named after its app
(`app_workspace`, `app_ws_base`: `chrome`, `chrome-2`), not kept, and
shows it; floats and minimized windows are left out. `forget_window`
then calls `leave_emptied`: a shown, non-kept workspace left with
nothing switches its monitor to `back_and_forth` (else the first other
with windows) and is collected. Turning on spreads (`spread_one_each`:
each non-kept workspace keeps the focused tile, the others go to
workspaces of their own) at a start whose `SavedState::one_window_each`
was false (a 1.12 layout has none) and on a screen change that turns it
on (instead of the numbered `spread_monitor`); already on, a fold's
tiles spread the same way and `restore_desk(.., spread = true)` spreads
after the desk's layout. Nothing merges when it turns off. The start
check keeps windows put together on purpose: only new windows, the
transition and `spread-workspaces` move anything.

**Tree** (`core/src/tree.rs`). One `SlotMap` arena for all workspace
roots, so moving a window between workspaces is a re-link. Containers
carry a `Layout` (tiles, accordion or master, H or V), children with
`f32` weights, an `mru` child (which accordion child is raised, where
`move` descends) and, for a master container, an optional `ratio`
(the master's share once resized; `None` is the configured default).
In a master container the first child is the master and the rest are
the stack, a row across the layout's axis: `step` says which siblings
lie in a direction (the master faces the whole stack, a stack child
faces the master, and the stack is ordered the other way), and
`neighbor`, `move_leaf`, `join_with` and `resize` go through it, so
moving a stack window toward the master swaps the two (dwm's zoom) and
a resize across the split moves the split instead of trading weights.
Leaves are `Window(id)` or `Pending(spec)`, a restore
placeholder that takes space but emits no placement. `normalize`
drops empty containers (never the root), flattens single-child ones,
splices a child with its parent's layout into the parent while keeping
shares, and lets the root adopt an only container child so its id stays
stable. A `sticky` container (fresh `split`) is exempt until its second
child arrives.

**Layout** (`layout::compute(tree, root, &Params, &mut out)`). One
pass into the caller's reused vector. `Params` holds the visible area,
gaps, focused leaf, accordion padding, the default master ratio,
`min: MinOf` and `max: MaxOf` (each window's known minimum and maximum
size). A master container
splits its length by the ratio (the master never below its minimum, the
stack keeping its own when both fit, and a side that cannot use its
share, by its maximum, giving the rest to the other) and tiles the stack across the
split like any row; if the master's and the stack's minimums exceed the
length, each keeps its minimum, master at the leading edge and stack at
the trailing one, and the side on the focus path is raised. Tiles share
their length by weight, water-filling: a child that would fall below its
floor is clamped there and the rest share what is left, until stable;
then a child whose share would pass its cap (its maximum) is held at it
the same way; whole points, floors rounded up, caps down, the last
unclamped child absorbing the rounding (the last child when every one
is held: its span is larger than its window). A child's floor is its minimum, and for a child the user grew
(weight above the row's mean) also its weighted share, so a resize is
never capped by a neighbour's minimum. If the floors alone exceed the
space, each child takes the larger of its floor and its share and they
overlap evenly, first at the left edge, last at the right, so nothing
leaves the monitor. Minimums and maximums never touch weights. The
reactor asks each window for its span cut to what it takes
(`Window::fit`: no larger than its maximum, no smaller than its
minimum, top-left corner kept), so a window smaller than its span sits
in the span's corner and the write lands as asked. Accordions offset by `accordion_padding`, stack by `z`.

**Liveness.** The workspace's terminate notification misses a quit and
relaunch of the same bundle and a re-exec, and the rescans only add,
so `sweep_dead_apps` (every `APP_SCAN_EVERY`, and first thing in
`on_app_launched`) asks the kernel about every tracked pid
(`Platform::app_alive`, `kill(pid, 0)`; AppKit is not asked, it keeps a
stale record for a re-exec'd app) and runs the terminate path for the
dead. A `PlatformError::NoWindow` (AX -25212, the element is invalid)
from a close the user asked for queues the window in `gone`, forgotten
in `finish` after the pass that found it. The same answer to a frame
write or a raise of ours is an error like any other, retried on
`ERROR_RETRY` with the window kept: around a screen lock every live
window's element is invalid for a moment, and a window forgotten then
stayed on screen unmanaged. `sweep_vanished_windows` (same cadence)
asks the window server for every window id it has, on any Space
(`Platform::live_windows`, `CGWindowListCopyWindowInfo` with
`kCGWindowListOptionAll`) and forgets a managed window that is not
there: Chromium, and so every Electron app, closes windows without the
destroy notification. A list with none of our windows is not believed.
The same list says whether each window is on screen
(`kCGWindowIsOnscreen`; a parked window is). `sweep_hidden_windows`
takes a window off screen on `HIDDEN_AFTER` (2) rescans in a row for
hidden (its app hid it, or put it away without closing it) and treats
it as minimized (`Window::away`, `set_away`: out of the tree, back after
the focused leaf when it is on screen again or gets focus). It is
believed only on a monitor where another of our windows, not one
covering the whole monitor, is on screen: behind a fullscreen Space or
a lock every window is off screen. `pick_up_missed` reads the same
list the other way: a normal-layer window on screen that we do not
manage, owned by an observed app and seen on two sweeps in a row, has
its app asked for its windows (`app_windows`), since nothing else
would look again for a window whose create event never came or that a
scan from a fullscreen Space could not see. What the app does not turn
into a window of ours (`passed_over`) is not asked about again while
it exists. `sweep_misplaced` reads the list a third way, for its
frames (`kCGWindowBounds`, the one account of a window's place that is
not its app's): a window on screen that is in view with its workspace
hidden, or parked with its workspace showing, and has no frame
transaction or drag pending, gets that frame as its `frame` and its
workspace laid out again. So does a tile on show whose frame is off its
`slot` (the rect the last layout gave it) by more than `MATCH_EPS`, per
`satisfied`: an app that resizes its own window does not always send an
event. A slot is asked again only while fewer than `SLOT_TRIES` (2)
transactions in a row ended with the window elsewhere; a new slot or a
landing resets the count, so a window that ignores writes is not
written every three seconds for ever. A profile restore rescans every app before it matches.
A window coming back from hidden or minimized during a restore takes
its slot (`try_restore_slot` in `set_away`).

**Frame transactions** (`request_frame`, `verify_frames`). A request
within 1 pt of the current or pending frame is skipped. Every write is
`SetOrder::PosSizePos`, read back at 40, 90 and 250 ms and rewritten on
a mismatch; a second answer whose size is unchanged from the frame
before that write (`FrameTx::before`, not the live `frame` a move echo
has already changed) at the right position stops early. Before giving
up, one more read at `LATE_VERIFY` (800 ms after the first write): a
slow app resizes long after it moves. On giving up, only a refused
dimension teaches anything (the other stays free to change); a window
whose size landed and position did not learns nothing. Larger than
asked is a minimum (`Learned`): proven, and kept for the window's life,
when the window changed size on the write (`FrameTx::origin`, the frame
before the first write), when it has been managed `STUBBORN_FOR` (30 s)
already, or when the same refusal comes back after a hold; otherwise (a
young window that did not move at all, as an app still launching drops
writes) it is held for `STUBBORN_FOR`, then `expire_stubborn` drops it,
clears `expected` and lays the workspace out again, so the size is
asked for once more. Smaller than asked is a stop short (`Ceiling`):
a maximum when the window resized on the write and stopped more than
`SNAP_AT_MOST` (64 pt) short, or when it stops at the same size for a
different size asked; otherwise (a terminal rounding to its cells, or a
window that did not move) only that size asked is not asked again. A
new minimum or maximum lays the workspace out again. Nothing learned is
forgotten on a clock: a window seen at a size its limits rule out (a
drag, its app resizing it) forgets them (`relax`), and `reassert`
drops held minimums but keeps proven ones. `satisfied` compares per
dimension: a refused one may sit at its minimum, at its maximum when
asked for more, or where it stopped short of this very size; the other
must be the asked one. A window with anything learned has its writes
verified once, with no rewrite (a write into or out of parking gets
the full retries). A platform
that knows a window's minimum before any write, and enforces it itself
(`Platform::min_size`: X11's `WM_NORMAL_HINTS`, which the window
manager applies), gives it once at adopt as `Window::declared_min`: the
layout plans with the larger of it and a learned one from the first
write, it never expires, and the window's writes are verified once.
macOS declares none. A frame
event matching `expected` is our own echo. A write that returns an AX
*error* means the app is busy: the transaction retries on
`ERROR_RETRY` (0.5, 2, 5 s) and past the last try leaves the window
where it is, learning nothing about its size, and marks it `relay`:
its next frame or focus event, or the next sweep, lays its workspace
out again. The window is a tile throughout: `classify` floats by rule
or by the window's own word, never on a write that failed.

**Drags** (`on_window_frame`, `settle_drag`). A frame change that is
not our echo and comes with no transaction pending is settled
`DRAG_SETTLE` after its last event. A tile dropped on another monitor
moves there; one whose centre is over a sibling swaps with it only if
a mouse button was held during one of its moves
(`Platform::mouse_down`, `NSEvent.pressedMouseButtons`); anything else
is its app's own doing and the workspace is laid out again.

**Commands** (`reactor/commands.rs`):

- `move dir`: swap with a sibling leaf; enter a sibling container at
  its near end; at the parent's edge hop out beside the nearest
  ancestor along that axis; at the root edge wrap the root; past that,
  go to the monitor in that direction, focus following.
- `join-with dir`: the nearest ancestor-or-self with a sibling in `dir`
  pairs with it in a new container of the opposite orientation.
- `flip` (`alt+e`): in a row, `join-with` the neighbour (right, else
  left; down, else up); on a pair, turn it. A pair turned back along
  its row's axis gets twice the row's average weight before it merges,
  so two flips are a round trip.
- `split`: wrap the leaf in a sticky container so the next window nests;
  splitting along the parent's own axis is refused.
- `resize`: the nearest ancestor-or-self whose parent tiles along the
  axis with siblings grows by the pixel delta converted to weight; the
  siblings pay evenly; nobody drops below 10% of the parent.

Our `fullscreen` keeps the leaf and fills the visible area inside the
outer gaps. An app's own full screen (Ply's: a borderless window the
monitor's full frame on the desktop's Space, `AXFullScreen` false) is
`Managed::app_full`, set by `app_fullscreen` from a frame event or
`sweep_misplaced` when a visible tile's frame covers a monitor, its
slot is elsewhere (a slot of ours can be a whole monitor with no menu
bar and no gaps), no button is held, and the window says it is not in
native fullscreen. The monitor must be the one its workspace is on (a
tile macOS shoves onto another monitor at a dock is not its app's full
screen), and a frame equal to an in-flight write's `before` is that
write's stale echo, not a full screen. `app_full_calm` records whether
it was taken up in calm (no session hold, no reassert pending). It
keeps its leaf and slot; `relayout` writes it
nothing while it is on the whole monitor (only back from parking does
it get the monitor's frame again), so the other tiles keep their
slots. A frame off the monitor clears it and lays the workspace out at
once. X11 never sets it: a placed tile's frame changes only by our
writes or the leader drag, and `live_windows` is empty there. A tile dragged by hand is left alone until 200 ms after its
last move event (`settle_drag`): dropped on another monitor it moves to
that monitor's visible workspace; over a sibling tile the two swap;
otherwise it snaps back. Hand resizes snap back too. A floating window
dropped on another monitor joins the workspace showing there, where it
stands; anywhere else it is left alone.

## Focus

macOS cannot be trusted about focus. `NSWorkspace` keeps a stale pid -1
record for an app that re-exec'd itself (plyterm's hot swap) and lists
the live pid nowhere; the system-wide `AXFocusedApplication` can fail;
the window server's front window can be a floating utility window
(Google Drive). So:

- `running_apps` adds every owner of a layer-0 on-screen window from
  `CGWindowListCopyWindowInfo`, with the window server's pid.
- Each app's `AXApplicationActivated` is observed. An activation asks
  the activated app for its focused window first
  (`app_focused_window`): while a fullscreen Space slides in (about a
  third of a second) the window server's front window is still the one
  left behind. An activation the reactor cannot pin to a known window
  rescans for new apps and makes the pointer's monitor the focused one.
- `focused_window()` falls back: AX focused app, the app whose own
  `AXFrontmost` is set, the window server's front window, then
  `frontmostApplication` / `menuBarOwningApplication`.
- `follow_mouse()` runs before every chord batch and CLI request: the
  monitor under the pointer becomes the focused monitor, and if the
  focused window is elsewhere, that monitor's last-focused (or first)
  window takes over without a raise. The sheet opens there too.
- `default_focus()` gives direction keys a start when nothing is focused.

A `WindowFocused` for an unknown handle waits in `pending_focus` until
adoption; echoes of our own accordion raises (`raise_echo`) are
dropped; focus reaching a parked window (Cmd-Tab, Dock) switches to its
workspace.

## Workspaces and monitors

`WorkspaceModel` tracks names, placement, visibility and which
workspaces are *kept*; the reactor owns the `Workspace` structs and acts
on the returned `Switch` (hide, show, focus monitor). A name is unique
across the desk in both models (`find(name)` is global), so nothing
ever merges: a workspace moves between monitors whole.

- `PerMonitor` (default): a workspace lives on one monitor; switching to
  it shows it there and focuses that monitor (the CLI's `workspace`
  brings the pointer along). A fresh start makes one workspace per
  monitor; more are made by hand (`workspace-new`, `create`), named
  (`rename`), and deleted when empty (`workspace_delete` refuses one
  with windows, a restore's slot or a monitor's only workspace).
  A shown workspace that loses its last window (closed:
  `forget_window`; moved away: `move_node`; minimised or put away by
  its app: `set_away`, which also hands the focus on, `hand_focus_on`)
  gives way in `leave_emptied` (`ws_vacant`: windows out of sight do
  not count, and still hold the workspace against `gc` for their
  return): its monitor shows the move's target when on the
  same monitor, else `back_and_forth`, else the first with windows, and
  `gc` drops it. It stays when kept, `persistent`, the workspace of a
  rule or an `app_workspaces` entry (`protected_names`, also honoured
  by `gc`), holding a placeholder, alone on its monitor, or with
  nothing to show instead; and nothing gives way while the session is
  held, a restore runs or a reassert is pending, so a lock, a dock, a
  restore or a hot swap never flaps workspaces. Names are not reused
  or renumbered.
  `workspace next/prev` walk the monitor's workspaces only.
- `Shared` (AeroSpace): one pool. Switching to a workspace visible
  on another monitor focuses that monitor instead of stealing it; a
  hidden one comes to the focused monitor unless
  `monitor-force-assignment` pins it. `summon-workspace` is shared-only.

A workspace made or named by hand is kept (`Entry::kept`, saved as
`keep`): never garbage-collected, never split by a spread, never the
target of one, never filled by `own-workspace` unless it is empty and
called exactly the app's name (`own_workspace`), and its windows stay in
it through a restore that has no slot for them. Every connected monitor
shows a workspace; one that gives its own away gets a hidden one living
there, else the first free configured name, else the lowest free number
(`free_number`; `workspace-new` without a name takes it too and asks a
name on the sheet, a `Prompt` with `one_word`). Empty, hidden, unkept,
non-`persistent` workspaces are garbage-collected. `[workspaces] names`
is only what tatami calls the workspaces it makes on its own
(`auto_names`: the names, else `1`…`9`) and the order lists use (then
`cmp_names`: numbers by value, words alphabetically). A model change
needs a restart, and a state file from the other model is not restored.

**Parking** (`core/src/parking.rs`). macOS refuses fully off-screen
moves, so a hidden workspace's windows keep their size and overlap
their own monitor by 1×1 pt in a corner. `parking_corner` probes BR,
BL, TR, TL with a square as large as the monitor (at least 2000 pt) and
takes the first that touches no other display, else the least
overlapping. A floating window's frame is kept in `float_frame` and
restored, refitted, when shown. A parking write is done when the window
reads back parked anywhere (macOS clamps a window taller than its
screen); one still on screen is rewritten like any other, and after
three tries left with a warning, learning no minimum. `shutdown` and `enable off` un-park
everything. After a `kill -9`, the next start adopts each sliver
(`monitor_for_rect` falls back to the display it touches) and the first
layout pulls tiled strays back; a floating stray is not moved.

**Identity and hotplug.** A monitor is its UUID
(`CGDisplayCreateUUIDFromDisplayID`), made unique by `distinct_screens`
when identical panels share one (`#2`, `#3`… left to right, so the
suffix repeats on every connection); `MonitorId`s live only while it
is connected; order is left to right by `frame.x`. A screen change
is acted on `SCREENS_SETTLE` (2 s) after the last one, since a dock
reports its monitors one at a time. `on_screens_changed` reads one
snapshot and does nothing for an empty list (display sleep, a lock) or
one identical to the monitors it has (an unlock), then refreshes
matched monitors, gives new ones a workspace, moves a removed monitor's
workspaces, whole and hidden, to the monitor that arrived in the same
change at the same rank from the left (a dock swap, which then shows
what the removed one showed), else to the leftmost remaining one; the
focused window's workspace is shown if it arrived hidden. It recomputes
parking corners and forced
assignments, relays out everything, broadcasts `monitors` and marks
the state dirty. Re-attaching a display does not bring its old
workspaces back; a profile restore does.

**Lock, sleep and wake** (macOS). The platform reports
`PlatformEvent::Session`: the screen locked and unlocked
(`com.apple.screenIsLocked` / `…Unlocked`) and the screen saver
starting and stopping (`com.apple.screensaver.didstart` / `didstop`),
on the distributed center through `CFNotificationCenter` with
`DeliverImmediately`, so they arrive while Tatami, an accessory app, is
not active (a suspended delivery would hold them until it is; that this
is what lost unlocks in the field is inferred, not proven); the Mac and
its displays sleeping and waking, and the session switched out and in
(fast user switching), from NSWorkspace. The reactor
keeps one flag per source (`Away`); the first one set notes what each
monitor shows, the monitor set and the focused window (`BeforeAway`).
While a flag is set, and `SESSION_SETTLE` (5 s) after the last clears
(`settle_until`), the session is *held* (`session_held`): a
`ScreensChanged` only sets `screens_held` (and pushes the end to
`SCREENS_SETTLE` after it), so `one_each_now` cannot flip; and a focus
event on a parked window switches nothing and is not noted. Around an
unlock macOS reports the laptop's screen alone while a docked monitor
resyncs, and apps raise their own windows; either, taken at its word,
rearranged the desk. When it settles, `session_settled` reads the
screens once: a different uuid set goes through `apply_screens` (the
path `on_screens_changed` takes); the same set is refreshed if its
frames moved, then `put_back` switches each monitor back to its noted
workspace (laid out, the rest parked) and restores the focused window
without a switch, unless nothing needed switching back and the system's
focus is on a window in sight. A switch of ours while held (a command, a
follow rule) updates the note. Valves, so a missed notification cannot
hold for good: a key with actions ends the hold before it runs
(`drain`), and a sleep older than `LOCK_CHECK_AFTER` on the reactor's clock
(which stops while the Mac sleeps) is taken as over, and a lock that
old is checked on each app scan with `Platform::screen_locked` (`CGSessionCopyCurrentDictionary`'s
`CGSSessionScreenIsLocked`); an unlock or wake never preceded by a going
away settles all the same. Detection does not rest on the
notifications: every app scan (`APP_SCAN_EVERY`, 3 s) `session_poll`
asks `Platform::screen_locked` once, and a change from the last answer
that no event reported is taken as the event (`Locked` / `Unlocked`,
logged at WARN `session: the system says …`). X11 sends no session
events.

**Reassert** (`reassert`). After a session settles, after a change of
monitors (`apply_screens`) and after a desk restore, and once more
`REASSERT_AFTER` (3 s) later (apps move their own windows as the
session returns), every give-up is forgotten and the desk laid out
again: frames are read from `live_windows`, `app_full` holds are
dropped unless taken up in calm and still on their own monitor's whole
frame on a shown workspace, and `stubborn`, `missed`, `relay` and the
hide count are cleared. The INFO `layout: laid out again …` line says
how many holds were freed and kept.

**A window that will not hide.** A parking write that never lands
counts `hide_tries`; the first give-up is a WARN (`window will not
hide`), later ones debug, and the end of the episode is an INFO with
the count. At `HIDE_TRIES` (4) on a hidden workspace the window is
*shelved*: minimised (INFO), and un-minimised when its workspace is
shown (`relayout` → `unshelve`). A shelved window that says it is
minimised and stays on screen for `HIDDEN_AFTER` sweeps is asked to
hide again, and not minimised a second time.

**Rules** place a new window (`adopt` → `classify` → `rule_for`):
the user's `[[rules]]` first, then `[workspaces] app_workspaces` (each
entry an `app` rule for a workspace of its name, `app_workspace_rule`),
then the built-in float rules. `app` matches the app's name as a run of
whole words, or the bundle id (`app_matches`). The rule's workspace is
made when missing and kept; `follow` switches its monitor to it and
focuses the window. `tatami rule` (`tatami-config/src/rules.rs`) edits
the config text: spans from `toml::Spanned`, the result parsed by
`Config::parse` and refused if it adds a warning, written by temp file
and rename; `ctrl+p` in the overview sends `Outcome::Rule` and the
daemon does the same write, then reloads.

## Keys

plyterm's shape: the chord is the prefix. Outside a mode only chords
holding the leader (`general.leader`, Alt) are looked up; plain typing
takes a fast path that touches neither the map nor the allocator.

- **Direct chords** run at once. Unbound leader chords pass to the app.
- **Modes** (`alt+w` workspaces, `alt+m` move, `alt+r` resize,
  `alt+s` service): every key is ours until `normal`. A binding list
  ending in `normal` is one-shot; anything else is sticky. Bindings
  match with or without the leader still held. `[modes."*"]` is bound
  into every non-passthrough mode before the mode's own table, so
  Esc/Enter leave any mode and specific keys win. Esc leaves even if
  unbound. A mode lost to a reload drops back to normal.
- **Physical keys.** The tap gives a hardware keycode, mapped through a
  US-ANSI table (`keymap/src/keycode.rs`), and device-independent
  modifier bits. Shifted glyphs fold to base key + shift: `"?"` is
  `shift+/`, `"H"` is `shift+h`, and `alt+shift+1` is its own chord.
- **Which-key.** `Level::Top` or `Level::Mode`. The leader pressed
  alone arms the clock (`which_key_delay_ms`, 300 ms; 0 opens at once);
  a key resolves it; releasing the leader closes it unless pinned
  (`help`, `alt+/`). In a mode each key re-arms a closed sheet, so a
  fluent run never flashes it. The sheet is one line
  (`OverlayContent::line`, a `tatami_help::SheetLine`): the backend
  knows the width, so `sheet::compose` pages it there with klug-help's
  `one_line`, never cutting an entry. `Reactor::sheet_step` picks the
  page; the step keys (`tatami_help::line::step_keys`) are only ever
  chords the keymap leaves unbound, taken in `sheet_key` before the
  `KeyState` and only while the sheet is up (X11 grabs them only then,
  `sync_key_scope`), so no binding changes meaning.
- **Key help.** `tatami-help` builds the help (`klug_help::Help`) from
  the effective keymap: one source for the `alt+/` view (`help.rs`,
  `HelpNav`), the one-line sheet and `tatami keys --json/--tsv`. The
  overview's and the chooser's keys are tables there
  (`tables::OVERVIEW_TRIGGERS`, `CHOOSER_TRIGGERS`) that `overview_key`
  and `chooser_key` dispatch on and the lists print, so they cannot
  drift.
- **Swallowing.** Bound keys are swallowed; unbound keys in a mode are
  swallowed unless the mode is passthrough; a key-up whose key-down was
  swallowed is swallowed once. Losing trust resets to normal mode.
- **Failure is visible.** A failed key action logs and shows its error
  in the status item for 2.5 s: `[1] · no window to the left`.

## Persistence

`~/.local/state/tatami/state.json` (`$TATAMI_STATE_DIR`,
`$XDG_STATE_HOME`; `~/.klugutils/data/tatami/state/` once that folder
exists, klug-paths' `tatami_state_dir`), version 1: `version`, `saved_at`, `model`,
`focused_monitor` (uuid), and `monitors[]` each with `uuid`, `name`,
`frame`, `active` and `workspaces[]`; a workspace has `name`, `root`
(an untagged tree of `{layout, weight, children}` and `{weight,
window}`), `floating[] {window, frame}`, `focused` (DFS index) and
`keep` (made or named by hand; written only when true). A
`SavedWindow` is `bundle_id`, `app`, `title`, `subrole`, `pid`,
`cg_id`, `size`. Writes are atomic (temp file + rename); a newer version
is refused. `store::load`, the read of a file about to be used, moves an
unreadable one aside (`x.corrupt.json`, else `x.corrupt-N.json`, never
over an earlier one); `store::read` only parses, and is what listings
use. A file set aside (`is_set_aside`: `.corrupt` in its name) is never
listed, loaded as a layout or renamed again; desks set aside are pruned
by age with the rest.

Save triggers: `Outcome::Dirty` saves 1 s after the last change (the
clock restarts on every change); every 5 s a periodic save runs but skips if the serialized
bytes are unchanged (compared before `saved_at` is stamped); `quit`,
SIGTERM and SIGINT force a save after un-parking; a hot swap saves
before it execs. Automatic profiles (`tatamid/src/snapshots.rs`): one
more deadline in `after_step`, every `[profiles] auto_every_min`; when
due, the snapshot (no windows or no Accessibility: skipped) is compared
with the last one filed, `saved_at` left out, and only a changed layout
is written, as `profiles/auto/<YYYY-MM-DD-HHMM>.json` (UTC), then
`profiles/auto/` alone is pruned to `auto_keep`. The newest file is read
once at start so a restart does not file the same layout again. A name
the user gives cannot contain `/`, so `auto/<stem>` (accepted by
`profile_path`) never collides with one; `profile save auto/…` is
refused. Start-up with a saved layout runs the restore in place
of the first layout pass, so windows never see the interim tiling.

Desks (`tatami-state/src/desk.rs`): a desk is the set of connected
monitors, identified by FNV-1a over the sorted uuids, and
`desks/<id>.json` is that desk's layout, written by every state save.
`on_screens_changed` compares the id before and after `sync_screens`
and, when it differs, emits `Outcome::DeskChanged { from, saved, to,
spread }` with the snapshot taken *before* the vanished monitor's
workspaces were folded in; the daemon files it under `from`, and
restores `desks/<to>` if it exists through `restore_desk(saved,
spread)`, a restore session that launches nothing. It rescans every
app first (as a profile restore does), so windows the platform has not
announced yet are matched now, and a slot whose app is running keeps
its placeholder for `restore.timeout_s` (`Await::Running`); slots of
apps not running are dropped at once. One INFO line says the desk
change's decision (`desk change decided: …`), one the restore
(`desk restored: …`), one its end.

An empty workspace made or named by hand belongs to its desk. On a
change of desk `apply_screens` takes `desk_strays` before
`sync_screens` (kept, empty: no tile, float, placeholder or other
window; not in `protected_names`: `persistent`, rule targets,
`app_workspaces`) and, after the fold, `drop_strays` forgets those
still empty (a monitor showing one shows `back_and_forth`, else
another, else a new one: `WorkspaceModel::remove_shown`). The filed
snapshot was taken before, so they stay in `desks/<from>.json` and come
back with that desk's restore; a change with strays is filed even when
it would otherwise not be. `Reactor::new` given a `SavedState` of
another desk (`state.json` from before the change, no file for this
one) drops the same from it (`restore::drop_desk_strays`). A workspace
with windows travels as before. A same-desk change (a lock's empty then
same report, a rearrangement) takes no strays.

Fewer monitors (`[desks] fewer_monitors = "spread"`, the default):
`sync_screens` reports each monitor that took in a workspace with tiles
(`has_tiles`), and `spread_monitor` runs on each, saved desk or not,
before the relayout. On that monitor every unkept workspace keeps one
tile (its focused one, else the first) and the extras are detached and
attached one per free workspace of `auto_names` (`free_workspace`:
unkept, no tile, no placeholder, no float, no other window, and on this
monitor, names being global); when the extras outnumber the free names,
every such tile there is detached and regrouped one app per workspace
(`place_spread`), the rest sharing the visible workspace unless it is
kept (then back where they were). Kept workspaces are left whole. The focused window's workspace is switched to.
`spread` is set on the `DeskChanged` of a change with fewer monitors,
and `restore_inner(.., spread)` then gives windows that matched no spec
the same `place_spread` on their monitor instead of its visible
workspace. Same-count changes, arrivals, the empty-then-same lock
reports and `Reactor::new` (start, hot swap) never spread. `desk
spread` runs `spread_monitor` on the focused monitor. A window in native
fullscreen on a monitor that leaves is not a tile at the fold (it is
asked out first, and lands in its folded workspace when it comes out),
so it can still share one. At start the daemon prefers
the present desk's file over `state.json` when the two were saved on
different monitor sets. The menu lists the files (`set_desks`), the
present one checked; `desk restore <id>` applies any desk to the
monitors present through the same monitor mapping. A desk with no file
(not in `desks`) is also given `spread_unsaved_desk`: with
`new_window = "ask"` or `"own-workspace"` (`own_mode`), on a monitor not just spread whose
workspaces do not already hold one app each, every tiled window is detached and the apps (by bundle
id, in order of first appearance) are re-attached one per workspace
named after the app (`own_workspace`), the focused window's workspace
shown; `"tile"` keeps the fold.

`own_workspace` places a window under `own-workspace` once a restore's
slot has not taken it (`adopt` asks `try_restore_slot` first): an empty
workspace called the app's name (`app_ws_base`), wherever it is for a
new window and on its own monitor for one a scan finds; else the shown
workspace renamed (`rename_auto`, still unkept) when it is free and
unprotected; else a new unkept one, `base`, `base-2`, …. A fresh
window's workspace is made on `monitor_in_use` (the monitor under the
pointer, else `focused_monitor`: the monitor the chords act on), not
the one the app opened it on; a window a scan finds keeps its own
monitor. The workspace is shown. `[workspaces] names` names only
what a spread makes (`auto_names`).

`new_window = "ask"` (`reactor/chooser.rs`, the default) is
`own-workspace` plus two things. A fresh window of a program that
already has a managed window (`program_workspace`: same `app_key`, the
workspace of its window with the highest `focus_seq`, then
`adopt_seq`) tiles into that workspace instead, which is shown with the
window focused (`last_raise` set, so the activation's echo switches
nothing). A first window that `own_workspace` placed in a workspace it
made or renamed (`OWN_MADE`, `OWN_RENAMED`; not an empty one you made)
opens the chooser, unless `chooser_quiet`: not trusted, within
`ASK_AFTER_START` of the start, the session held, a restore running,
screens settling or a reassert due, or another sheet, prompt or mode
up. The chooser is the overview sheet (`overview` set, `chooser`
holding the program, its workspace and the deadline) with its own rows
(`OverviewItem::Keep`, `Workspace`, `NewOn`) on the monitor under the
pointer. It never pins the keyboard: `sync_key_scope` gives it the
leader's direct chords plus plain `↑ ↓ Tab ⇧Tab Enter Esc`, and
`chooser_key`, first in `on_key`, takes only those; any other key, or
ctrl, alt or cmd going down, closes it and goes on as if it were not there. `Enter` queues
`chooser_pick`, which `drain` runs (`chooser_run`: every window of the
program in its workspace moved in focus order, or the workspace carried
to the other monitor and the old monitor shown `back_and_forth`). It
closes after `CHOOSER_FOR` (6 s, restarted by its own keys only), when
another program's first window asks, or `CHOOSER_GRACE` (2 s) after the
program has no window left in its workspace; the same program's further
windows join that workspace and leave it as it is, and a window of it
arriving after its first went (a splash) is asked about in its place.

`new_window` defaults to `ask` after 2.1.0. `Config::parse` treats the
1.14.0 starter's line (`new_window = "tile"` with its original
comment, whitespace aside) as the default rather than a choice, and
adds a config warning saying so; any other value is kept.

A restore (start-up, or `profile restore`) is a session:

1. Map each saved monitor by uuid, else name, frame size, or main.
2. Detach every tiled window; rebuild each saved tree with `Pending`
   leaves, one spec per saved window, so the layout has its final shape
   before the windows exist.
   Before that, `tatami_state::named::migrate` puts a layout from
   before named workspaces right (each monitor had its own `1`…`9`): a
   name an earlier monitor used is renamed to the lowest number no saved
   workspace has (a word gets `-2`), an empty workspace neither kept,
   `persistent` nor shown is dropped, a name that cannot be one is
   spelled with `-`. Nothing on disk is rewritten. A saved workspace is
   found by name (`create_ws`) and, when it lives on another monitor now
   (a monitor that left took it along), relocated to the saved one
   (`model.relocate`); its `keep` is set.
3. Match live windows to specs globally best-first with
   `tatami_state::score`: bundle id (or app name) must match; +8 same
   pid and window id, +3 exact title or +2 normalised title, +1
   subrole, +1 size. Ties go to the earlier spec in tree order.
   Unmatched windows stay in their workspace when it is kept, else go to
   their rule's workspace if one names an existing workspace, else to
   their monitor's visible workspace (a desk restore after an unplug: to
   free workspaces, `place_spread`).
4. Launch each missing app once per bundle id, unless running,
   `restore.launch_apps = false` or listed in `restore.ignore`.
5. Each new window tries the remaining specs first. An app's specs
   expire `restore.timeout_s` (60 s) after its last sign of life and
   their placeholders are pruned. The session ends at zero pending.

A restored root that is a flat row of tiles takes the config default
when that is a master layout (`restored_root_layout`): layouts saved
before the master default convert on restore. A window that floats by
rule stays floating even when saved in a tiled
slot. A window saved floating with `stays` (its float was settled: a
rule's, the user's, or its own word past the shape recheck) floats
again whatever it now says of itself, so a hot swap or a restart never
turns a float into a tile; one saved without it (files before 3.2)
comes back as a tile unless it floats now: layouts saved before 1.0
recorded launch-time floats. A snapshot taken mid-session
keeps the pending specs.
Profiles are the same schema in `profiles/<name>.json` (`auto-<secs>`
when unnamed), handled by the daemon: the CLI path is answered there
directly, and a key or menu `profile` reaches it as `Outcome::Profile`.
The menu's "Save profile…" is `profile save-as`: the reactor opens a
prompt on the sheet (`Prompt`, `prompt_key`), the key tap feeds it the
typed name exactly as it feeds the overview's search, and Enter queues
`profile save <name>`. No dialog: a modal `NSAlert` was tried and held
the daemon's main thread for as long as it was open, with every
request timing out meanwhile. `checkpoint` is an alias of `profile` and
`checkpoints/` is renamed to `profiles/` once.

## IPC

Socket: `$TATAMI_SOCK`, else `$XDG_RUNTIME_DIR/tatami/sock`, else
`~/.klugutils/data/tatami/run/sock`, never the old `~/.tatami/run/sock`
(klug-paths' `tatami_run_dir`, which Pluck uses
to find it too). Directory 0700, socket 0600, and the peer's uid
must equal the daemon's. A stale socket is detected by connecting.
Frames are `u32` little-endian length + JSON, capped at 16 MiB.

`Request { id, args, protocol }` gets `Response { id, ok, stdout,
error, data }`. `subscribe <topic>…` gets an ack, then `IpcEvent`
frames tagged `event`: `workspace`, `focus`, `mode`, `monitors`,
`restore`, `config`.
`PROTOCOL_VERSION` (1) bumps on any shape change to these types. A
mismatch is an error naming both versions, never an auto-restart:
killing the WM is worse than a stale CLI. `protocol: 0` (a hand-made
client) is accepted.

Threads and bounds. One listener thread; one thread per connection, at
most 64 at once (a new one past that is closed at once). A request
connection silent for 60 s is closed. A subscription has two threads:
`pump_events` writes the events, and the connection's own thread
blocks reading for the hang-up, so a reader that leaves is dropped at
once (`IpcMsg::Unsubscribe`), not at the next event of its topics. The
main thread offers each event with `try_send` to a queue of
`SUBSCRIBER_QUEUE` (512): a full queue means the reader stopped, and
the subscriber is dropped and its socket shut. The reader gets what was
already on the wire, then end of file (`tatami subscribe` exits 0), and
subscribes again.

## Memory over weeks

The rule (`tatami_core::idle`): every table or cache that outlives a
step has a size bound, and what has gone unused for `UNUSED_FOR` (a
day) is released. One sweep runs on the daemon's existing timer once
an hour (`SWEEP_EVERY`, `Daemon::after_step` → `Reactor::sweep_idle` →
`Platform::sweep_idle`); it adds no wake-up of its own beyond that and
changes nothing on screen. Every clock is passed in, so tests let a day
pass in a line.

- Expected raise echoes (`raise_echo`) carry their time, expire after
  `RAISE_ECHO_FOR`, are capped at 32, and go with their window.
- `Reactor::forget_window` calls `Platform::forget_window`: the core's
  forgetting is the only word a backend gets for a Chromium window
  closed without its destroy notification. macOS's sweep also drops
  window-table entries for unmanaged windows the window server no
  longer lists, and app entries for dead processes it never observed.
- X11: the sheet's glyphs (at most 2048) and fallback fonts (at most 4,
  the main font never released) carry a last-used stamp; a sheet not on
  screen also lets go of its pixel buffer after a day. A released glyph
  is rasterised again when next drawn, the same pixels in the same call.

## Platform layer notes

- **Coordinates.** Everything above the platform crate is AX space:
  global, top-left origin on the primary display. `CGDisplayBounds` is
  already in it; AppKit values (`NSScreen.visibleFrame`, the mouse, the
  overlay's frame) are flipped against the main display's height at the
  one place each crosses the boundary.
- **Identity.** `_AXUIElementGetWindow` gives the `CGWindowID`, which
  is the `WindowHandle` and matches the window server's list.
- **Observers.** One `AXObserver` per pid: `AXWindowCreated` (the
  only one whose failure fails registration), `AXUIElementDestroyed`,
  `AXFocusedWindowChanged`, `AXWindowMoved`, `AXWindowResized`,
  `AXWindowMiniaturized`, `AXWindowDeminiaturized`, `AXTitleChanged`,
  `AXApplicationActivated`. Plus NSWorkspace launch/terminate/activate,
  screen-parameter changes, and a 2 s trust poll while untrusted.
- **Key tap.** Session tap, head insert, `Default` (can swallow),
  key down/up and flags changed. `TapDisabledByTimeout` /
  `TapDisabledByUserInput` re-enable it; that key is lost.
- **Overlay.** One borderless `NonactivatingPanel` at
  `NSStatusWindowLevel + 1`, on all Spaces and over fullscreen, ignoring
  the mouse, not hidden on deactivate; one monospaced label,
  bottom-centre of the target monitor.
- **Status item.** An SF Symbol plus `[ws] MODE` text; the menu lists
  each monitor's workspaces and the service actions, and a pick emits
  `PlatformEvent::Command(argv)`.
- **Writes.** `AXEnhancedUserInterface` is switched off around a frame
  write (Chromium animates while it is on). The AX timeout is 1 s, not
  6, so a hung app cannot stall the loop long enough to lose the tap.

## The X11 backend

`tatami-x11` is the same `Platform` on X11 (x11rb's pure-Rust
connection), a non-reparenting window manager: it holds the root
window's substructure redirect and manages each client's own top-level.

- **Loop.** One `poll` over the X socket and a wake pipe, the daemon's
  timer as its timeout. The connection buffers events while it waits
  for a reply, so the loop drains it before every sleep.
- **Windows.** `MapRequest` reads the window's properties, emits
  `AppLaunched` or `WindowCreated`, lets the reactor place it and only
  then maps it, so a window appears already tiled. The core groups by
  pid (`_NET_WM_PID`, or a stand-in per X client); the app id is the
  `WM_CLASS` class. Dialog, utility, splash and transient windows and
  ones with equal minimum and maximum size are reported as not
  resizable, which floats them. A tile's own `ConfigureRequest` is
  answered with where it is (ICCCM 4.1.5), not obeyed.
- **Hiding.** The core parks a hidden workspace's windows in a corner;
  the backend sees a parked rectangle in `set_window_frame`, unmaps the
  window (`WM_STATE` Iconic) and reports the parking spot as its frame.
  Windows found unmapped but Iconic at start are adopted, so a hot swap
  or a crash loses none.
- **Focus.** `raise` stacks, sets the input focus (and sends
  `WM_TAKE_FOCUS`), publishes `_NET_ACTIVE_WINDOW` and recolours the
  borders. Every window carries a synchronous button grab that focuses
  and replays the click. With nothing focused the root has the focus,
  or the server would discard keys and the grabs with them. Nobody
  hands the focus on when the focused window goes
  (`Platform::hands_focus_on` is false): the core gives it to the tree
  neighbour, or for a float (a dialog, a launcher's panel) to the window
  focused before it. A window that goes while it holds the X focus
  without being the one focused here (a client focused itself, as
  Pluck's panel does) leaves the focus on the root; the backend checks
  `GetInputFocus` when a managed window goes and gives it back.
- **Pointer.** At every start (a hot swap's `exec` included) the root
  gets the arrow from the core cursor font, and a leader drag grabs the
  pointer with the move or the resize shape (`cursor.rs`); a failure is
  logged only.
- **Another client's keyboard** (`held.rs`). A screen locker is
  override-redirect windows over the monitors plus an active grab of
  the keyboard and the pointer; a menu is the grab alone. Before any
  focus or raise the backend asks whether another client holds the
  keyboard, by grabbing it on its never-mapped check window: the server
  answers `AlreadyGrabbed` for another client's grab before it looks at
  the window and `NotViewable` otherwise, so nothing is grabbed and no
  focus event is sent. While one does, the focus is not moved (the core's
  choice is kept and given once the grab goes), and whatever Tatami would
  raise (a new window, a focus, fullscreen, its own sheet, pill and
  outline) is stacked right under the lowest *cover*: walking down from
  the top of the stack, past unmapped windows and Tatami's own, through
  override-redirect windows only, one that covers a whole monitor; the
  first managed or ordinary window ends the walk, so a wallpaper window
  below the managed ones never counts. Every 250 ms while something
  waits, and at once when a window not ours goes, it asks again; once
  the keyboard is free the raises are done again in their order and the
  focus is given.
- **Watchdog.** A click on a window freezes the pointer until the main
  thread replays it, and a mode's keyboard grab holds every key; a stuck
  main thread would hold both. The loop keeps a heartbeat (when the
  current pass began; idle while it sleeps in `poll`), and the
  `tatami-watchdog` thread, once a pass has run for a second, writes
  `AllowEvents ReplayPointer`, `UngrabPointer` and `UngrabKeyboard` on
  the main thread's own connection (a grab belongs to the connection
  that made it, so a second connection could release nothing; x11rb's
  connection is shared between threads), then again every 50 ms while
  the pass lasts, and logs once. Each request is a no-op when nothing is
  held. When the main thread gets through, `after_rescue` (after the
  events that queued up meanwhile) drops a drag and takes the keyboard
  again if the core still wants it, so the mode on screen and where keys
  go agree.
- **Keys.** See `KeyScope`: passive grabs for the bound chords (with
  every CapsLock and NumLock combination), XKB state notifications for
  the leader held alone, an active keyboard grab while a mode, the
  overview, a prompt or a pinned sheet has the keyboard. A grabbed key
  cannot be passed on, so the key that dismisses a pinned sheet is
  consumed. Not seen at all: an unbound leader chord, which goes to the
  app without resolving a pending sheet. The new-window chooser grabs
  only its plain keys (no active grab), so typing reaches the app but
  does not close it; it goes by its timeout, and its keys are consumed
  while it is up.
- **Fullscreen.** `_NET_WM_STATE_FULLSCREEN` runs the core's own
  `fullscreen`, and while the core's frame (all but) fills a monitor the
  window gets the whole monitor with no border. A frame that no longer
  does means the core left fullscreen, and the property is removed.
- **Sheet, outline, pill.** One override-redirect ARGB window, the text
  laid out by `core::sheet::compose` and rasterised with fontdue from
  the file `fc-match monospace` names (a second lookup per character
  the font lacks); the image is sent with `PutImage`. The outline is
  four strips. The status text is the root's `WM_NAME` and a pill shown
  only during a sticky mode or for 700 ms after a workspace switch.
- **Monitors.** RandR `GetMonitors`; the id is the EDID's vendor,
  product and serial, else the output's name.
- **Hot swap.** An `exec` over the running process: the close-on-exec
  X connection hands the display back at that instant. The file run is
  `/proc/self/exe` without the ` (deleted)` Linux adds once an install
  has put a new file at the path (`own_exe`): that new file is the one
  wanted. The installer never stops this daemon (it is the session); it
  swaps it, or installs and exits 75 with the way to switch.
- **Minimums and drags.** `min_size` answers the size hints' minimum
  (plus the border), so 1.5.0's water-fill has it from the first layout.
  `mouse_down` is "a leader drag is under way": the only moves of a tile
  the core did not ask for are that drag's (a tile's own configure
  request is refused), and its motion events reach the reactor from
  inside `pump`, before the release ends it.
- **Crash restore.** The core's restore asks the platform to launch a
  bundle id; here that is a window class, which is not a command. So
  `launch.rs` keeps the command line (`/proc/<pid>/cmdline`) of every
  process with a managed window in `x11-commands`, rewritten as windows
  come and go, and a launch runs last session's commands for the class,
  one per process. A lost connection exits at once without saving, so
  the files describe the session as it was. A requested quit ends the
  session too, and leaves a `clean-quit` mark: the next start keeps the
  layout for whatever is running and starts nothing.

## Testing

`cargo test --workspace --features tatami-core/fake` runs about 200
tests with no permissions. The pure crates test logic directly (tree,
layout, workspaces, parking, keymap, which-key clock, config, matcher,
codec). `FakePlatform` misbehaves like real apps: `Behaviour {
ignore_frames, min_size, grid, drop_writes, error_writes, size_after, … }`
(`size_after`: the position lands at once, the size later on the fake's
clock, `set_now`, which `T` keeps with its own), `set_resizable`,
`user_set_frame` (a hand drag, button held), `app_set_frame` (the app's
own change, no button), `set_native_fullscreen`, `move_silently`,
`set_screens`, `set_mouse`, `set_mouse_down`. It
logs every call (`FakeCall`) and queues the events macOS would send
back. In `reactor/tests.rs`, `settle()` pumps events and runs every
timer due within a second until quiet; `calls()` takes the log, so a
test can assert one write per window or the `SetOrder` used.

The platform crate is checked by hand with `cargo run -p
tatami-platform --example probe -- <monitors|windows|move|focus|events|
keys|overlay|status|menu|front|apps|…>`. `scripts/smoke.sh [secs]` runs
a debug daemon on its own socket and state dir, drives it through the
CLI, SIGTERMs it and greps the log. On X11, `scripts/stall-x11.sh` hangs
the main thread for real (a hot swap whose `tatamid --version` sleeps)
and times when keys and clicks reach an app and how fast SIGTERM ends
the daemon. A test for a fix must fail without
the fix: sabotage once and watch it go red.

## Lessons

- **Chrome refuses a grow from the old position.** Writes go position,
  size, position; a later retry showed as a visible two-step.
- **AX reports success for ignored writes**, so every write is read back.
- **Minimums belong to the layout.** Bumping a stubborn window's weight
  piled up across flips (each makes or dissolves a container) until the
  row drifted off the monitor.
- **Retries are visible.** 60/150/400 ms made a window at its minimum
  twitch for half a second; now 40/90/250 ms with an early stop.
- **Slow is not stubborn.** Teams and Zoom move a window at once and
  resize it hundreds of milliseconds later; read at 130 ms the old
  size looked like a minimum, and the layout overlapped the neighbours
  for a size the window was about to leave. One read-only look at
  800 ms comes before any minimum.
- **Overlap is not the answer to a minimum.** 1.4.0 overlapped a
  neighbour rather than shrink it, so that a resize was never capped.
  At work that was the bug: Outlook, Teams and Zoom on top of each
  other. Water-filling with a grown tile's share as its floor keeps
  both promises.
- **Fixed-size windows cannot tile.** System Settings even claims a
  settable size but pins its width at 736, hence the built-in rules.
  The reverse is worse: an app still launching claims its size is not
  settable, and floating on that left relaunched windows dead to the
  keys. Only rules float.
- **Restore must not overrule a float rule**: a saved tiled slot put
  System Settings back beside the terminal and squeezed it.
- **AX sends `WindowFocused` before `WindowCreated`**: `pending_focus`.
- **plyterm's hot swap leaves a pid -1 NSWorkspace record** and the live
  pid nowhere, hence the window-server scan and `AXApplicationActivated`.
- **The first key did nothing** with nothing focused at start, hence
  `default_focus()` and the status flash.
- **A hand drag snapped back on its first move event**, so no window
  could cross monitors; hence the 200 ms settle.
- **The installer hung under `install.sh | tee`** because the daemon
  inherited its stdio; the subshell now closes it before `exec`.
- **The Accessibility grant follows the code signature**, so the
  installer signs every build with one `tatami-codesign` identity.
