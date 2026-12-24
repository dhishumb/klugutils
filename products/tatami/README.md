# tatami

A tiling window manager in the spirit of AeroSpace, written in Rust,
small and fast: on macOS over the public Accessibility API (no SIP
changes, no injected code), and on Linux as the X11 window manager
itself, in dwm's place. One daemon (`tatamid`) owns the windows; one
thin CLI (`tatami`) talks to it over a Unix socket. Both platforms share
one core, so the layouts, keys, sheet, profiles and desks are the same.

What it does differently from AeroSpace:

- **Named workspaces that belong to monitors.** You start with one
  workspace per monitor, not ten numbered ones. `alt+shift+n` makes
  another on the monitor under the pointer and asks its name (`web`,
  `code`, `mail`); names are unique across the desk, and you switch by
  name on the `alt+o` overview or in Pluck (there are no `alt+1`…`9`);
  `alt+shift+m` sends a window to one by name, making it when the name is
  new. A rule can tie an app to a workspace: every Chrome window into
  `web` (made by the first), quietly, or just `app_workspaces = ["zoom",
  "chrome"]`; `tatami rule add zoom` writes one, and `ctrl+p` in
  `alt+o` pins the highlighted window's app. Each program opens on a
  workspace of its own named after it (`chrome`; an empty `chrome` you
  made is used) on the monitor you are using, and a short list offers
  another place (`↑↓ Enter`: into a workspace as a split, or a new one
  on another monitor; `Esc`, any other key or six seconds keeps it);
  the program's later windows join it without asking, and notifications
  are left alone (`alt+shift+m` moves a window in beside another, where
  it tiles; `alt+shift+w` takes one out again, alone on a workspace of
  its app's name; a workspace left empty goes). `new_window = "own-workspace"`
  drops the question (each window its own: `chrome`, `chrome-2`);
  `new_window = "tile"` tiles new windows into the visible workspace
  instead. AeroSpace's shared pool is one config line
  away.
- **plyterm-style keys.** The chord you press is the prefix. One-press
  Alt chords for the every-minute actions, four group chords
  (`alt+w` workspaces, `alt+m` move, `alt+r` resize, `alt+s` service) that
  open a mode, and a which-key sheet that lists the keys when you pause.
  Nothing is three keys.
- **Layouts survive a reboot, and a dock.** The tree is saved as
  readable JSON a second after every change. On start, missing apps are
  relaunched and their windows slotted back as they appear. Each set of
  monitors (a desk) keeps its own layout: unplug at work, plug in at
  home, and each arrangement comes back; unplugged down to the laptop,
  each monitor's workspaces come along whole, by name, instead of piling
  into one; an empty one you made stays with the desk it was made on. Named profiles too, from the menu, and an automatic one
  every 15 minutes when the layout changed.

## Linux (X11)

The same daemon is an X11 window manager there, replacing dwm.
`scripts/install.sh` builds and installs both binaries into
`~/.local/bin` (it never starts the window manager: the X session does).
Bind a terminal and a launcher in the config (`tatami paths` prints
where; the preset binds neither):

```toml
[keys]
"alt+enter" = "exec-and-forget st"
"alt+space" = "exec-and-forget dmenu_run"     # dwm's alt+p is the preset's focus dfs-prev

[info]
command = "~/.local/share/tatami/sysinfo.sh"   # scripts/sysinfo.sh; alt+i shows it
```

and end `~/.xinitrc` with a loop instead of `exec dwm`, so a crash
restarts the window manager under the same session and `tatami quit`
ends it:

```sh
while ! tatamid; do sleep 0.5; done
```

If the X server crashes, logging in again starts the programs that
were open and puts their windows back on their workspaces; after
`tatami quit` the next session starts empty.

There is no bar: hold Alt for the keys, `alt+o` for the desk, `alt+i`
for the clock and the system. With Alt held, the left mouse button
moves a window and the right one resizes it. A window with a minimum
size in its hints gets it from the first layout, and its neighbours
shrink instead of being covered. `scripts/smoke-x11.sh` runs the whole
thing in a headless server without touching your session.

`scripts/install.sh --upgrade` swaps a running tatamid in place (an
exec: same pid, every window where it was; `alt+s u` does it by hand).
It never stops or kills the window manager: when a swap cannot happen
it installs the binaries, says how to switch, and exits 75. Not there
yet: `[border]` and font options, and `tatami service`.

## Install

```sh
git clone https://github.com/dhishumb/tatami.git && cd tatami
scripts/install.sh            # build Tatami.app, link ~/.local/bin to it, sign, start at login, run
```

On macOS (1.10.0) `tatamid` runs inside `Tatami.app` (in /Applications
when you can write there, else ~/Applications; no Dock icon, no window),
and `~/.local/bin/tatamid` and `tatami` are links into it. The first run
asks for Accessibility; switch `Tatami` on in System Settings → Privacy &
Security → Accessibility (`klug privacy fix tatami` walks it through and
restarts the daemon once it is on). The app is signed with a self-signed
identity created once in your login keychain, so that grant survives
upgrades; macOS keeps it under the bundle id, which `tccutil reset
Accessibility com.vgupta.tatami` can clear if it ever goes stale. From
1.9 or older, the first install of the app costs that one grant, and an
old `tatamid` entry left in the list is harmless (remove it with − if you
like). `scripts/install.sh --rollback` goes back to the build the last
install replaced (the bare binaries, after the first). `scripts/install.sh --upgrade`
reinstalls the binaries and hot-swaps the running daemon onto the new
build: a new process that launchd starts (so it keeps the grant), no window moves (`tatami hot-swap` or
`alt+s u` does it by hand). The daemon starts at login; `tatami quit`
stays quit (launchd only restarts a crash) and the menu bar item or
`tatami service enable|disable` toggles start at login. See the script
header for `PREFIX`, `SKIP_BUILD`, `TATAMI_NO_SERVICE` and the other
knobs.

Quit Rectangle, yabai or AeroSpace first; two managers fight.
`tatami doctor` checks the socket, the process and known conflicts.

## Keys (default preset)

| chord | action |
|---|---|
| `alt+h/j/k/l` | focus left / down / up / right (crosses monitors at the edge) |
| `alt+n` / `alt+p` | next / previous tile on the workspace, wrapping around |
| `alt+shift+h/j/k/l` | move the window (crosses monitors at the root edge) |
| `alt+←/→/↑/↓` | resize the focused window by 50 px (width, height) |
| `alt+shift+←/→/↑/↓` | move the window, same as `alt+shift+h/j/k/l` |
| `alt+v` / `alt+b` | split: the next window opens below / beside the focused one |
| `alt+shift+n` | a new workspace on this monitor, shown at once; the sheet asks its name |
| `alt+shift+m` | move this window to a workspace by name and go with it; a name no workspace has makes it |
| `alt+shift+w` | this window alone on a workspace named after its app, shown at once and filling it (a float is tiled): an empty `chrome` you made, else a new `chrome`, then `chrome-2`, on its monitor, which goes when the window does. Already alone: nothing moves |
| `alt+tab` | workspace back and forth |
| `alt+f` | fullscreen toggle |
| `alt+t` | floating / tiling toggle |
| `alt+e` | flip: this window and its neighbour, side by side ↔ stacked (press again to undo) |
| `alt+shift+e` | the whole container: horizontal ↔ vertical |
| `alt+a` | accordion: horizontal ↔ vertical |
| `alt+d` / `alt+shift+d` | master and stack, as in dwm: tall master on the left / wide master on top |
| `alt+/` | every key, by topic, opened on where you are (a mode, the overview); `←`/`→` switch topic, typing searches every key, `Esc` closes |
| `alt+i` | info: the output of `[info] command` on the sheet (clock, load, network…), until any key |
| `alt+o` | overview on the main monitor, every monitor's workspaces by name: `↑↓` move (resting on a workspace or window shows it), `→`/`←` show or hide a monitor's windows; `Enter` shows the workspace or focuses the window, a letter focuses that window; `ctrl+n` new workspace, `ctrl+r` rename the highlighted workspace or monitor, `ctrl+d` delete (empty) (`+` `=` `-` too); `q` closes the highlighted window, `⇧←→` sends it to the monitor beside, `⇧Enter` to a workspace picked by name, `ctrl+o` alone to one of its app's name, `ctrl+p` always opens its app on this workspace (writes a rule); `/` searches windows, workspaces and keys (`Enter` on a key runs it), `?` lists the keys |
| `alt+w` | **workspaces**: `h`/`l` prev/next on this monitor, `n`/`p` next/prev monitor, `m` move workspace to next monitor, `←↓↑→` move it to the monitor that way, `c` new, `r` rename, `d` delete (empty), `s` spread: each window its own workspace |
| `alt+m` | **move** (sticky): `hjkl` move, `HJKL` move to monitor, `n` swap next |
| `alt+r` | **resize** (sticky): `h`/`l` width, `j`/`k` height, `-`/`+` smart, `=` balance |
| `alt+s` | **service**: `r` reload config, `f` flatten, `c` save a profile, `e` enable toggle, `b` balance, `u` hot-swap to the installed build, `q` quit |

Hold Alt alone for 300 ms and one line lists the modes and the topics;
still holding Alt, `]` steps through the topics' keys, a line each.
Pause inside a mode and its line lists its keys. `alt+/` opens every
key; `tatami keys [--json|--tsv] [query]` prints them, your changes
applied. `Esc`/`Enter` leave any mode.
Unbound Alt chords pass through to the app; inside a mode every key is
captured until you leave.

**Control is where the pointer is.** A chord or command acts on the monitor
under the mouse, and the key sheet opens there. If the focused window is on
another monitor, the pointer's monitor's last-focused window takes over.
When a key moves focus to another monitor (`alt+w n`, `alt+l` past the
edge), the pointer comes along, so the keys and the rule agree.

## Config

`~/.klugutils/data/tatami/config/config.toml` (`$TATAMI_CONFIG` overrides;
`tatami paths` prints it), hot-reloaded. Everything is optional. The
installer writes a starter with every option at its default and never
touches it again; `config.example.toml` beside it is always the current
list of every option, one line and a comment each (`tatami
config-template --example` prints it), rewritten by the installer and by
tatamid at start whenever it differs, so options added by an upgrade show
up there, not in your file. A shortened sample:

```toml
[general]
which_key_delay_ms = 300
leader = "alt"

[gaps]
inner = 8
outer = 8                      # or { top = 8, bottom = 8, left = 8, right = 8 }

[layout]
default = "h_master"           # dwm's master and stack; "h_tiles" for i3's equal columns
attach = "stack"               # a new window tops the stack, the master stays; "master" makes it the master
master_ratio = 0.55            # the master window's share, until you resize it
accordion_padding = 30

[workspaces]
model = "per-monitor"          # one workspace per monitor to start with; or "shared" (AeroSpace semantics)
names = []                     # what a spread calls the workspaces it makes; else the lowest free number
persistent = []                # kept when empty, like one you made or named
new_window = "ask"             # its own workspace, and a chooser offers another; "own-workspace" without; "tile" joins the visible one
app_workspaces = []            # ["zoom", "chrome"]: each app's windows on a workspace of its name

[restore]
enabled = true
launch_apps = true
timeout_s = 60
ignore = []                    # bundle ids never relaunched

[desks]
fewer_monitors = "spread"      # an unplug moves workspaces over whole; tiles of unnamed ones go one per workspace; "keep" only moves

[profiles]
auto_every_min = 15            # an automatic profile this often when the layout changed (0: off)
auto_keep = 8                  # the newest kept; named profiles are never touched

[[rules]]                      # yours are checked first; built-in rules float System Settings,
app_id = "com.apple.calculator" # Calculator, Archive Utility, Installer, Digital Color Meter, Picture in Picture
float = true                   # or ignore = true

[[rules]]
app = "chrome"                 # the app's name in plain words; or app_id = "com.google.Chrome" (Linux: "Google-chrome")
workspace = "web"              # every new window goes to web, quietly; the first one makes it
follow = true                  # and takes you there

[keys]
preset = "tatami"              # built-in, or keymaps/<name>.toml beside config.toml
"alt+enter" = "exec-and-forget open -a Ghostty"
[keys.modes.resize]
"x" = ["balance-sizes", "normal"]
```

Keymap files have plyterm's shape: `"chord" = "command"` or a list,
`[modes."*"]` for every mode, `[modes.<name>]` for one, `extends =
"tatami"` to start from a preset. A list ending in `"normal"` is one-shot;
otherwise the mode is sticky. `tatami keymap tatami` prints the preset.

## CLI

Any command you can bind, you can run: `tatami focus left`,
`tatami workspace web`, `tatami layout tiles horizontal vertical`,
`tatami list-windows --json`, `tatami reload-config`, `tatami quit`.
Names follow AeroSpace. Plus:

- `tatami move-node-to-own-workspace`: the focused window alone on a
  workspace named after its app, as `new_window = "own-workspace"` finds
  one, shown and tiled to fill it (`alt+shift+w`;
  `ctrl+o` on the overview for the highlighted window)
- `tatami workspace-new [name]`, `rename-workspace [[old] new]`,
  `delete-workspace [name]` (an empty one); `list-workspaces --all`
  shows each with its monitor and `kept` for the ones you made or named
- `tatami rename-monitor [[monitor] name]`: a name of your own for a
  monitor (number, uuid or name to pick it; `""` gives its own back),
  kept across restarts and replugging
- `tatami rule add <app> [--workspace <name>] [--follow]`, `rule list`,
  `rule remove <app>`: where an app's new windows open, written into
  `config.toml` with its comments kept (never over a config that does
  not parse); `rule list` names the running apps each rule matches

- `tatami profile save [name]` / `restore <name>` / `list` / `delete <name>`
  (the menu's Profiles section; the automatic ones are `auto/<time>`)
- `tatami desk list` / `restore <id>` / `delete <id>`: one layout per set
  of monitors, switched automatically on a dock or undock
- `tatami desk spread`: the focused monitor's tiles one per workspace,
  as an unplug does (`[desks] fewer_monitors`)
- `tatami subscribe workspace focus mode` streams JSON lines (for
  sketchybar and friends; `--all` for every topic)
- `tatami ping` reports version, Accessibility, window and workspace counts
- `tatami edit-config` opens the config (writing the commented template
  first if there is none); `tatami service enable|disable` is start at
  login, `start|stop|restart|status` the daemon under launchd

## How it works

Hidden workspaces park their windows with one point still on their own
monitor (macOS refuses fully off-screen moves); quitting un-parks
everything, and a restart after a crash un-parks strays. Frame changes are
transactions: write position-size-position, read back, retry at 40, 90 and
250 ms, with one late look at 800 ms for slow apps; a window that keeps
refusing a size keeps it (apps with minimum widths), and the layout treats
that size as a minimum: its neighbours shrink to make room, and tiles
overlap only when the minimums alone do not fit.
All state lives on the main thread's run loop; the socket, signals and
config watcher are std threads that poke it.

State: `~/.local/state/tatami/state.json`, profiles in `profiles/`,
desks in `desks/`. Socket: `$XDG_RUNTIME_DIR/tatami/sock` or
`~/.tatami/run/sock`, before the three folders became one,
`~/.klugutils/data/tatami/{config,state,run}` (moving them, `install.sh
--migrate`, ended with klugutils tag `last-migrate`; the installer refuses
while an old folder is real and the new one is missing);
`tatami paths` prints where this binary looks. Logs with
`RUST_LOG=debug tatamid`.

## Development

```sh
cargo clippy --workspace --all-targets --features tatami-core/fake   # silent
cargo test --workspace --features tatami-core/fake                   # ~200 tests, no permissions needed
scripts/install.sh --upgrade                                         # install + restart the daemon on this build
scripts/smoke.sh 30                                                  # isolated live run for 30 s
cargo run -p tatami-platform --example probe -- windows              # raw platform probe
```

## Documentation

- [docs/USER_GUIDE.md](docs/USER_GUIDE.md): day-to-day recipes, every key, configuration, scripting, diagnostics.
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md): how the code is organised and why.
- [docs/CODE_SIGNING.md](docs/CODE_SIGNING.md): why the installer signs the binaries and how to opt out.
- [docs/RELEASING.md](docs/RELEASING.md): cutting a release.
- [CHANGELOG.md](CHANGELOG.md): what changed, for the user.
- `CLAUDE.md`: the rules that are easy to get wrong, for anyone (or any agent) changing the code.
