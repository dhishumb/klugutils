# tatami user guide

This is the day-to-day reference: task recipes, not a tour. If you're
brand new, read the README first. Everything here assumes the current
`main`; tatami has no numbered release yet.

## Contents

- [Installing and upgrading](#installing-and-upgrading)
- [Starting, stopping, and Accessibility](#starting-stopping-and-accessibility)
- [How tatami sees your desk](#how-tatami-sees-your-desk)
- [Keys](#keys)
- [Working with tiles](#working-with-tiles)
- [Workspaces and monitors](#workspaces-and-monitors)
- [The mouse](#the-mouse)
- [The key sheet](#the-key-sheet)
- [The info sheet](#the-info-sheet)
- [The menu bar item](#the-menu-bar-item)
- [Seeing what is where](#seeing-what-is-where)
- [Windows that won't tile](#windows-that-wont-tile)
- [Layouts that survive a restart](#layouts-that-survive-a-restart)
- [Configuration recipes](#configuration-recipes)
- [The CLI and scripting](#the-cli-and-scripting)
- [Diagnostics](#diagnostics)
- [Uninstalling](#uninstalling)

## Installing and upgrading

The repository is private; clone with a logged-in `gh`.

```sh
gh repo clone dhishumb/tatami && cd tatami
./scripts/install.sh                 # build, install, sign, start at login, run
```

What the installer does, in full mode:

- builds `tatamid` and `tatami` and copies them to `~/.local/bin/`
  (`PREFIX=` to change), warning if that directory is not on `PATH`;
- signs both with a local self-signed identity so the Accessibility
  grant survives upgrades: klugutils' shared `klugutils-codesign` when
  the Mac has it, else `tatami-codesign`, which the first run creates
  (macOS asks for your password once; [CODE_SIGNING.md](CODE_SIGNING.md));
  `TATAMI_SKIP_CODESIGN=1` skips;
- writes `config.toml` if there isn't one (never touched afterwards),
  and `config.example.toml` beside it, every option of the version
  installed (rewritten when it differs, on every install and upgrade and
  whenever tatamid starts);
  `tatami paths` prints where it and everything else is ([Where tatami
  keeps its files](#where-tatami-keeps-its-files));
- installs a launchd agent so `tatamid` starts at login and is
  restarted if it dies (`TATAMI_NO_SERVICE=1` skips), and starts it.

Upgrading:

```sh
git pull && ./scripts/install.sh --upgrade
```

`--upgrade` installs and signs the binaries and, if the daemon's binary
changed, **hot-swaps** the running daemon: it hands the layout to the
new `tatamid`, which launchd starts (never the daemon, the installer or
your terminal: macOS would check a tatamid a terminal started against
the terminal's Accessibility, not tatamid's), then exits once the new
one is serving. No window moves, hidden workspaces stay hidden, the menu bar
item is the new daemon's, and a `tatami` command sent meanwhile is
told to try again in a second. The installer prints the new version
and the new pid once it is serving.
`tatami hot-swap`, `alt+s u` or the menu bar item do the same at any
time; `kill -USR1 <pid>` too. They need the launchd agent (`tatami
service install`); without it the daemon refuses and keeps running. A
daemon from before 1.6.1 (it would start the new one itself), or a
swap that fails (the old daemon keeps running in that case and says
why in the log), gets the cold restart instead: `tatami quit` saves the
layout and puts every window back on screen, launchd starts the new
build, and the new build restores the layout. A tatamid running outside
launchd (`launchctl print gui/$UID/com.vgupta.tatami` says "not
running" while it runs, and its log says Accessibility is not granted
though tatamid is ticked) is moved under launchd by the next install,
binary changed or not. Nothing else is
touched. `TATAMI_NO_RELAUNCH=1` leaves a running daemon alone;
`SKIP_BUILD=1` reuses `target/release/`.

### On Linux (X11)

On Linux tatami is the window manager, in dwm's place, and the X
session starts it. `./scripts/install.sh` builds both binaries, puts
them in `~/.local/bin` and writes the config if there is none; there is
no launchd, no signing, and it never starts `tatamid`. In `~/.xinitrc`,
instead of `exec dwm`:

```sh
while ! tatamid; do sleep 0.5; done   # a crash restarts it (windows come back); alt+s q ends the session
```

or, to fall back to dwm after three quick failures in a row:

```sh
fails=0
while [ $fails -lt 3 ]; do
  t=$(date +%s)
  tatamid && exit 0
  [ $(($(date +%s) - t)) -lt 5 ] && fails=$((fails + 1)) || fails=0
  sleep 0.5
done
exec dwm
```

`./scripts/install.sh --upgrade` with tatami running swaps it in place
(`tatami hot-swap`, an exec): the same pid, every window where it was,
hidden workspaces still hidden. It finds the window manager by the file
it was started from, so an install from ssh reaches it too. The running
window manager is never stopped or killed: stopping it would close the
session. When it cannot swap (a tatamid from before 1.6.0, or a swap
that fails and leaves the old one running), the new binaries are
installed, the installer says how to switch (`alt+s u`, or a new login)
and exits 75, which klug reads as "waiting".

### Where tatami keeps its files

Since 1.4, tatami keeps everything in one folder,
`~/.klugutils/data/tatami/` (`$KLUG_HOME/data/tatami` when set), once
that folder exists:

| | before | after the move |
|---|---|---|
| config.toml, keymaps/ | `~/.config/tatami/` (or an only `~/.tatami/config.toml`) | `config/` |
| state.json, profiles/, desks/, log/ | `~/.local/state/tatami/` | `state/` |
| the socket | `~/.tatami/run/sock` | `run/sock` |

Moving them (`./scripts/install.sh --migrate`) ended with klugutils tag
`last-migrate`. `--migrate` now refuses at once, and every install mode
refuses, changing nothing, while one of the old folders is a real folder
and `~/.klugutils/data/tatami` is missing (`TATAMI_CONFIG` and
`TATAMI_STATE_DIR` unset):

    tatami: moving files from the old folder ended with klugutils tag last-migrate. Check out that tag, run ./klug update there, then come back to main.

A config restored from a backup still works: tatamid runs a command
whose old path is gone from the new folder instead, and says so once in
its log.
If any step fails it moves everything back,
puts the old binaries and agent back, starts the old daemon and exits
with the reason. Running it again changes nothing. Until then tatami
reads the old folders as before. `TATAMI_CONFIG`, `TATAMI_STATE_DIR`,
`TATAMI_SOCK` and `XDG_RUNTIME_DIR` still win; `tatami paths` prints
what this binary resolves.

When the signing identity changes (`tatami-codesign` to
`klugutils-codesign`), macOS forgets the Accessibility grant once: the
installer says so, and tatamid has to be ticked again under Privacy &
Security → Accessibility.

Quit Rectangle, yabai, AeroSpace or Amethyst first. Two managers fight
over every window, and Rectangle's Alt shortcuts collide with tatami's.

## Starting, stopping, and Accessibility

```sh
tatamid                   # run in the foreground (logs to the terminal)
tatami service status     # start at login? loaded? running?
tatami service start      # start it under launchd
tatami service stop       # = tatami quit: layout saved, windows un-parked, and it stays stopped
tatami service restart    # stop and start
tatami service enable     # start at login (the menu's "Start at login" does the same)
tatami service disable    # not at login; a running daemon is left alone
tatami hot-swap           # replace the daemon with the installed build, in place
tatami ping               # alive? version, Accessibility, window and workspace counts
```

The installer turns start-at-login on. launchd restarts the daemon only
after a crash, never after a `quit`, so quitting to try another window
manager sticks until `tatami service start` or the next login.

tatami needs the Accessibility permission: System Settings → Privacy &
Security → Accessibility → `tatamid` on. The first start asks. Until it
is granted, the daemon runs but manages nothing and the menu bar item
says so; once granted it picks everything up without a restart. If you
start `tatamid` from a terminal, the grant is attributed to the
terminal app instead; that is fine for trying things, but use the
launchd agent for daily use.

The log is `log/tatamid.log` in the state folder
(`~/.local/state/tatami/`, or `~/.klugutils/data/tatami/state/`) under launchd
(`RUST_LOG=debug` in the agent's environment for more; the plist is
`~/Library/LaunchAgents/com.vgupta.tatami.plist`). It keeps the last
hour only, and errors and panics the last day: copy what you need soon
after something goes wrong. It names
apps by bundle id and never holds a window title.

## How tatami sees your desk

Each monitor shows one **workspace**; each workspace is a **tree** of
tiles. A container in the tree lays its children out as side-by-side
tiles (`h_tiles`), stacked tiles (`v_tiles`), an accordion (all
children on top of each other, with a sliver of each neighbour showing)
or dwm's master and stack (`h_master`: the first window takes the left
`master_ratio` of the space, the rest share a column beside it;
`v_master` puts the master on top and the rest in a row below).
Windows share a container's space by weight, equal unless you resize.

In a master layout the keys keep their meaning: `alt+shift+h` from the
stack makes that window the master (dwm's zoom), `alt+shift+j`/`k`
reorder the stack, `alt+←`/`→` move the split, and `alt+↑`/`↓` trade
height within the stack. `[layout] default = "h_master"` makes every new
workspace start that way.

Every tatami action applies to the **monitor under the mouse pointer**.
macOS's own idea of which app is focused is unreliable on a multi-monitor
desk (see [Diagnostics](#diagnostics) for why), so "where the pointer is"
is the rule: press a chord with the pointer over a monitor and that
monitor's focused tile is the one that moves, resizes or flips, and the
key sheet opens on that monitor.

Floating windows sit outside the tree, above it, where their app put
them. A window floats only by a rule (System Settings, Calculator and a
few more are built in) or by `alt+t`; every other window is a tile.

## Keys

Bindings come from a preset plus your overrides in
`config.toml`. `tatami keymap` prints the active preset
to copy and edit; `tatami keys` prints what is bound now, your changes
applied (see [The key sheet](#the-key-sheet)).

You never need this table to find a key. Help is a drill-down, never
more than a line until you ask for more:

1. **Hold Alt.** After 300 ms one line opens along the bottom: the
   modes and the topics.
   `alt+m move  alt+r resize  alt+s service  alt+w workspaces  alt+o overview  windows  layout  workspaces  more  modes  alt+] next  alt+/ keys`
2. **Still holding Alt, `]`** steps through the topics, one line each
   (`windows:  alt+h/j/k/l focus  alt+shift+h/j/k/l move  …`); `[` steps
   back. Or press a mode's chord and pause: its line
   (`move:  h/j/k/l move  H/J/K/L to monitor  n swap next  Esc back  alt+/ keys`).
3. **`alt+/`** opens every key, by topic, on the topic you are in: a
   mode's keys inside a mode, the overview's inside the overview.

The default preset in full, for reference:

The default `tatami` preset has plyterm's shape: Alt chords for the
daily set, four **group** chords that open a mode (`alt+w` workspaces,
`alt+m` move, `alt+r` resize, `alt+s` service) followed by one letter,
and nothing is three keys. Modes marked *sticky* keep taking letters
until `Esc` or `Enter`; the others leave after one.

| chord | action |
|---|---|
| `alt+h` `alt+j` `alt+k` `alt+l` | focus left / down / up / right; past the edge, the next monitor |
| `alt+n` / `alt+p` | next / previous tile in tree order, wrapping |
| `alt+shift+h/j/k/l`, `alt+shift+←↑↓→` | move the tile; past the edge, onto the next monitor |
| `alt+←` `alt+→` / `alt+↑` `alt+↓` | width −50 / +50 px, height −50 / +50 px |
| `alt+e` | flip: this tile and its neighbour, side by side ↔ stacked (again to undo) |
| `alt+shift+e` | flip the whole container: horizontal ↔ vertical |
| `alt+v` / `alt+b` | split: the next window opens below / beside this one |
| `alt+f` | fullscreen toggle (fills the monitor; the others stay laid out behind) |
| `alt+t` | floating ↔ tiling |
| `alt+a` | accordion: horizontal ↔ vertical; `alt+shift+e` goes back to tiles |
| `alt+d` / `alt+shift+d` | master and stack, as in dwm: a tall master on the left with the rest stacked beside it / a wide master on top with the rest in a row; `alt+shift+e` goes back to tiles |
| `alt+shift+n` | a new workspace on the monitor under the pointer, shown at once; the sheet asks its name (see [Workspaces and monitors](#workspaces-and-monitors)) |
| `alt+shift+m` | move this window to a workspace by name and go with it: the sheet lists the workspaces as you type, `Enter` on a name no workspace has makes it (kept, on the window's monitor), `Esc` cancels |
| `alt+shift+w` | this window alone on a workspace named after its app, found as `new_window = "own-workspace"` finds one (an empty `chrome` you made, else a new `chrome`, then `chrome-2`, on the monitor it is on), shown at once with the window focused and filling it, a float tiled; a new one is not kept and goes when the window does. Already alone where it is: nothing moves, and the menu bar says so (see [Workspaces and monitors](#workspaces-and-monitors)) |
| `alt+tab` | the previous workspace |
| `alt+/` | every key, by topic, opened on the one you are in; `←`/`→` switch topic, typing filters all of them (see [The key sheet](#the-key-sheet)) |
| `alt+i` | the output of the command under `[info]` in the config, on the sheet: a clock, the load, the network, whatever it prints as `label<TAB>value` lines, with bars for shares on Linux (see [The info sheet](#the-info-sheet)); refreshed while open, closed by any key |
| `alt+o` | the overview: the desk as an outline, every workspace by name; `↑`/`↓` move, `Enter` goes there, a letter focuses that window, `/` searches, `?` lists its other keys (see [Seeing what is where](#seeing-what-is-where)) |
| `alt+w` + | **workspaces**: `h`/`l` previous/next workspace on this monitor, `n`/`p` next/previous monitor, `m` move this workspace to the next monitor, `←`/`↓`/`↑`/`→` move it to the monitor that way, `c` a new workspace, `r` rename this one, `d` delete this one (when empty), `s` spread: each window on this monitor a workspace of its own (yours stay whole) |
| `alt+m` + (sticky) | **move**: `hjkl` move, `HJKL` move onto the monitor in that direction, `n` swap with the next tile |
| `alt+r` + (sticky) | **resize**: `h`/`l` width, `j`/`k` height, `-`/`+` smart (along the container's axis), `=` balance |
| `alt+s` + | **service**: `r` reload config, `f` flatten the workspace, `b` balance, `c` save a profile named by the time, `e` tiling on/off, `u` hot-swap to the installed build, `q` quit |

Unbound Alt chords pass through to the app. Inside a mode every key is
captured until you leave. A chord that cannot act (nothing to the left,
not tiled) shows its reason in the menu bar for a couple of seconds.

Keys are physical: `alt+shift+n` is its own chord, and `+` in the resize
mode means shift and `=`.

## Working with tiles

### Each program in its own workspace

This is the default (from 2.0.0; with its chooser, `new_window =
"ask"`, after 2.1.0), and the one place it is all said.

- **What it does.** A program's first window opens on a workspace of
  its own on the monitor you are using (the one under the pointer, else
  the focused one; not wherever the program put it), and you are taken
  there, so it fills the screen. Its workspace is named after the
  program (`chrome` for Google Chrome, `code` for Visual Studio Code,
  `teams` for Microsoft Teams), so `alt+o` says what is where. Dialogs
  and floating windows stay on the workspace in front.
- **It asks where, and does not wait for the answer.** At the top of
  that monitor a short list asks where the program goes: `keep: new
  workspace chrome` first, then each monitor's workspaces with the
  programs in them, then `new workspace on <monitor>` for each other
  monitor, its last line `↑↓ move  Enter put it there  Esc keep  alt+/
  keys`. `↑`/`↓` (or `Tab`) and `Enter` puts it there: into a
  workspace, its windows tile in beside the ones there and the
  workspace made for it goes; onto another monitor, it takes the whole
  screen there. `Esc`, any other key (which goes on to the program, so
  you can just start typing) or six seconds without a key keeps it
  where it is. A program that opens several windows at once (Zoom) is
  asked once, and the answer moves them all. The list is not shown
  while the screen is locked or the desk is being restored, for half a
  minute after Tatami starts, for a window a rule places, or when an
  empty workspace you made with the program's name took it.
- **Later windows join their program.** A further window of a program
  that is running (a link opened from Chrome, a second Zoom window)
  tiles in beside the program's window you used last, on its
  workspace, which is shown with the window focused, and nothing is
  asked. Once all its windows are closed, its next window is a first
  window again.
- **A workspace you made for it.** An empty workspace already called
  the program's name (`chrome`, made with `alt+shift+n`) takes the
  window instead of a new one, and
  stays when it empties, as anything you made does. When it is on
  another monitor the window goes there and that monitor shows it,
  as a rule with `follow` does. The workspace shown when it holds
  nothing and Tatami made it (a monitor's first, never used) takes the
  program's name rather than staying behind empty.
- **Notifications are left alone.** A window the window server keeps
  above ordinary windows (a notification an app draws itself, a
  palette, a window kept on top) gets no workspace and no tile: it
  stays where its app put it. The log says so (`not managed: …`), and
  says for every new window whether it got a workspace of its own and
  why not (`own workspace: given` / `declined`), kept a day.
- **Tiling is a move.** `alt+shift+m` and a workspace's name moves the
  focused window in beside the windows there (or `⇧Enter` on it in
  `alt+o`): it tiles as a split, and you go with it.
- **And out again, one key.** `alt+shift+w` takes the focused window
  out of the workspace it is in and gives it one of its own, named
  after its app exactly as a program's first window gets one (an empty
  `chrome` you made, else `chrome`, or `chrome-2` when `chrome` is
  taken, on the monitor it is on), shown with the window filling it; a
  float is tiled on the way. No name to type. The windows it left are
  laid out again without it.
- **Empty workspaces go.** When a workspace's last window closes,
  moves away, is minimised or is put away by its app (Teams' close
  button), its monitor shows another (where the window went, else
  the one shown before, else one with windows) and the empty one is
  gone. It stays when you made or named it, when it is in
  `persistent`, when a rule or `app_workspaces` sends windows there,
  when it is the monitor's only workspace, or when there is nothing
  else to show. Nothing is renumbered: the others keep their names, and
  `tatami workspace 3` makes `3` afresh if it is gone. While the screen
  is locked or asleep, a desk is being restored, or the monitors have
  just changed, nothing is switched for an emptied workspace (windows
  come and go then without anyone asking); it goes once you leave it.
- **A workspace to another monitor.** `alt+w` then an arrow carries
  the workspace shown here to the monitor that way.
- **Pin a program.** `tatami rule add zoom` (or `ctrl+p` on a window in
  `alt+o`) sends every window of the app to one workspace named after
  it (`zoom`), its later windows tiling in beside the first; a rule
  wins over its own workspace. `tatami rule list` shows the rules,
  `tatami rule remove zoom` takes one out (more under [Workspaces and
  monitors](#workspaces-and-monitors)).
- **Without the question, or off.** In `config.toml`, under
  `[workspaces]`, one of:

  ```toml
  new_window = "ask"             # the default: its own workspace, and a chooser offers another place
  new_window = "own-workspace"   # its own workspace, no chooser; each window its own (chrome, chrome-2)
  new_window = "tile"            # a new window joins the visible workspace, as dwm and i3 do
  ```

  With `own-workspace` every window gets a workspace of its own, a
  program's later ones too (`chrome-2`, `chrome-3`), as in 2.1.0.
  A `config.toml` written by 1.14.0 or before has
  `new_window = "tile"` with the comment `# a new window joins the
  visible workspace; "own-workspace" gives it one of its own`. That
  line, unedited, was the default of the day rather than a choice, so
  it is taken as today's default (`ask`) and the log says so
  (`config: … taken as the default`). To keep tiling, write the line
  again without that comment.

`alt+/` and then `own` lists the same on the key help; `alt+o` is the
map of it all.

### Tiling within a workspace

**A workspace tiles like dwm.** A master window with the rest stacked
beside it. A window moved in goes to the top of the stack and the
master stays yours: `alt+shift+h` on a stack window makes it the
master, `alt+←`/`→` move the split.

Another shape is a config edit away, under `[layout]`:

```toml
[layout]
default = "h_tiles"          # i3: equal columns, a new window beside the focused one
```

**On the laptop alone, one window each.** While the laptop's own screen
is the only monitor, a row of tiles is too cramped to be useful, so
every new tiled window opens on a workspace of its own named after its
app (`chrome`, a second one `chrome-2`, `code`, `mail`) and you are
taken there, as when an app opens on a phone. Its last window closing
takes you back to the workspace you were on before. Dialogs, floating
windows and a window a rule floats stay on the workspace in front, and
a rule's workspace wins. Two windows side by side are one
`alt+shift+m` away (type the other's workspace name): new windows and
closes never pull them apart again.

When it turns on (tatami starting with only the laptop screen, or the
last other monitor unplugged) the windows already open are spread the
same way, except in workspaces you made or named, which stay as they
are; `alt+w` `s` spreads the monitor you are on by hand. A restart with
it already on spreads nothing (so a pair you put together stays).
Plugging a monitor in turns it off for new windows and merges nothing
back: the workspaces stay as they are until you move things.

```toml
[workspaces]
one_window_each = "laptop"   # default; "always" on every monitor, "never" for the old way
```

With `never`, `new_window` decides as on any monitor.

In the i3 shape, `alt+v` first makes the next window open below instead
(`alt+b`: beside, when the container is a column); the split takes
effect for the next window. On an existing neighbour use `alt+e`. In a
master layout `attach = "master"` under `[layout]` gives dwm's own
habit instead: a new window becomes the master and the old master goes
to the top of the stack.

**Flip** (`alt+e`) is the one-key split. In a row of four, it takes the
focused tile and its right-hand neighbour (left, if none) and stacks the
two in one column; the other tiles keep theirs. Press it again on either
of the pair and they go back side by side at the row's usual share.
`alt+shift+e` flips the whole container instead.

**Move** (`alt+shift+h/j/k/l`) swaps with the neighbour in that
direction. At the edge of a nested container the tile hops out one
level; at the edge of the monitor it moves onto the next monitor's
visible workspace. `alt+m` then `n` swaps with the next tile in tree
order when direction is awkward.

**Resize** nudges the focused tile's share by 50 px. `alt+r` enters the
sticky mode for several steps; `=` restores equal shares, `alt+s f`
flattens nested containers into one row.

**Fullscreen** (`alt+f`) is tatami's, not macOS's: the window fills the
monitor's visible area, the rest of the workspace stays laid out behind
it, and `alt+f` again puts it back. Focus keys still work while a window
is fullscreen; the newly focused tile is raised over it. macOS's own
green-button fullscreen takes the window out of tatami's hands until it
leaves that mode; its pane closes behind it. From such a window a
direction key goes back to its workspace's tiles, and showing that
same workspace again (`alt+o`, `tatami workspace <name>`) brings the
desktop back. Switching to another workspace and back brings the
fullscreen window back, and moving it to another workspace
(`move-node-to-workspace <name>`, `⇧Enter` in `alt+o`) takes it out of
fullscreen and onto that workspace as a tile. Restoring a profile, docking and undocking do the same for
every fullscreen window: each comes back to the desktop as a tile in
the pane it was saved with (a fullscreen window is saved as a tile of
its workspace), and the app's own fullscreen key puts it back. A window that is hidden
(Cmd-H, or put away by its app without closing, as Teams does) gives
up its pane within a few seconds and gets it back when shown again.

**Float** (`alt+t`) takes a window out of the tree where it is; `alt+t`
again tiles it back beside the focused tile.

## Workspaces and monitors

Each monitor starts with one workspace, called `1`, `2`… left to right.
More are made by hand and named; you never get ten you did not ask for.
A workspace lives on one monitor, and its name is unique across the
desk: there is one `web`, wherever it is.

**Make one.** `alt+shift+n` (or `alt+w` `c`, or the menu bar's **New
workspace…**) makes a workspace on the monitor under the pointer and
shows it, empty, and the sheet asks its name:

```
Name workspace 3: web▏                       Enter  name it  ·  Esc  leave it
  on DELL U2720Q: one word, no two workspaces alike (space types -); Esc keeps 3
```

A name is one word: letters, digits, `-`, `_` (a space types `-`). A name
another workspace has, or one that cannot be a name (`next`, `prev`, one
starting with `-`), is said on the sheet, which stays for another try;
`Esc` keeps the number it was given. From a shell, `tatami workspace-new
web` makes it with that name at once.

**Rename, delete.** `alt+w` `r` (**Rename workspace…**) asks a new name
for the workspace the monitor shows; `ctrl+r` (or `=`) on the overview
renames the highlighted one. `alt+w` `d` deletes the one shown, `ctrl+d`
(or `-`) on the overview the highlighted one, but only when it is empty:
a workspace with windows
is refused ("web has 2 windows; move or close them first"), and so is a
monitor's only workspace. Deleting the one shown puts its monitor back
on the workspace it showed before. From a shell:

```sh
tatami rename-workspace web             # the one shown on this monitor
tatami rename-workspace 3 web           # any, by its name
tatami delete-workspace notes           # an empty one
tatami list-workspaces --all            # name monitor=N windows=N visible kept
```

**Name a monitor.** A monitor shows under its own name (`DELL U2720Q`,
`Built-in Retina Display`) until you give it one: `ctrl+r` (or `=`) on
its header in the overview asks for it on the sheet (up to 32 letters,
digits, spaces, `-` or `_`; a name another monitor has is refused there;
`Enter` on nothing gives it its own name back). The name is used
wherever the monitor is named: the overview, the menu bar's menu, the
naming prompts ("on Desk left"), `list-monitors`, and `list-workspaces
--json` as `monitor_given_name` beside the own `monitor_name`
(`given_name` beside `name` in `list-monitors --json`). It is kept by
the monitor's uuid in `monitor-names.json` in the state folder, so it
survives a restart and an unplug: the monitor has it again when it is
plugged back in. Two monitors of one model that report the same uuid
are told apart left to right (`<uuid>#2`), so each can be named, but if
they swap places their names swap too. From a shell:

```sh
tatami rename-monitor                       # asks on the sheet, for the focused monitor
tatami rename-monitor "Desk left"           # the focused monitor
tatami rename-monitor 2 "Desk right"        # by its number (list-monitors), uuid or name
tatami rename-monitor "Desk right" ""       # its own name back
```

A workspace you made or named stays, empty or not, until you delete it
(`kept` in the listing). One tatami made on its own (a monitor's first
before you name it, a spread, `own-workspace`, a `tatami workspace
<new name>` from a script) is forgotten once it is empty: shown, its
monitor shows another as soon as its last window goes (see [Each
program in its own workspace](#each-program-in-its-own-workspace)).

**Switch.** By name, on the overview (`alt+o`, see [Seeing what is
where](#seeing-what-is-where)) or in Pluck's Windows list: there are no
`alt+1`…`alt+9`. `alt+tab` goes back to the previous workspace, `alt+w`
`h`/`l` walk the workspaces of the monitor under the pointer, and
`tatami workspace web` shows `web` on its own monitor, the pointer
coming along, wherever you ran it from.

A config of your own that still binds `workspace 3` (as the old preset
did) keeps working and means what it says: the workspace called `3`. A
layout from before named workspaces keeps its numbered workspaces under
their numbers (below), so such a key still reaches them; when no
workspace is called `3`, it makes one on this monitor that goes again
when you leave it empty.

**Send a window to one.** `alt+shift+m` asks where the focused window
goes, on the sheet under the pointer:

```
move Google Chrome to workspace: web▏          ↑↓ Enter  move  ·  Esc  cancel
    ▶ new workspace web on Built-in Retina Display

      1  Built-in Retina Display
        webdev
```

Type a name. One no workspace has heads the list and `Enter` makes it,
kept and on the window's monitor, as `alt+shift+n` would, and moves the
window there; `↓` picks one of the workspaces listed instead (they
narrow to those whose name has what you typed in it). Either way you go
along: the workspace is shown and the window keeps the focus. `Esc`
cancels; a name that cannot be one (`next`, a `;`) is said on the first
line. `⇧Enter` on a window in `alt+o` is the same list from the
outline: the window goes without you, the list stays open with the
highlight on the window in its new place, and `Esc` goes back to the
outline. From a shell or a binding: `move-node-to-workspace --create
[--focus-follows-window] [name]` (no name asks on the sheet), or
AeroSpace's `move-node-to-workspace web`, which makes a `web` that goes
again when left empty.

**Or to one of its own, no name asked.** `alt+shift+w`
(`move-node-to-own-workspace`) puts the focused window alone on a
workspace named after its app, found exactly as `new_window =
"own-workspace"` finds one for a program's first window: an empty
workspace called `chrome` (one you made, on any monitor) takes it;
else a new `chrome`, then `chrome-2` for a second Chrome window sent
the same way, made on the monitor the window is on (not the one under
the pointer). The workspace is shown on its monitor at once with the
window focused and filling it, and the workspace it left is laid out
again; if that one is left empty it goes as any emptied workspace does.
A new workspace is not kept: when the window closes it goes and the
monitor shows the one before. A floating window is tiled on the way,
since the point is to see it whole (`alt+t` floats it again); one
already alone on its workspace is tiled where it is. Any other window
already alone on its workspace stays where it is, and the menu bar says
so. A window in Tatami's fullscreen becomes the workspace's one tile,
and one in the app's own fullscreen is asked out of it and lands there
as a tile, as `move-node-to-workspace` takes them; if it will not leave
fullscreen, nothing moves and no workspace is left behind. In `alt+o`,
`ctrl+o` does the same for the highlighted window without following
it.

**Tie an app to a workspace.** A rule sends every new window of an app
to a workspace by name, without taking you there:

```toml
[[rules]]
app_id = "com.google.Chrome"   # Linux: app_id = "Google-chrome"
workspace = "web"
```

The window waits, parked with `web`, until you go there; if `web` is on
show, it tiles in at once. With no workspace called `web` yet, the
first such window makes it, on the monitor the window opened on, kept
as one you made (it stays when the app quits, and no spread splits it),
just as quietly. A window that was already open when tatami started is
not "a new window": it stays where it is. `app_id` is the bundle id on macOS (`tatami list-apps` lists
them) and the `WM_CLASS` class on Linux (`xprop WM_CLASS`, the second
word); `app_name_regex` and `title_regex` match too (see [Configuration
recipes](#configuration-recipes)). If the app itself brings its new
window to the front (you opened it from inside Chrome), its workspace is
shown, as for any hidden window, so the keyboard is never on a window
you cannot see. A start or a restore puts a window its saved layout has
no slot for into its rule's workspace too.

**By plain name.** `app = "chrome"` in a rule names the app in plain
words instead of a bundle id: the words are matched against the app's
name as whole words in any case (`chrome` is Google Chrome, not
Chromium; `zoom` is `zoom.us`), or against its bundle id. `follow =
true` in a rule takes you along: the workspace is shown, on whichever
monitor it is, and the new window has the focus. For the common case,
"zoom on a zoom workspace, chrome on chrome", there is a list:

```toml
[workspaces]
app_workspaces = ["zoom", "chrome", "ermine"]
```

Each app's first window makes a workspace named after its entry, kept
as one you made, and its later windows tile in beside it. A `[[rules]]`
entry for the same app wins over the list. Then `alt+w` and an arrow
carries the workspace on show to the monitor that way.

**From a shell, or from the list.** `tatami rule add zoom` adds `zoom`
to `app_workspaces`; `tatami rule add chrome --workspace web --follow`
writes a `[[rules]]` block; adding an app again replaces its rule, and
`tatami rule remove zoom` takes it out. They edit `config.toml` in
place with its comments kept, check the result with the parser the
daemon uses before writing it, and replace the file in one step; a
config that does not parse is left alone (the command says so). The
daemon picks the change up as for any edit. `tatami rule list` shows
the rules with the running apps each one matches, and says when a name
matches two (`chrome` with Chrome Canary running too; a longer name
picks one). In `alt+o`, `ctrl+p` on a window does `rule add` for its
app and the workspace it is on.

Hidden workspaces keep their windows **parked** one point inside their
own monitor's edge, in a corner no neighbouring monitor touches, so they
never show on another display. Clicking such a window in the Dock or
Cmd-Tabbing to it switches to its workspace. Quitting tatami, a
SIGTERM, or the next start after a crash puts every parked window back.

`alt+w` `n`/`p` moves focus to the next/previous monitor (left-to-right
order), and `alt+h/j/k/l` past the edge of a monitor crosses to the one
in that direction. Either way the pointer comes along, so the next chord
acts on the monitor you just reached (`mouse_follows_focus = false`
under `[general]` turns that off, at which point the keys and the pointer
rule disagree). `alt+w` `m` carries the whole visible workspace, name
and all, to the next monitor; `alt+w` and an arrow carries it to the
monitor that way. `alt+m` `H`…`L` move one tile onto the
monitor in that direction.

Unplug a monitor and the layout you had is filed under that set of
monitors (a **desk**, see "Layouts that survive a restart"); a dock
that lights its monitors one by one counts once, after they have been
still for two seconds. Its
workspaces move onto the leftmost remaining monitor meanwhile, whole:
same names, same windows, hidden there (names are unique, so nothing
merges), and the one holding the window you were in is shown. If the
smaller desk has a saved layout of its own, it is then applied. Swap one
dock for another and the monitors pair up left to right: work's left
monitor's workspaces land on home's left one, which shows what the left
one showed. On a desk never saved, with `new_window = "ask"` (the
default) or `"own-workspace"`, every app in a workspace tatami made
gets a workspace to itself with its windows tiled together, the way
macOS groups windows by app; your named workspaces are left as they
are. Plug the monitor back in and the filed layout returns, every
workspace back on its own monitor by name.

A workspace you made or named that is **empty** belongs to the desk it
was made on: unplug at work and the empty `notes` you made there does
not come home with you; it stays in work's desk file and is back when
you dock there again. One with a window in it comes along with the
window. Workspaces the config names (`persistent`, `app_workspaces`, a
rule's) are the same on every desk. The first time you arrive at a desk
never saved, you see only the workspaces your windows are in. A
restart, a hot swap or a lock on the same monitors keeps everything.
Monitors are identified by their hardware UUID, so this survives a
reboot.

**Locking the screen** (macOS) changes nothing. While the screen is
locked or the Mac or its displays sleep, and for 5 seconds after they
come back, tatami acts on no monitor change (a docked monitor going dark
and coming back is not an unplug), switches to no workspace because an
app brought its window forward, and does not turn one window each on.
Then it reads the monitors once: the same ones as before the lock, and
each shows what it showed then, with the focus back on the window that
had it; different ones (undocked while asleep), and it acts on them as
on any unplug. Pressing a tatami key ends the wait at once. The log
(`~/.local/state/tatami/log/`) has a `session:` line for
each step.

AeroSpace's model, one shared pool of workspaces each pinned to a
monitor, is `model = "shared"` under `[workspaces]`; `summon-workspace`
and `monitor-force-assignment` work as there. Changing the model needs a
restart.

## The mouse

On Linux, with Alt (the leader) held, the left button drags a window and
the right button resizes it from its bottom-right corner, as in dwm. A
floating window stays where it is put; a tile dropped over another swaps
with it or snaps back.

- **Drag a tile onto another monitor** and it moves to that monitor's
  visible workspace when you let go.
- **Drag a tile over another tile** on the same monitor and the two swap.
- Drag it anywhere else, or resize it by its edges, and it snaps back.
- Floating windows go wherever you put them. Put one on another monitor
  and it belongs to that monitor's workspace from then on, so it hides
  and shows with that monitor, not the one it was floated on.

tatami decides 200 ms after the last move event, so a drag is never
fought mid-way.

## The key sheet

Help is a drill-down: one line, then a topic's line, then every key.
Nothing on it is ever cut: what does not fit the screen's width goes on
a next page, and the line says so (`... 1/3`).

**Hold Alt** alone and after 300 ms one line opens along the bottom of
the monitor under the pointer: the modes first, then the overview, then
the topics (on a wide screen; a narrow one pages it):

```
alt+m move  alt+r resize  alt+s service  alt+w workspaces  alt+o overview  windows  layout  workspaces  more  modes  alt+] next  alt+/ keys
```

Still holding Alt, `]` steps to the next line: the topics one by one
(`windows:  alt+h/j/k/l focus  alt+shift+h/j/k/l move  alt+shift+arrows move  ... 1/3`),
then each mode's keys; `[` steps back, and past the start goes round to
the last. `alt+]` and `alt+[` do this only while the line is up and only
because nothing is bound to them: every bound chord does what it always
did, the line up or not, and with the line gone they are the app's
again. (Bind both and the line steps with `alt+.`/`alt+,`, then
`alt+'`/`alt+;`; with all six bound it does not step.)

Press a mode's chord and pause, and the line is that mode's keys:

```
move:  h/j/k/l move  H/J/K/L to monitor  n swap next  Esc back  alt+/ keys
workspaces:  c new workspace  l/h next/previous workspace  r rename  d delete  ... 1/3  tab more  Esc back  alt+/ keys
```

`Tab` steps a mode's pages and `⇧Tab` goes back (`]` and `[` when the
mode binds Tab itself). A chord typed at speed never sees any
of it; once open the line follows you deeper and closes when the chord
resolves, Alt is released, or `Esc`. `which_key_delay_ms` under
`[general]` changes the delay (0 opens at once).

**`alt+/`** (or `tatami keys`) opens the **key help**, the layout every
klugutils product shares: the topics down the left with their counts,
the keys of one topic beside them. It opens on **Here**, the topic you
are in: a mode's keys from inside a mode, the overview's keys from the
overview (the overview is put away), the chooser's from the chooser,
else the everyday keys. The topics:

- **Type**: what you can type (this help's filter, the overview's `/`
  search, `tatami <command>`, `tatami keys`)
- **windows**, **layout**, **workspaces**, **monitors** (when something
  is bound there), **more**: the direct chords, in plain words
- **modes**: each mode as one line with its count (`alt+m  move: 9 keys`)
- one topic per mode (`alt+m  move`, `alt+w  workspaces`, …)
- **alt+o  overview**, **chooser**: their own keys, from the same tables
  the overview and the chooser act on
- **own workspace**, **rules**, **in a terminal**: how a program gets a
  workspace, and the commands with no key

`←`/`→` (or `↑`/`↓`, `Tab`/`⇧Tab`) switch topic. Typing filters every topic at
once, the modes' and the overview's included (every word must match:
`move mon` finds the move mode's `H/J/K/L`), each hit under its topic;
a mode's name lists its keys. Backspace edits; `Esc` clears the text, a
second `Esc` closes; any Alt chord closes it and runs as usual. It is
built from the keymap when it opens, so it lists what is bound, your
changes included.

**`tatami keys`** with a query or a format prints the same thing in a
terminal, from the config file (its `[keys]` changes applied), without
the daemon:

```sh
tatami keys                 # bare: open the key help on screen
tatami keys flatten         # the keys whose words match
tatami keys --json          # every key: keys, what, topic, section (Pluck reads this)
tatami keys --tsv rename    # the same as tab-separated lines, with a header
```

## The info sheet

`alt+i` (`tatami info`) runs the command under `[info] command` and
shows what it prints on the sheet, until any key; tatami collects no
statistics itself. `scripts/sysinfo.sh` is a starting point for Linux:
copy it somewhere and point the config at it.

```toml
[info]
command = "~/.local/share/tatami/sysinfo.sh"
refresh_ms = 1000     # run it again this often while the sheet is open (0: once)
```

The command prints one row per line, `label<TAB>value`, and may add a
third field, `label<TAB>value<TAB>hint`. On Linux the sheet sorts the
rows out like this:

```
  megabox                      Saturday 5 December   19:52
  up 18 days

  CPU    ████████░░░░░░░░░░░░░░░░  34%  ·  52°C  ·  load 0.4 0.3 0.2
         ▁▂▂▃▅▇▅▃▂▂▁▁▂▃▃▂▁▁▂▄▆▄▂▁  last minute

  RAM    ██████████████░░░░░░░░░░  18.2 / 31.3 GiB
         ▃▃▃▃▄▄▄▄▄▄▅▅▅▅▅▅▅▅▅▅▅▅▅▅  last minute

  DISK   █████████████████░░░░░░░  412G / 580G  (71%)
  VOLUME ████████████░░░░░░░░░░░░  50%  muted

  enp5s0   192.168.1.24            podman   1 running
```

- **The header.** A row labelled `host` goes top left: the part before
  the first `·` is the name, the rest goes under it (`up 18 days`), as
  does an `uptime` row. A `time`, `date` or `clock` row goes top right.
- **Bars.** A value with a "used / total" pair in it, or else a
  percentage, is drawn as a bar (filled rectangles, not characters) with
  the value as printed beside it. The first pair counts: `18.2 / 31.3
  GiB`, `412G / 580G`, `2100 / 8000 MiB`, `1.5GiB/3072MiB`; units are
  optional, may differ on the two sides (`512M / 2G` is a quarter), and
  a side without one takes the other's. `K`, `M`, `G`, `T` and `KiB`…
  `TiB` are powers of 1024, `KB`…`TB` of 1000. Otherwise the first `N%`
  counts (`34%  ·  52°C`). Past full is drawn full. A bar is the
  accent colour, amber from 75 %, red from 90 %. Addresses, dates and
  versions (`192.168.1.24/24`, `12/05/2026`, `v1.2.3`) are not pairs.
- **History.** Rows labelled `cpu` or `ram` (any case) get a line under
  their bar of their last 60 values, newest on the right, each in its
  own level's colour. It is kept only while the sheet is open, and
  starts over each time it opens.
- **Plain rows.** Everything else, a line without a tab included, goes
  at the bottom as `label  value`, in two columns when two fit.

A hint overrides the guess: `bar` (a bar, no history), `history` (a
bar with a history line, any label), `plain` (text, even if it has a
percentage; a `host` or `time` row with a hint is an ordinary row). A
`bar` or `history` row whose value has nothing to measure is a plain
row. Any other hint is ignored.

While the sheet is open the command runs again `refresh_ms` after the
last run started (and never sooner than a quarter of a second after it
answered); while it is closed it never runs. There is one run at a
time: opening the sheet again while a slow run is out waits for that
run's answer. A run that takes over 5 s is killed, and the sheet says
so in one line. Whatever the command does, the sheet shows what it can:
at most 64 rows and 64 KB are read, long lines are cut, a command that
fails without printing anything shows its exit status and the first
line it wrote to stderr, one that prints nothing or prints binary
noise says so in one line.

On macOS the sheet shows the same rows as text, `label  value`, one per
line.

## The menu bar item

The grid icon shows the visible workspace of the monitor under the
pointer and the active mode (`[2] RESIZE`). Its menu lists every
monitor's workspaces (the visible one checked, the focused monitor
marked) to switch with a click, and the service actions: show keys,
balance, flatten, tiling on/off, the profiles (see "Layouts that
survive a restart"), reload config, edit config, start at login (checked
when the launchd agent is installed),
hot-swap to the installed build, quit. `enable toggle` (`alt+s e`) stops
managing without quitting: every window is un-parked and left alone
until you turn it back on. "Edit config…" (`tatami edit-config`) opens
`config.toml` in TextEdit, or in whatever `editor` under `[general]`
names (`"code"`, `"zed"`); when there is no file yet it first writes the
template, every option at its default with a comment, so there is
always something to edit.

## Seeing what is where

`alt+o` opens the desk on the main display (`overview_monitor` under
`[general]` changes that: `pointer`, `focused`, a monitor number counted
left to right, or part of a monitor's name), keyboard first. It is an
outline: one header per monitor, left to right (the monitor you're on
marked `◆`), and under each its workspaces by name, the one it shows
starred. The monitor you're on opens expanded (`▾`): under each
workspace, one line per window with a letter (`~` marks a floating
one). The others are collapsed (`▸`): their workspaces with the
programs on each (`Google Chrome ×2, Plyterm`). Workspaces with
windows come first; an empty one is listed after them, dimmed and
marked `(empty)`. The list follows windows as they come and go while
it is up, and so does the outline. The sheet is a list, not a legend:
its last line is the few keys you need (`↑↓ move  Enter go  / search
? keys  Esc close`), `?` adds every key of the overview under the list,
and again hides them; `alt+/` puts the overview away and opens the key
help on the overview's keys. The `?` list and what the keys do are one
table, so the list cannot say a key does something it does not.

```
desk                    ↑↓ move  Enter go  / search  ? keys  Esc close
▸    1  Built-in Retina Display  (1)
       mail *  Mail
       notes  (empty)

▾    2  DELL U2720Q ◆
       code *
a      ▶ Code — main.rs — tatami
b        Ghostty — ~/src
       web
c        Google Chrome — Pull requests
d        Google Chrome — Docs
```

- `↑`/`↓` move the highlight over headers, workspaces and windows; it
  starts on the window you're in. What the highlight is on is outlined
  on the desk itself, the way Displays settings marks the display you
  pick: a header or a workspace outlines its monitor, a window is
  outlined where it stands. Rest on a workspace or a window and, after a
  moment, you see it: its monitor switches to that workspace if it was
  hidden, and a window comes to the front if something covered it (a
  floating window behind a tile). A peek: nothing is focused, and closing
  the overview without picking puts the monitor back on what it was
  showing and the front window back in front.
- `Enter` on a workspace shows it on its monitor and focuses what it had
  focused; the pointer goes there. This, and Pluck's list, is how you
  switch workspaces.
- `→` shows the highlighted monitor's windows, `←` hides them (from one
  of its workspaces or windows too, landing on the header); `Enter` on a
  header toggles it. `1`…`9` expand monitor N and jump to it.
- `ctrl+n` makes a workspace on the highlighted monitor (or the
  highlighted workspace's or window's) and asks its name; `ctrl+r`
  renames the highlighted workspace (or the highlighted window's), or on
  a monitor's header names the monitor; `ctrl+d` deletes the highlighted
  workspace when it is empty (else the menu bar says why). The footer
  says so. They are ctrl chords because every plain letter but `q` is a
  window's letter wherever the highlight is (and text while searching,
  where the ctrl chords still work). `+`, `=` and `-` do the same
  outside a search, as in 1.11.0.
- `q` closes the highlighted window (no window gets `q` as its letter;
  while searching, where `q` is text, `⇧⌫` closes). Hold shift to send
  it, the way the chords send the focused one: `⇧←`/`⇧→` to the monitor
  beside (its visible workspace), `⇧Enter` to a workspace picked by name:
  the list becomes the workspaces (the window's own marked `(here)`),
  typing narrows them, `↑`/`↓` pick, `Enter` moves the window there, and
  a name no workspace has makes one on the window's monitor (`Esc` goes
  back). The window is not followed: the list stays open, the monitor it
  went to expanded, the highlight on the window in its new place, and the
  peek shows it there. `ctrl+o` sends the highlighted window alone to a
  workspace named after its app (`alt+shift+w`'s), the same way.
- `Enter` on a window focuses it; **or press a window's letter**. Either
  way the window is focused wherever it is: its workspace is switched to
  and the pointer moves to its monitor.
- `/` (or space) starts a search over every monitor, collapsed or not:
  type, and the list narrows to windows whose app, title, workspace or
  monitor contains the text, under their workspace; a workspace whose
  name contains it is a line of its own to pick. `↑`/`↓` and `Enter`
  work the same, Backspace edits (past an empty search you're back to
  the outline).
- The same search looks through your keys. Below the windows a `keys`
  section lists every binding whose chord, command or mode starts a word
  with the text: `swap` finds `alt+s u  hot-swap`, `resize` the `alt+r`
  mode and each key inside it, `h` everything on the `h` key. A key
  inside a mode is shown as you would press it (`alt+s u`). `Enter` on a
  key row runs the binding as if you had pressed it (a mode opener enters
  the mode). It is the command palette for the chord you forgot; `alt+/`
  is the key help for browsing them.
- `Esc` or `alt+o` closes; any other chord closes it and runs as usual.

Lines and headers can also be clicked, but nothing needs the mouse. This is
also the app switcher for windows Cmd-tab cannot reach (plyterm, after
it re-execs itself, is absent from macOS's app list). The menu bar item's
menu lists the same workspaces with window counts.

From a shell:

```sh
tatami list-monitors              # index, uuid, name, frame, the name you gave it, which is focused
tatami list-workspaces --all      # per monitor: name, window count, visible, focused, kept
tatami list-windows --all         # every window: handle, app, title, workspace, frame
tatami list-windows --all --json  # the same with monitor, kind, focus
```

## Windows that won't tile

Some windows cannot fill a tile and tatami floats them:

- windows that say they are dialogs: modal, or fixed-size with the
  zoom button greyed out (a reminder, a permissions prompt, a settings
  window that calls itself a standard window). A rule that names the
  window overrides this: `float = false` in it keeps the window a tile;
- System Settings, Calculator, Archive Utility, Installer, Digital
  Color Meter and any browser's Picture in Picture window, by built-in
  rules (your own `[[rules]]` are checked first and win);
- dialogs and sheets by subrole, which are never adopted unless a rule
  names them.

Apps with a **minimum width** (many Electron apps, Teams, Zoom,
Finder, browsers at narrow widths) do tile, but never below that width.
Tiles do not overlap: a tile with a minimum keeps it and its neighbours
share what is left, each down to its own minimum; in a master layout
the master and the stack each keep theirs. Your resizes always win: a
tile you grew keeps its size first and the others give way. Only when
the minimums alone do not fit the monitor do tiles overlap, with the
focused tile on top and everything still on screen. Four such apps side
by side on a 1920 px monitor overlap from the start: pair two of them
with `alt+e`, or move one to another workspace. A meeting window, a
pop-out or a compose window is a tile like any other; `alt+t` floats
it.

Apps with a **maximum size** (Tailscale's window, some settings
panes) are never asked to grow past it: the window sits in the top-left
corner of its tile and its neighbours take the width it cannot use.

A tile whose app refuses a size is logged (`window refuses its frame`)
and its minimum or maximum is remembered for as long as the window is
open, so the layout settles once and stays settled. A window that did
not move at all while it was new (an app still launching) is asked once
more half a minute later. Drag such a window to a size its app allows
and what was remembered is forgotten. An app that resizes its own tile is put back in its
slot (within three seconds when it sends no event), and only a drag
with the mouse button held swaps two tiles.

## Layouts that survive a restart

The tree of every workspace on every monitor is saved to
`state.json` in the state folder (`tatami paths`) a second after the last change, every
five seconds when something changed, and on quit. It is plain JSON,
readable and hand-editable.

On start, tatami maps the saved monitors to the live ones by UUID, puts
each window it recognises (same app, then by title) back into its slot,
and relaunches apps that are missing, slotting their windows in as they
appear. Unmatched windows take a normal slot; empty slots are dropped
after `restore.timeout_s`. `restore.launch_apps = false` turns off the
relaunching; `restore.ignore` lists bundle ids never to relaunch.

### Profiles

A profile is a named layout. The menu bar item lists them under
**Profiles**: the ones you named, then the **Automatic** submenu (below).
Picking any applies its layout to the
monitors present. **Save profile…** asks for the name on the sheet:
type it (letters, digits, `-`, `_`), `Enter` saves the live layout
under it (a profile of that name is replaced), `Esc` cancels.
**Delete profile** lists them to remove. From a shell:

```sh
tatami profile save work          # ~/.local/state/tatami/profiles/work.json
tatami profile list
tatami profile restore work       # re-slot live windows, launch what is missing
tatami profile delete work
```

`alt+s c` saves one named by the time. (`checkpoint` still works as the
old name of the command; the files moved from `checkpoints/` to
`profiles/` on first start.)

**Automatic profiles.** Every 15 minutes tatami saves the layout as a
profile of its own, when it changed since the last one, so a mess (an
unplug, a restore you did not want) can be undone. They are named by
the time in UTC, `auto/2026-12-04-2015`, kept in `profiles/auto/`, and
listed in the menu's **Automatic** submenu (`automatic, 2026-12-04 20:15
UTC`) and after the named ones in `tatami profile list`. The newest 8
are kept; a profile you named is never deleted to make room, and `auto/`
is not a name you can save under. Restore one like any other:

```sh
tatami profile list               # named ones, then auto/… (automatic, <time> UTC)
tatami profile restore auto/2026-12-04-2015
```

```toml
[profiles]
auto_every_min = 15   # 0 turns them off
auto_keep = 8
```

### Desks: two monitors at work, three at home

A **desk** is the set of monitors connected right now, and each desk
keeps its own layout in `~/.local/state/tatami/desks/<id>.json`. The
file is written along with every save, so it is always the latest
arrangement for that set. Unplug a monitor (or dock elsewhere) and two
things happen: the layout you just left is filed under its desk (if it
has a file already, or you were on it for at least a minute: a lead
plugged in a moment after the dock leaves nothing behind), and if
the desk you are now on was ever saved, its layout is applied to the
windows that exist. A desk not seen for thirty days is forgotten. Coming home puts the home arrangement back; going to
work puts the work one back. Nothing is launched by a desk switch, so an
app you quit at work is not brought back by plugging in at home; the
daemon's start-up restore still relaunches as before. At start-up, if
the monitors present are not the ones `state.json` was saved on but
their desk has a file, that file is restored instead.

**Fewer monitors.** A monitor that leaves hands its workspaces to the
one that stays, whole: same names, same windows (names are unique, so
nothing merges). A big monitor's row of tiles would then be squeezed onto
the laptop's small screen, so where tiles arrived, each tile of a
workspace tatami made on its own gets a workspace of its own instead;
the tile focused in each workspace stays where it is. When there are
more tiles than free workspaces each app gets one, its windows tiled
together, and past the last workspace the rest share the visible one. A
workspace you made or named is never split up or filled this way (all
of Chrome stays in `web`). Floating windows stay, and the focused
window's workspace is the one shown. If the laptop's desk was saved, its
layout is then restored: the windows it knows take their slots, a window
in a workspace you named stays there, and the other windows opened
since go to free workspaces the same way. Swapping one monitor for
another, plugging more in, and locking the screen spread nothing. `tatami desk spread` does the same by
hand for the monitor you are on (no key by default; bind
`desk spread` if you want one). To keep the plain fold:

```toml
[desks]
fewer_monitors = "keep"   # default "spread"
```

With `"keep"` and `new_window = "ask"` or `"own-workspace"`, a desk never saved
gives every app of the workspaces tatami made a workspace of its own on
the monitor its windows landed on, the windows tiled together there;
with `"tile"` every workspace stays as it arrived. The arrangement you
then build is the one filed for that desk from then on.

A layout saved before named workspaces (1.10.0 and older: `state.json`,
a desk, a profile, an automatic one) loads as it is, nothing on disk
rewritten: each monitor had its own `1`…`9` then, so a workspace with
windows keeps its number as its name, one another monitor already used
gets the lowest number none of them has (a word gets `-2`), and empty
ones are left out unless the monitor showed it.

A desk file that will not load is renamed `<id>.corrupt.json` (or
`<id>.corrupt-2.json`, never over an earlier one) the first time that
desk is used, kept for thirty days for you to look at, and otherwise
ignored.

A desk or profile saved as plain rows of tiles, as everything was
before the dwm default, comes back as master and stack when your
default is a master layout; nested arrangements are restored as saved.

Desks switch by themselves and are not listed in the menu bar item,
whose **Profiles** section holds the layouts you saved by name and the
automatic ones.
From a shell (a desk restored onto fewer monitors maps by uuid, then
name, then size):

```sh
tatami desk list                  # id, name (monitors left to right), when saved; * = present
tatami desk save                  # file the live layout as this desk's now (saves do this anyway)
tatami desk restore <id>          # apply a desk's layout to the monitors present
tatami desk delete <id>
tatami desk spread                # this monitor's tiles one per workspace (by app when too many)
```

## Configuration recipes

`~/.klugutils/data/tatami/config/config.toml` (`tatami paths` prints
it), hot-reloaded on save (also `alt+s r` or `tatami reload-config`).
Every key is optional. `tatami config-template` prints the whole file
with every option at its default and a comment each; the installer seeds
a missing config with it and "Edit config…" writes it before opening the
editor. Your `config.toml` is never rewritten after that, so an option a
later version adds is not in it: `config.example.toml` beside it is the
template of the version installed under a two-line header, rewritten by
the installer and by tatamid at start whenever it differs (`tatami
config-template --example` prints it). Copy lines from it; edits to it
are lost.

Change the gaps and the default layout:

```toml
[gaps]
inner = 12
outer = { top = 12, bottom = 12, left = 12, right = 12 }

[layout]
default = "v_tiles"
```

Float an app, send another to a workspace by name, leave a third alone:

```toml
[[rules]]
app_id = "com.apple.MobileSMS"
float = true

[[rules]]
app_id = "com.tinyspeck.slackmacgap"   # Linux: the WM_CLASS class, "Slack"
workspace = "chat"                     # a workspace you made and named; none: the window stays put

[[rules]]
app_name_regex = "zoom.us"      # case-insensitive substring; ^ and $ anchor
ignore = true
```

Rebind a chord, add one, remove one, add to a mode:

```toml
[keys]
preset = "tatami"
"alt+enter" = "exec-and-forget open -a Ghostty"
"alt+shift+q" = "close"
"alt+a" = []                    # unbind

[keys.modes.resize]
"x" = ["balance-sizes", "normal"]   # one-shot inside the sticky mode
```

A whole preset of your own: `tatami keymap > ~/.config/tatami/keymaps/mine.toml`,
edit it, set `preset = "mine"`. A file can start from another with
`extends = "tatami"`. Commands are AeroSpace's names
(`focus left`, `move-node-to-workspace web`, `layout accordion`), chained
with `;` or as a list; a list ending in `"normal"` leaves the mode.

Use Ctrl+Alt as the leader instead of Alt, keep the pointer where it is
when keys cross monitors, and open the overview on the big external
display rather than the laptop's (which macOS calls the main one while
the lid is open):

```toml
[general]
leader = "ctrl+alt"
mouse_follows_focus = false
overview_monitor = "CQ32G4"     # or "pointer", "focused", or a number (left to right)
```

What tatami calls the workspaces it makes on its own (a monitor's first,
a spread, `own-workspace`), in this order before plain numbers, and
names kept even when tatami made them (a workspace you make or name is
kept anyway):

```toml
[workspaces]
names = ["main", "side"]
persistent = ["scratch"]
new_window = "tile"          # default "ask": each program in its own workspace, and a chooser; or "own-workspace"
one_window_each = "always"   # default "laptop": a workspace per new window, named after its app, while the laptop screen is alone; "never"
```

A `config.toml` from before named workspaces may still say `names = ["1",
"2", …, "9"]`: harmless, it only names what tatami makes, and `alt+w`
`h`/`l` walk the workspaces a monitor has.

## The CLI and scripting

Any command you can bind, you can run:

```sh
tatami focus left
tatami workspace web
tatami workspace-new chat
tatami move-node-to-monitor right --focus-follows-window
tatami layout tiles horizontal vertical
tatami list-windows --all --json
tatami list-workspaces --all
tatami list-monitors
tatami list-modes
```

Events as JSON lines, for a status bar or a script:

```sh
tatami subscribe workspace focus mode     # or --all
# {"event":"workspace_changed","monitor":"<uuid>","workspace":"3","prev":"1"}
```

A subscription lasts as long as its reader keeps reading. One that stops
(a bar that hung) is closed once 512 events are waiting for it, so the
daemon never holds more for it than that; the daemon's log says so. The
stream then ends cleanly and `tatami subscribe` exits 0, as it does when
the daemon quits or swaps. Something that should keep listening runs it
in a loop:

```sh
while :; do tatami subscribe workspace focus; sleep 1; done | my-bar
```

The daemon listens on a Unix socket (`$XDG_RUNTIME_DIR/tatami/sock`, else
`~/.klugutils/data/tatami/run/sock`; `tatami socket-path` prints it). Frames are a
4-byte little-endian length and a JSON body:
`{"id":1,"args":["focus","left"],"protocol":1}` →
`{"id":1,"ok":true,"stdout":"..."}`. A client built against another
protocol version gets an error naming both; the daemon never restarts
itself over it. A connection may carry several requests, but one silent
for 60 seconds is closed; at most 64 connections are served at once.

## Diagnostics

```sh
tatami ping                 # alive, trusted, window and workspace counts
tatami doctor               # socket, process, other window managers, Spaces setting
tatami service status
tatami paths                # where the config, state, log and socket are
tail -f "$(tatami paths | sed -n 's/^log  *//p')"
cargo run -p tatami-platform --example probe -- windows     # what Accessibility reports, per app
```

- **Keys do nothing at all.** `tatami ping` says `Accessibility NOT
  granted`: switch Tatami on in System Settings → Privacy & Security →
  Accessibility (`tatamid` before 1.10.0); the daemon notices by itself,
  and if it still says NOT granted with the switch on, `klug privacy fix
  tatami` (or `tatami service restart`) restarts it so it asks again. Nothing in the log at all: the daemon isn't running;
  `tatami service status`, then `tatami service start`.
- **A key does nothing in one place.** Watch the menu bar: a failed
  chord shows its reason there for 2.5 s (`no window to the left`, `the
  focused window is not tiled`).
- **The sheet or a chord acts on the wrong monitor.** It acts on the
  monitor under the pointer, by design. macOS cannot be trusted about
  focus here: it keeps a stale record (pid −1) for an app that re-exec'd
  itself, such as plyterm, lists utility panels as frontmost, and its
  system-wide focused-application query fails outright on some desks.
  tatami finds apps through the window server and listens to each app's
  own activation notification instead.
- **A window is tiled that shouldn't be, or the row won't split
  evenly.** `tatami list-windows --all --json` shows each window's
  `kind`; add a `[[rules]]` entry with `float = true`. A row with a
  fixed-width app in it can never be equal.
- **Windows are off-screen after a crash.** Start tatami: the next start
  un-parks strays. Without tatami, drag them back from Mission Control.
- **"another tatamid is listening"**: a second copy; `tatami quit` the
  first or `tatami service restart`.

## Uninstalling

```sh
tatami service uninstall
rm ~/.local/bin/{tatamid,tatami}
rm -rf ~/.klugutils/data/tatami                  # config, layouts, profiles, log (migrated)
rm -rf ~/.config/tatami ~/.local/state/tatami    # the same, not migrated
security delete-identity -c tatami-codesign      # optional: the signing identity
```
