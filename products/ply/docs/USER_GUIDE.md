# plyterm user guide

This is the day-to-day reference — task recipes, not a tour. If
you're brand new, read the README's [Quick start](../README.md#quick-start)
first. Everything here assumes plyterm 1.5.0 or newer.

## Contents

- [Installing and upgrading](#installing-and-upgrading)
- [Starting and quitting](#starting-and-quitting)
- [Key bindings and presets](#key-bindings-and-presets)
- [Working with splits](#working-with-splits)
- [Tabs](#tabs)
- [Floating panes](#floating-panes)
- [Stacked panes](#stacked-panes)
- [Layouts](#layouts)
- [Working with sessions](#working-with-sessions)
- [Remote windows](#remote-windows)
- [Finding files and text](#finding-files-and-text)
- [Searching scrollback](#searching-scrollback)
- [Selecting and yanking](#selecting-and-yanking)
- [Reading diffs](#reading-diffs)
- [Shell integration](#shell-integration)
- [Finished-task notices](#finished-task-notices)
- [The command palette](#the-command-palette)
- [The AI sidecar](#the-ai-sidecar)
- [Configuration recipes](#configuration-recipes)
- [Diagnostics](#diagnostics)
- [Uninstalling](#uninstalling)

## Installing and upgrading

The repository is private, so downloads go through the GitHub CLI
with a logged-in account (`gh auth login` once).

```sh
# fresh machine
gh release download v3.11.1 --repo dhishumb/plyterm -p '*.tar.gz'
tar xzf ply-3.11.1-aarch64-apple-darwin.tar.gz
cd ply-3.11.1-aarch64-apple-darwin
PLY_BIN=. ./scripts/install.sh            # binaries + ~/.ply/config.toml + Plyterm.app

# upgrading an existing install (config untouched)
PLY_BIN=. ./scripts/install.sh --upgrade
```

From a source checkout, `./scripts/install.sh` builds with cargo
first (needs Rust 1.85+ from https://rustup.rs) and
`SKIP_BUILD=1 ./scripts/install.sh --upgrade` reuses an existing
`target/release/`.

What the installer does:

- copies `plyterm`, `plyd`, `ply-ai` to `~/.local/bin/` (`PREFIX=` to
  change), and warns if that directory is not on your `PATH`;
- on macOS, builds `Plyterm.app` with ply, plyd and ply-ai inside,
  signs it with a local self-signed certificate and puts it in
  `/Applications` (`~/Applications` when that isn't writable);
  `~/.local/bin/{ply,plyd,ply-ai}` become links into it. Programs in
  your panes ask macOS for permissions as Plyterm, so a grant (Screen
  Recording, Automation, Documents, …) is given once and survives
  upgrades. `PLY_NO_APP=1` installs bare binaries instead;
  `PLY_SKIP_CODESIGN=1` skips signing;
- in full mode, creates ply's folder (`~/.klugutils/data/ply/`) with a
  starter `config.toml`: every option, commented at its default
  (`ply config-template` prints it). An existing config is never
  touched;
- in both modes, writes `config.example.toml` beside the config when
  this version's list of options differs from the one there.

The installer never ends a running shell (run it from inside plyterm
if you like). If the daemon is unchanged it relaunches just the window
and every shell keeps running. If the daemon changed, the running
daemon switches to the new build in place — same process, every shell
and program in a pane still running — and the window follows it (below).
`upgrade` in the palette (`⌘;`) does the same switch by
hand. A daemon from before hot-swap can't do that, so the installer
restarts nothing and leaves the moment to you: `restart now` in the
palette quits the window, restarts the daemon and opens plyterm again,
and your sessions come back from disk with a clean prompt in each
pane's saved directory. Before it stops anything, `restart now` has the
plyd it will start read the saved sessions' key (macOS may ask once:
Always Allow); if that build can't, nothing is stopped and the window
says why (see **Locked** below). `restart anyway` skips the check.
`restart` on its own only explains.
`PLY_NO_RELAUNCH=1` leaves a running plyterm alone. If nothing was
running, just launch plyterm. [UPGRADING.md](UPGRADING.md) has a
verify-and-fix checklist for the machine you upgraded.

**Windows follow the daemon.** A window never stays on an older build
than its daemon. When the daemon switches builds, the window loses it
for a moment, reconnects, finds another build, and re-executes itself
on the installed `ply`: the same size and place on the screen, the same
session and tabs, the focused pane kept, and a notice that it followed.
It goes only if the installed `ply` says it is the daemon's release; a
missing or broken one leaves the window where it is, still attached,
saying why (reinstall, then reopen it). Windows from before 3.14.1
can't do this, so the installer relaunches those instead.

### On Linux

The same installer, with these differences:

- **The key** to `state.db` goes in the Secret Service (gnome-keyring,
  KeePassXC); with none running, a `0600` file beside the state. plyd
  never puts up the keyring's unlock dialog: it first reads whether the
  default collection is locked (which never prompts), and while it is
  locked or not answering it asks nothing, uses the `0600` file if there
  is one, and otherwise runs without saving and says `ply store unlock`,
  the one command that asks. With no default keyring (making one is a
  dialog too) the key goes to the `0600` file, as with none running. A
  Secret Service that doesn't answer within 5 s fails the write and
  leaves no file.
- **The daemon switches in place** as on macOS, from any plyd since
  2.0.0 (a 2.1.0 daemon's plaintext `state.redb` becomes the encrypted
  `state.db`). Windows from 3.14.1 on follow the daemon by themselves.
  An older window is relaunched by the installer: a new one opens on
  the old one's display, attached to its session (`ply -f`), and once
  it is attached the old one is closed. Shells and sessions stay, and
  so does the installer's own output. With no display to open one on,
  it says which windows to close and reopen.
- **A daemon that can't switch** (older than 2.0.0, or still running a
  build older than the last install) makes `--upgrade` install nothing
  and exit 75, saying how many shells it holds. Restart
  it when you're ready (`restart now` in the palette, or
  `kill -TERM <pid>`) and run the installer again.
- **A desktop entry**, `~/.local/share/applications/plyterm.desktop`
  with the icon, so launchers list Plyterm. Window managers see the
  class `ply`.
- **Rendering** uses Vulkan, else OpenGL (`WGPU_BACKEND=gl` forces it).
- **Keys:** `⌘` in this guide is Super.

## Starting and quitting

```sh
ply                       # re-attach to the last session you used (one with no window on it, see below)
ply attach <name>         # attach (or create) a named session
ply ls                    # list sessions: * running, (N windows) open on it
ply rename <old> <new>    # rename a session
ply delete <name>         # destroy a session (kills shells)
ply send <name> 'cmd'     # type into a session's focused pane (-n: no newline)
PLY_SESSION=foo ply      # one-shot override of which session to land in
```

A bare `ply` opens a window when you type it, launch Plyterm from the
Dock, or press a Tatami key that runs it (`exec-and-forget ply`, or a
script that ends in `exec ply`). Run from a script or an agent, with its
output piped or in a file, it prints this help and exits 2 instead;
`ply attach <name>` is how a script opens a window on purpose.

A bare `ply` never puts a second window on a session that already has
one (a shared session is drawn at the smaller window's size). With a
window on your last session it opens, in order: a session that had a
window before a logout or restart and has none now, then the most
recently used session with no window, then a new session (`default`,
else `default-2`, …). That is how every window macOS reopens after a
restart comes back on its own session. Windows starting together take
turns choosing, so they never pick the same one. `ply attach <name>`
and `$PLY_SESSION` still attach where you say, window or not: that is
how you share a session on purpose. Closing a window (or quitting it
with ⌘Q) forgets its session; a logout, a restart or `restart now`
keeps it, in `open_windows` in ply's folder.

A session ends when its last shell does: `exit` in the only pane of its
only tab closes every window on it, and 10 seconds later the session is
gone from `ply ls` too, as if `ply delete`d. (The last pane of a tab
with other tabs beside it closes just that tab.) Shells killed by a
logout or a reboot don't end anything: plyd stops in the same sweep and
keeps every session for the next start.

### Scripting: `ply run`, `ply ls --json`, `ply close-pane`, `ply focus-pane`, `ply daemon stop`

For launchers and scripts that start a long-running job where the user
can watch it, without typing into whatever pane has focus:

```sh
ply run <name> [--tab [--tiling master|manual] [--tab-title T] | \
        --split right|down|left|up [--size N%] [--at <id> [--at-title T]]] \
        [--cwd DIR] [--title T] [--keep] [--new] [--no-window] [--json] \
        -- <cmd> [args…]
ply ls --json
ply close-pane <id> [--session S] [--title T]
ply focus-pane <id> [--session S] [--title T] [--no-window] [--json]
ply daemon stop [--force]
```

- **`ply run`** starts the command in a new tab of the session (the
  default) or a split of its focused pane, and prints the new pane's id
  (`--json`: `{"session", "pane", "tab"}`). The command is run directly,
  not through a shell, so quote nothing extra; a bare name is looked up
  on *your* `PATH`, which is also passed to it. It starts in `--cwd`,
  else the focused pane's directory, and `--title` labels the pane.
  `--tab-title T` names the new tab (the tab bar shows T, `ply ls
  --json` has it as the tab's `name`); a new tab only, so it is refused
  with `--split`. The pane is running by then, so a tab Ply could not
  name is said on stderr and the run still succeeds.
  The new pane takes the focus of every window on that session and
  those windows come forward; with none open, a window is opened on the
  session (`--no-window` skips that). A missing session is an error and
  nothing is created, unless `--new`: then the session is made with the
  command as its only tab (for `--split`, with a shell in `--cwd` as its
  first tab, which the command splits).
  `--keep` leaves the pane open after the command exits, on a
  `[… exited N — press any key to close]` line, so its last output can
  be read.
  When a `--tab` run's tab goes (its command ends, it is closed, or
  `close-pane` closes it), each window that was moved to it goes back
  to the tab it was on before, not to the tab that slides into its
  place; a window you took to another tab meanwhile stays where you put
  it. A cold start or a daemon hot-swap forgets this, and the tab then
  closes as any other.
  `--split … --at <id>` splits beside that pane instead of the focused
  one, in whatever tab holds it, and starts in its directory unless
  `--cwd` says otherwise. The pane must be in `<name>`, and with
  `--at-title T` carry the label T; a mismatch, or a floating pane, is
  refused and nothing is created: `run: no such pane: 7`,
  `run: pane 7 is in session work, not main`,
  `run: pane 7 is named "", not "build"`, `run: pane 7 is floating;
  split a tiled pane`.
  `--split left|up` puts the new pane before the one it splits, and
  `--size N%` gives it that share of the split (half without it). Both,
  like the direction itself, apply in a manually tiled tab only: a dwm
  tab puts every new pane in dwm order. `--tab --tiling manual` (or
  `master`) makes the new tab tile that way whatever `[layout] tiling`
  says, so a launcher can build a fixed layout in it:

  ```sh
  app=$(ply run debug --new --tab --tiling manual --title "debug: web" --json -- app | jq .pane)
  ply run debug --split left --size 65% --at "$app" --title kludge -- kludge
  ply run debug --split down --at "$app" -- zsh
  ```
- **`ply ls --json`** lists every session with its tabs and panes. A
  session has `name`, `live` (running, rather than only on disk),
  `windows_open` (windows attached now), `last_used` (unix seconds of
  the last attach or keystroke since the daemon started; 0 if none),
  `focused_at` (unix milliseconds of the last time a window showing the
  session gained the keyboard focus, the latest of its windows; 0 with
  no window on it or none focused since the daemon started) and `tabs`.
  The session with the highest `focused_at` is the one in the window you
  were last in, even once another app (a launcher's panel) has the
  focus: Pluck opens its Run and Debug tabs there rather than in a new
  window. A pane has `id`, `index`, `cwd`, `process` (its foreground
  process), `idle`, `title`, `name`, `focused` and `floating` (in the
  tab's floating layer, so `run --at` won't split it). `idle` means the
  pane's own shell has the terminal (a prompt is waiting), so typing into
  it starts a command; a `ply run` pane is never idle. One caveat: after
  a daemon hot-swap a pane is taken to have been started as a shell, so a
  `ply run` whose own process is a shell script can read as idle.
- **`ply close-pane`** closes a pane the way closing a terminal does:
  SIGHUP to its foreground job and to its own process, then SIGKILL if
  anything is still there after 5 s. ⌘w and closing a tab do the same, so
  a program that tidies up on hangup gets to finish. With `--session S`
  or `--title T` it refuses, closing nothing, unless the pane is in
  session S and carries the label T (what `ply run --title` set, `name`
  in `ls --json`). Pane ids start over when the daemon does, so a
  launcher holding an id from before a restart can't close someone
  else's pane by mistake.
- **`ply focus-pane`** goes to a pane that is already running, for a
  launcher whose command is still going in a pane it started: the pane's
  tab becomes the active one, the pane takes the focus in every window
  on its session, and those windows come forward. With none open, a
  window is opened on the session (`--no-window` skips that).
  `--session` and `--title` are checked as for `close-pane`, and a
  mismatch changes nothing. It prints nothing (`--json`:
  `{"session", "pane", "tab"}`). Like every `ply` command, a refusal
  exits 1 with `Error: <reason>` on stderr: `no such pane: 7`,
  `pane 7 is in session work, not main`, `pane 7 is named "", not "build"`.
- **`ply daemon stop`** saves every session and stops the daemon on this
  environment's socket (`$XDG_RUNTIME_DIR/ply/sock`, else
  `$HOME/.ply/run/sock`), the way SIGTERM does, and waits for it to go.
  It refuses while any session has running panes, naming them, unless
  `--force`; layouts and scrollback come back on the next start, running
  programs don't. It never starts a daemon and never touches another
  socket, so a test suite that ran a scratch plyd under its own `HOME`
  or `XDG_RUNTIME_DIR` can end it without knowing its pid.

In plain `ply ls`, `*` marks a session that is running in the daemon
(rather than only saved on disk), and `(1 window)` that a window is open
on it.

On macOS, `open -a Plyterm` (or the Dock icon) launches the same
binary; use that rather than running `Plyterm.app/Contents/MacOS/plyterm`
directly so the Dock icon behaves.

- `⌘q` quits the window. The daemon keeps every session running.
- Closing the window with the OS chrome does the same.
- Two plyterm windows can attach to one session; each keeps its own
  active tab and focused pane.
- `⌘s !` then `y` wipes **every** session on the daemon (destructive;
  confirmation required).

## Key bindings and presets

Bindings come from a preset plus your overrides in
`~/.ply/config.toml`. `⌘?` (or `help` in the palette) opens the help:
what you can type first (the palette and every command it takes, the
finders), then the shared keys, then the live bindings per group; type
to fuzzy-search it, Esc clears the search, then closes.

The default `ply` preset has two layers, and nothing in it is longer
than two keys. ⌘ fast paths for the daily set (`⌘d` split right, `⌘w`
close, `⌘z` zoom, `⌘n` cycle panes, `⌘←↑↓→` resize, `⌘⇧←↑↓→` /
`⌘hjkl` focus, `⌘[` `⌘]` `⌘1-9` tabs, `⌘o` sessions, `⌘e` files,
`⌘f` grep, `⌘i` AI); and four group chords, where the ⌘ chord you
already press *is* the prefix — `⌘p` panes, `⌘t` tabs, `⌘s` sessions,
`⌘g` go/find — followed by one letter (`⌘p s` split down, `⌘p x`
close, `⌘p z` zoom, `⌘t n` new tab, `⌘g [` copy mode, `⌘g /` search,
…). There is no separate leader key. Pause after a group chord and the
**key hint** — one row over the bottom of the grid, never more — says
what the keys do from there, `key word` each (`d/s split →/↓`,
`h/j/k/l,←/↓/↑/→ resize`), prefixes spelled `+resize` (`⌘t` and `⌘s`
list the keys that work on the highlighted row at the foot of the tab
sidebar instead; see [Tabs](#tabs)). A chord typed at speed never sees
it. `Esc` backs out; `⌘p r` / `⌘p w` enter sticky resize / move modes.
Alt is untouched.

The hint is a drill-down. When a level's keys fit the row they are all
there; when they don't, every page is keys you can press: first the
groups (`p +panes  t +tabs  s +sessions  g +go`), then each topic's
keys under its name (`pane: d/P split →/↓  w close …`). `Tab` turns
the page (`⇧Tab` back; in the move mode, which binds `Tab`, `⇧Tab`
turns forward) and the row ends with where you are: `… Tab more (1/4)
? all keys`. A wide window pages as a 120-column one would, rather than
running one page across the screen. Hold ⌘ alone for the direct chords;
there, with ⌘ still down, `⌘.` turns the page (⌘Tab is the app
switcher), and `⌘.` alone (`keys` in the palette) opens the hint and
holds it, so you can let go of ⌘ and use `Tab`; `Esc` closes it.

The row assumes you know vim and the Mac: copy mode (`⌘g [`) shows
Ply's own keys on one row (`d diff  c undiff  t trash  y,⏎ yank  q
leave  v,V,⌃v select`) and leaves the cursor motions (`h/j/k/l`,
`w/b/e`, `gg/G`, `⌃u/d` …) to `?`; holding ⌘ shows `h/j/k/l focus`
without its arrow twins, and leaves out ⌘= / ⌘- / ⌘0 and ⌃⌘F. `?` from
any level (a group, copy mode, the held ⌘ hint) opens the full list on
that level's own keys, every one of them, with the filter empty: type
what you want to do (`split`, `rename`, `copy`) to find its key. Every
key still does exactly what it did; the hint only changes what is
shown.
`which_key_delay_ms` under `[keys]` sets the pause before it appears
(300 by default, 0 for at once). `ply hint [chord…] --width N` prints
every page of the hint after those keys (`ply hint cmd+g '['` is copy
mode's).
`ply keys [--json|--tsv] [query]` prints every key the `⌘?` help lists (your `[keys]` applied, copy mode and the other built-in modes included) as `keys  what  (topic)`, or in the shape every klugutils product exports (Pluck searches it); a query keeps the rows holding every word, and none matching exits 1.

Presets are TOML files: the built-ins (`ply`, `zellij`) are embedded,
and any `~/.ply/keymaps/<name>.toml` can be selected by name (a user
file with a built-in's name replaces it). `ply keymaps` lists them,
`ply keymap ply` prints one to copy. A keymap file uses the `[keys]`
shape below plus a header: `extends = "ply"` to start from another
preset, `ctrl_shift_alias = true` to mirror every `cmd+<key>` as
`ctrl+shift+<key>`, `passthrough = ["locked"]` for modes whose unbound
keys reach the terminal, and a `[modes."*"]` table bound into every
mode.

```toml
[keys]
preset = "zellij"           # "ply" (default), "zellij", ~/.ply/keymaps/<name>.toml, or a path
which_key_delay_ms = 300    # pause before the which-key sheet opens; 0 = at once
option_space = "space"      # Option+Space: "space" (default) or "escape" (xterm's ESC SP)
"cmd+d" = "split down"      # any chord → an action (or a list of actions)
[keys.modes.pane]           # zellij-style modes
"z" = ["zoom", "normal"]    # plain keys run actions; "normal" leaves the mode
```

**Option+Space** (Alt+Space on Linux) types a plain space, and so does
Option+Shift+Space. xterm sends `ESC SP` for it, which zsh's emacs
keymap binds to expand-history: nothing is inserted and the space is
lost, which is easy to hit when a window manager's leader is Option and
Option is still down as you type. A program that turns on the kitty
keyboard protocol still gets `CSI 32;3u`, and Ctrl+Space is NUL as
always. `option_space = "escape"` under `[keys]` brings back `ESC SP`.

The `zellij` preset mirrors zellij's defaults:

| Mode    | Enter    | Keys                                                                                  |
| ------- | -------- | ------------------------------------------------------------------------------------- |
| pane    | `Ctrl+p` | `h j k l` focus · `n` new · `d` split down · `r` split right · `x` close · `f` zoom · `c` rename · `w` floats · `e` float/embed · `s` stack/unstack · `S` new stacked · `Space` next layout · `p` next pane |
| tab     | `Ctrl+t` | `n` new · `x` close · `1-9` jump · `h/l` prev/next · `r` rename · `b` break pane |
| resize  | `Ctrl+n` | `h j k l` resize · `+`/`-` grow/shrink · `f`/`F` grow/shrink float               |
| move    | `Ctrl+h` | `h j k l` swap pane · `n` or `Tab` swap with the next · `H J K L` nudge a float      |
| scroll  | `Ctrl+s` | `j/k` line · `d/u` half page · `Ctrl+f/b` page · `s` or `/` search · `[`/`]` prompt jump · `Ctrl+c` back to bottom |
| session | `Ctrl+o` | `w` sessions sidebar, searching (Ctrl+o alone shows it too)                           |
| tmux    | `Ctrl+b` | `"` split down · `%` split right · `c` new tab · `x` close · `,` rename tab · `z` zoom · `n`/`p` next/prev tab · `[` scroll |
| locked  | `Ctrl+g` | everything passes through to the application until `Ctrl+g` again                    |

`Esc` or `Enter` leaves any mode. Direct chords in that preset:
`Alt+h/j/k/l` focus, `Alt+n` new pane, `Alt+=`/`Alt+-` grow / shrink,
`Alt+f` toggle floats, `Alt+s` stack / unstack, `Alt+i`/`Alt+o` move
the tab left / right,
`Ctrl+q` quit. The ⌘ chords from the `plyterm` preset still work on top.

Action names are the palette's words (`split right`, `focus left`,
`new tab`, `layout tiled`, `mode scroll`, …). Changes to `[keys]`
apply on the next launch; theme, font and cursor changes apply live.

## Working with splits

| Goal                       | plyterm preset       | zellij preset               |
| -------------------------- | ----------------- | --------------------------- |
| New pane / split right     | `⌘d` · `⌘p n`     | `Ctrl+p r` · `Alt+n`         |
| Split down (stacked)       | `⌘⇧p` · `⌘p s`    | `Ctrl+p d`                  |
| Close focused pane         | `⌘w`              | `Ctrl+p x`                  |
| Move focus                 | `⌘⇧← → ↑ ↓` · `⌘h ⌘j ⌘k ⌘l` | `Alt+h j k l` · `Ctrl+p h j k l` |
| Resize the divider         | `⌘← → ↑ ↓` · `⌘p r` + `h j k l` | `Ctrl+n h j k l`      |
| Zoom the pane to full size | `⌘z` · `⌘p z`     | `Ctrl+p f`                  |
| Swap with a neighbour      | `⌘p w` + `h j k l` | `Ctrl+h h j k l`            |
| Rename a pane              | `⌘r`              | `Ctrl+p c`                  |

New panes start in the focused pane's working directory (shell
integration keeps it current). Clicking a pane focuses it; dragging a
divider resizes it.

## Tabs

A session holds one or more tabs, each with its own pane tree. There
is no tab bar by default, so the window is all terminal: when you
move — `⌘]` / `⌘[`, `⌘1`-`⌘9`, a new or closed tab, another session —
a popup at the bottom names the session and its tabs, the active one
highlighted, for a second and a half. Daemon refusals show in the same
popup, and a mode that keeps the keys until Esc (resize, move) gets a
badge in the bottom-right corner.

Pause after `⌘t` or `⌘s` and a sidebar opens in place of the
which-key sheet: a panel floating at the top left of the window, every
session and its tabs, as big as what it lists (24 to 40 columns wide;
past the window's height the list scrolls). It is the same glass as
the terminal, its background at the window's opacity, with a thin edge
and rounded corners. Each tab row shows, dim at its right, the program
in it (`claude`, `ssh`, `zsh`); a session that is not running, only
saved, says `saved`. This window's tab is in accent bold with a `●`
before it. It is plyterm's one session picker: Cmd+o opens it too (see
[Working with sessions](#working-with-sessions)).

`j` / `k` or Down / Up move a highlight (a quiet tint with an accent
bar at its left edge; it starts on the current tab for `⌘t`, the
current session for `⌘s`) and Enter jumps there. While the sidebar is
up the tab keys act on the **highlighted row**, not on the tab you are
in:

- `x` (or Backspace) closes the highlighted tab, in any session,
  running or saved. A tab where a program is running asks first, at the
  foot: `Close tab 3 klugutils? claude is running · y close · any other
  key cancels`; only `y` closes it, and Enter, Esc or any other key
  keeps it. A tab at a prompt closes at once. Another session's only
  tab is refused (`that is its only tab; delete the session instead`).
  The sidebar stays up after a close, the highlight on the tab that
  took the closed one's place (or the one before it, if it was the
  last), so `x x x` closes three tabs; Esc closes the sidebar. Closing
  this window's only tab puts a fresh one in its place and closes the
  sidebar, as before.
  On a session's row the same keys delete the session, after its own
  question (see [Working with sessions](#working-with-sessions)).
- `r` renames the highlighted row in place, a tab or a session, any
  session, running or saved: the name becomes an edit field, Enter
  saves, Esc cancels, and a refusal (a session name already taken)
  shows at the foot with the field still open.
- `H` / `L` move the highlighted tab left or right, within this
  window's session.
- `n` opens a new tab and `1`-`9` go to a tab, as always.

Command+t then `x` typed at speed still closes the current tab: the
highlight starts there. Command+x outside the sidebar is unchanged.
The foot names the highlighted row and lists only what works on it:

```
tab 3 klugutils · claude
Enter go · r rename · x close · H L move
/ search · n new tab · 1-9 go to tab
```

`/` searches: type to filter the tree (fuzzy, and two letters swapped
still match), Backspace to edit, Enter to jump to the highlighted
match, `Esc` to stop searching, and a second `Esc` to close the
sidebar. The sidebar lays over the terminal; nothing resizes. In the
zellij preset's tab mode `j` / `k` and the arrows already switch tabs,
and the highlight follows the tab you land on; `x` and `r` there act
on the highlighted row too. `[window] tab_bar = "hidden"` keeps the
popup over the which-key sheet instead, `"bottom"` keeps a clickable
strip on the bottom edge, and `"top"` puts it back where it was before
3.8 (see [Tab bar](#tab-bar)).

Palette: `new tab`, `close tab`, `next tab`, `prev tab`, `tab <n>`,
`rename tab <name>`, `move tab left|right`, `sync` (type into every
pane of the tab at once; a `SYNC` chip shows on the tab bar, or in the
bottom-right corner when it is hidden; no preset binds a key to it since
3.29.2, so it is on only when you asked for it: `sync` again turns it off,
and `"y" = ["sync", "normal"]` under `[keys.modes.tabs]` brings a key back),
`break pane` (move the focused pane into a new tab). zellij preset:
`Ctrl+t` then `n x 1-9 h l r b`.

## Floating panes

Each tab has a floating layer drawn above the tiles.

| Action                            | Palette              | zellij preset             |
| --------------------------------- | -------------------- | ------------------------- |
| Float the focused tile / embed it | `float` / `embed`    | `Ctrl+p e`                |
| Show / hide the layer             | `floating`           | `Ctrl+p w` · `Alt+f`       |
| New floating shell                | `new floating pane`  | `Alt+n` while a float is focused |
| Nudge                             | `move float <dir>`   | `Ctrl+h H J K L`          |
| Resize                            | `grow float` / `shrink float` | `Ctrl+n f` / `F`  |

Floats open centred at 60% of the window and cascade. Directional
focus moves among floats while the layer is up and among tiles
otherwise. Floats survive daemon restarts.

## Stacked panes

Several panes can share one slot: only the active member shows its
content, the others collapse to a one-row title bar above or below it.

| Action                                   | Palette             | zellij preset          |
| ---------------------------------------- | ------------------- | ---------------------- |
| Stack the focused pane with its neighbour / split it back out | `stack` / `unstack` | `Ctrl+p s` · `Alt+s` |
| New shell in the stack                   | `new stacked pane`  | `Ctrl+p S`             |
| Show another member                      | `stack next` / `stack prev` | focus up / down, or click its bar |

`stack` needs a plain pane or another stack next to it in the tree
(split first). Splitting from a stacked pane splits the whole slot;
closing a member keeps the stack; a stack of one becomes a plain pane.
Stacks persist across daemon restarts.

## Layouts

`layout even-horizontal | even-vertical | main-vertical |
main-horizontal | tiled` rebuilds the tab's tiles in that shape; the
focused pane becomes the main pane in the main-* shapes. `layout
next` cycles through them — `Ctrl+p Space` in the zellij preset,
which stays in pane mode so you can keep tapping.

### dwm tiling (master layout)

Those are one-shot: the next split goes wherever you split. dwm
tiling is sticky, the way dwm tiles a workspace, and it is how a tab
starts. The tab keeps one master pane on the left and stacks
everything else in a column on the right, and re-tiles itself after
every change:

| What                                  | Palette            | Keys            |
| ------------------------------------- | ------------------ | --------------- |
| Turn it off / on for the tab          | `layout master`    | `⌘p t`          |
| Promote the focused pane to master    | `promote`          | `⌘⏎` · `⌘p p`   |
| More / fewer master panes (nmaster)   | `masters +` / `-`  | `⌘p =` · `⌘p -` |
| Master's share of the width           | `resize left/right`| `⌘←` `⌘→`       |
| Reorder within the stack              | `move pane up/down`| `⌘p w` then `j` `k` |
| Take a pane out of the tiling / back  | `float` / `embed`  | `⌘p f`          |

A new pane (a split, an embedded float, a pane moved in from another
tab) becomes the master and the old master heads the stack. Closing a
pane closes the gap; closing the master hands the spot to the first
pane of the stack. `promote` from the master itself promotes the next
pane instead (dwm's zoom); outside the master layout it swaps the pane
with the first one in the tree. Stacked panes (`stack`) move as one
unit. The flag is per tab, shows as a MASTER chip on the tab bar,
survives a daemon restart, and any one-shot `layout …` turns it off.
Tabs from before 2.4.0 are converted once, the first time the daemon
comes up on it; a tab you turn it off in stays off.

`masters +` / `masters -` are dwm's nmaster: the first *n* panes of
the order share the master column (two editors over a stack of
shells), never fewer than one, and with no more panes than masters
the column is the whole tab. The chip reads `MASTER×2`; the count is
saved with the tab. Two `[layout]` keys in `config.toml` tune the
mode, read by the daemon per operation so an edit applies to the next
pane:

```toml
[layout]
tiling = "master"     # "manual": new tabs split freely, as before 2.4.0;
                      # ⌘p t still turns dwm tiling on for a tab
new_pane = "stack"    # a new pane goes to the bottom of the stack and the
                      # master stays put; "master": it takes the master spot
masters = 1           # master panes a tab starts with
```

## Working with sessions

Cmd+o (zellij: Ctrl+o then `w`, palette: `sessions`) opens the
sessions sidebar at the top left with the search already started.
It is the same sidebar Cmd+s shows (see [Tabs](#tabs)), and it opens
whatever `[window] tab_bar` says.

- **Type to search**: a query matches session and tab names. Hits show
  under their session, the best one highlighted. The match is fuzzy, so
  `wlogs` finds tab `logs` in session `work`; `*` works as a wildcard
  too, and two letters swapped (`klugde`) still find `kludge`.
- **↑ ↓** move through the rows; **Enter** on a session goes to it, on
  a tab switches to that tab; **Esc** closes the sidebar.
- **New session**: `new <name>` in the Cmd+: palette.
- **Rename**: Command+s, highlight the session's row, `r`: the name
  turns into an edit field in the row; Enter saves, Esc cancels. Or
  `rename session <name>` in the palette. `⌘t r` renames the
  highlighted tab the same way, `⌘r` the focused pane (in the centre
  editor: a pane has no row in the sidebar).
- **Delete**: Command+s, highlight the session's row (`j` / `k`), and
  press `x` or Backspace (or forward Delete). The foot of the sidebar asks
  first: `Delete work? 2 shells will be killed · y delete · any other
  key cancel`. Only `y` deletes; Enter, Esc and every other key keep the
  session (Enter is the jump key, and too easy to press by reflex). A
  session that is not running, only saved, is deleted the same way; the
  question then says its saved layout will be removed. The row goes and
  the highlight moves to the next session. It is the same delete as
  `ply delete <name>` from a shell. (With a `tab_bar` other than
  `"sidebar"`, Command+s shows the letters instead: open the sidebar
  with Cmd+o, and Backspace on the empty search leaves it first.)
  - Not this window's session: Backspace on it says `that is this
    window's session; switch away first`. Nor a session another window
    is on. Deleting a session kills the shells under every window on it
    and leaves those windows on a session that no longer exists, which
    is what `ply delete` still does to them.
  - On a tab row `x` and Backspace close that tab instead (see
    [Tabs](#tabs)).
  - While searching (`/`), Backspace edits the search as before.
- **Move the focused pane to another session**: `⌘s m` (or `⌘p m`)
  opens a picker of every session and its tabs; Enter sends the pane
  there, still running.

Before 3.13 Cmd+o opened a second picker in the middle of the window
with the same tree; it is gone, and so is `⌘s o`.

Sessions live in `~/.ply/state.db`, encrypted (see below): tabs, pane
trees, floats, pane names, each pane's directory and its last screen
and scrollback. A daemon restart gives fresh shells in the right places,
with the old screen above the new prompt.

### The encrypted state: `ply store`

`state.db` is an SQLCipher database whose key lives in your login
keychain (Linux: the Secret Service, else a `0600` key file); only
`plyd` ever reads it. Upgrading from 2.x converts `state.redb` on the
first start and deletes it once the new file has been checked.

```sh
ply store status [--json]    # open or locked, where the key is, recovery
ply store unlock             # read the key again, letting macOS ask
ply store export <file>      # the state under a passphrase, for a new Mac
ply store import <file> [--replace]
ply store recover            # open it with your age recovery key
ply store seal               # seal the key to your recovery recipient now
```

- **Locked.** When the key can't be read without asking (a locked
  keychain, an ssh session, or the first cold start of a build the
  keychain hasn't been told about: each build is a new binary to it),
  plyd runs with the state locked. Your saved sessions are **locked, not
  lost**: none of them is listed or opened, a window comes up on one
  fresh session, and nothing is saved until the state opens. Every
  window says so in a band across the top, which takes a row of its own
  and doesn't take the keyboard:

  > Saved sessions are locked, not lost. Nothing is being saved. To open
  > them: Command+:, then unlock, or run ply store unlock

  (On Linux the key is named as it is there: Super+:.)

  The sidebar (⌘o) says it at its foot, and `ply ls` and `ply attach` on
  stderr: `state: locked — saved sessions are locked, not lost; nothing
  is being saved until they are unlocked (run: ply store unlock, or
  `unlock` in a window's command palette)`. How many sessions are saved
  can't be said: the file is encrypted whole, names and all.

  To open them, type `unlock` in the palette (`⌘;`), or run `ply store
  unlock` in a terminal. macOS brings up its prompt; choose Always
  Allow. The window goes on taking keys while the prompt is up, and the
  band says what is happening. The moment the state opens, every
  window's band goes, without a restart:
  - every saved session is listed again (sidebar, `ply ls`) and comes
    back the way a cold start brings it back when you open it: its tabs
    and splits, a clean prompt in each pane's saved directory, the
    scrollback as it was saved;
  - a session you were in while locked keeps what you did there. If a
    saved session has its name (the window you had open comes back on
    its session, so it usually does), the saved tabs come back first in
    that same session and yours follow them; a tab you named like a
    saved one becomes `<name> 2`. Nothing saved is written over;
  - a session whose last shell exits while locked closes its window as
    usual, but what is saved under its name stays (it is listed again
    on unlock). Renaming a session, and `ply delete` of one that is only
    saved, are refused while locked, since what they would touch can't
    be read.

  `unlock` with the state open has this build read the key itself, so
  its next cold start needs nothing. It never falls back to an
  unencrypted file. An upgrade's hot-swap doesn't need the keychain: the
  old daemon hands the key to the new one, and the installer has the new
  build read it first (that is when macOS asks), leaving the daemon on
  the old build if it can't. `restart now` does the same check before it
  stops anything; on Linux that check never puts up the keyring's
  dialog, so with the keyring locked it says to `unlock` first.
- **Backups.** Each new version keeps a copy of the state as it found
  it, `~/.ply/state.db.pre-<version>`, encrypted the same way; the
  newest two are kept.
- **A new Mac.** `ply store export move.plystate` asks for a passphrase
  (12 characters or more) twice; copy the file over and run `ply store
  import move.plystate` there. Import refuses a state that already has
  sessions unless `--replace`, which keeps it aside as
  `state.db.bak-<time>`. The command history comes along: with
  `--replace` it takes the place of this Mac's, into a state with no
  sessions it is merged with the commands already there. From a script, pipe the passphrase in as one
  line: neither verb takes it from the command line or the environment.
- **Recovery.** If `~/.config/dhishumb/recovery.pub` (or
  `DHISHUMB_RECOVERY_PUB`) names an age recipient, plyd keeps the key
  sealed to it in `db-key.age`. On a machine whose keychain doesn't have
  the key, copy `~/.ply` over and run `ply store recover`, then type the
  `AGE-SECRET-KEY-…` line (or pipe it in).
- Exit status is 0 on success and 1 on any failure, with one line on
  stderr, e.g. `Error: wrong passphrase, or not a ply export`.

## Remote windows

A window here can show a session that lives on another computer: its
shells run there, keep running when the window closes or the link
drops, and are the same panes any window on that computer shows.

```sh
ply attach --host mini            # the session `default` on mini
ply attach --host me@mac-mini work
```

`<host>` is a name from `[remote] hosts` in your config, or else an ssh
destination as you would give it to `ssh` (`mini`, `me@mac-mini`, a
`~/.ssh/config` alias, a Tailscale name).

From inside a window, without a terminal:

- **`remote mini`** in the palette (⌘:) opens a new window on `mini`;
  `remote mini work` on its session `work` (`attach mini:work`, the
  older spelling, still works). The window you typed it in stays as it
  is. A host or session that would reach ssh or the new window as an
  option (`-o…`) or as two words is refused there, with the reason,
  before anything starts.
- **`remote`** alone opens a picker of hosts: your `[remote] hosts`
  names first, then the `Host` names in `~/.ssh/config` (plain names
  only: patterns like `*` or `!` are left out, and `Include` isn't
  followed). The file is only read; no host in it is contacted. Type to
  narrow it; a name that is in neither list is offered as `connect to
  <name>`. Enter opens the window.
- **⌘o** lists, under this computer's sessions, each `[remote] hosts`
  entry with its sessions under its name, asked over ssh as the
  picker opens. The picker is up at once and the remote rows appear
  when they answer; each host gets 2 seconds. One that says it can't be
  reached in that time shows one dim row (`mini · not reachable`, and
  Enter on it says why); one that says nothing in that time shows
  nothing. Enter on a remote session opens a new window on it; on the
  host's own row, a window on its default session. Remote rows can't be
  closed, renamed or moved from here: do that in a window on that
  computer. Hosts that are only in `~/.ssh/config` are never asked: list
  a host in `[remote] hosts` for ⌘o to show it. What the hosts said is
  dropped when the picker closes, and asked again the next time it
  opens; nothing polls.

A window opened this way that can't connect stays open and says why
(the same words `ply attach --host` says in a terminal), so it never
just vanishes. A host that wants a password can't be answered from a
window (ssh runs with `BatchMode=yes`): the window says `Permission
denied`; use an ssh key in your agent.

What it needs:

- **A ply of the same protocol on both computers.** The two need not
  be the same release: most releases keep the protocol, so a window
  updated a day before the other computer still attaches, and the
  remote plyd is greeted as its own release (it never restarts for a
  window). Only a release that changes the protocol must reach both
  before a window works again; until then the window is refused before
  the remote plyd hears a word, with both sides named and which to
  update, e.g. `mini runs ply 3.32.0 (protocol 34) and this computer ply
  3.31.0 (protocol 33): update ply here (./klug update), then try
  again`. If the update is installed on the other computer but its plyd
  hasn't moved onto it yet, it says to type `upgrade` in a ply window
  there. A ply from before this rule (3.31.x) on the other computer
  still asks for the same release, until it is updated once.
- **ssh that logs in without asking.** The window runs `ssh -T -o
  BatchMode=yes … <host> ply __bridge`, so a password or a host-key
  question can't be answered there: use an ssh key in your agent, or
  Tailscale SSH. Run `ssh <host> true` once in a terminal first to
  accept the host key. ssh's own error (`Permission denied
  (publickey)`, `Could not resolve hostname`) is what the window shows.
- **plyd already running there.** A remote window never starts a plyd:
  started from ssh it would have no access to that computer's keychain.
  Open ply on that computer once (or leave a window open there); until
  then the window says `no plyd running on <host> (open ply there once
  to start it)`. A window that was attached when that plyd stopped
  (`restart now` there, a reboot) waits for it instead, saying `waiting
  for plyd on <host> to start again…`, and is back as soon as it
  answers; after two minutes without one it stops and says so. A cold
  restart there ends that computer's shells, so the panes come back
  with fresh ones, as they do in a window there.
- **`ply` on the remote PATH for ssh commands.** ssh runs commands in a
  non-interactive shell, which on macOS often lacks `~/.local/bin`. If
  the window says `no \`ply\` on <host> for ssh commands`, give the full
  path in the config:

  ```toml
  [remote]
  hosts = { mini = "me@mac-mini", work = { dest = "work-mac", ply = "~/.local/bin/ply" } }
  ```

Typed in a terminal, `ply attach --host` tries the host first and, when
something stops it, says why in that terminal (`ply: can't attach to
mini: …`) instead of opening a window.

The plain session commands take `--host` too, through the same ssh and
the same check: `ply ls --host mini` (and `--json`), `ply send --host
mini work 'make test'`, `ply rename --host mini old new`, `ply
close-pane <id> --host mini` and `ply run work --host mini -- htop`.
`ply run --host` leaves what it would look up here to the other
computer: a bare command is found on its plyd's PATH (give a full path
if it isn't there), `--cwd` takes a full path on that computer, and
`--keep` is not available (its wrapper is this computer's ply). When no
window is on the session, `ply run --host` opens a remote one, as
`ply run` does here. Each command is one ssh, tried once: what stops it
is said at once (`can't reach mini: …`). Other commands refuse
`--host` rather than quietly meaning this computer.

A window that stops reading — a laptop asleep or a stalled link behind
the bridge — can't make the other computer's plyd hold its output: each
window has at most 4 MiB queued, and one further behind is sent the
screen as it is instead of everything it missed. One that takes nothing
for five minutes is let go; if it is still there it re-attaches as
after any drop.

In the window the host is unmistakable: the title is `mini: ply` and the
tab bar leads with `mini:work`. When the link drops (a laptop asleep, a
network change) the window says `reconnecting to mini…; its shells keep
running` and tries again until it is back on the same panes; output
produced meanwhile is there when it returns. It tries every half second
at first, every five seconds by the end of the first minute, and from
then on slows to once a minute; a key pressed in the window, or
focusing it, tries at once (no more than once a second). After a day
without an answer it stops and says so.

Only a failure that looks like the network is tried again. If the
other computer refuses this one (`Permission denied`, `Too many
authentication failures`, a key no longer accepted) or its host key
doesn't verify (unknown, or changed), the window tries no more, since
every try would be a failed login there and enough of them can get this
computer locked out (fail2ban and the like). It says, for example,
`mini: ssh refused this machine (me@mini: Permission denied
(publickey).); fix access, then close this window and attach again`.
The same for no `ply` there and for another protocol.

What stays on this computer: links (⌘-click on a URL) open here, the
clipboard is this computer's, and so are the font, theme and keys.
What a remote window doesn't do, because it would read this computer's
disk for files that are on the other one: the file finder (`⌘e`),
ripgrep (`⌘f`), ⌘-click on a path, the diff viewer, the AI sidecar and
`fix last`. Each says `not available on a remote window`. `inspect`
would ask this computer's plyd about the other one's pane: it says to
run `ply inspect` on that computer. Nor does a remote window restart,
upgrade or unlock the remote plyd: `restart`, `restart now`, `upgrade`
and `unlock` say to do it in a window on that computer. Peek, splits, tabs, sessions, copy mode, search and notices
work as in any window.

## Finding files and text

- **`⌘e`** (`files`) — file picker in the pane's directory. Uses `fd`
  if installed, otherwise the built-in walker; nucleo ranks fuzzy
  matches; the right column previews the highlighted file. Enter
  opens it in `$EDITOR` in the pane.
- **`⌘f`** (`rg`) — ripgrep over the pane's directory. Type `pat`
  for raw matches; add ` filter` after a space to refine fuzzy-style.
  The preview shows the lines around the hit; Enter opens
  `$EDITOR` at that line.
- **`⌘`-click** a URL, an OSC 8 hyperlink, or a `path:line` token in
  any pane to open it.

The picker header shows `in <cwd>` so you know what's being searched.

## Searching scrollback

`⌘g /` (`search`; zellij scroll mode `s` or `/`) searches the focused
pane incrementally. `Enter` / `↓` for an older match, `⇧Enter` / `↑`
for a newer one, `Esc` closes and leaves the viewport where it is.

`⌘g k` / `⌘g j` (`prompt prev` / `prompt next`; scroll mode `[` / `]`)
jump between shell prompts. Shift+scroll-wheel browses scrollback;
`scroll bottom` snaps back.

## Selecting and yanking

`⌘g [` (`copy mode` in the palette) enters vim-style copy mode, with
the cursor where the shell's is. Pause and the which-key sheet lists
every key; `⌘?` lists them too (type `copy`, `word`, `yank`, ...).

Every motion works the same before and after you start a selection:
it moves the cursor, and with a selection up the cursor is the end
that moves. Past the top or bottom of the screen the view scrolls with
the cursor, through the whole scrollback.

- **`h j k l`** / arrows move a cell or a line.
- **`w b e`** next word / back / word end; **`W B E`** the same with
  words split on spaces only (`bar-baz` is one). Words run across a
  soft-wrapped line and across line breaks.
- **`0`** line start, **`^`** first non-blank, **`$`** last non-blank
  (or `Home` / `End`). A line the terminal wrapped is one line.
- **`gg`** (or `g`) the oldest line, **`G`** the bottom; **`H M L`**
  the top, middle and bottom of the view; **`{ }`** the blank line
  before / after the paragraph.
- **`Ctrl+u`/`Ctrl+d`** half a page, **`Ctrl+b`/`Ctrl+f`** (or
  `PgUp`/`PgDn`) a page.
- A count before a motion repeats it: `3j`, `2w`.
- **`v`** selects characters, **`V`** whole lines, **`Ctrl+v`** a
  block. The same key again drops the selection; another of the three
  reshapes it, keeping its ends. **`o`** swaps the ends.
- **`y`** (or `Enter`) copies the selection to the system clipboard
  and leaves copy mode. A wrapped line comes out as one line, and wide
  characters (`中文`) come out without gaps.
- **`Esc`** drops the selection; with none, it leaves. **`q`** leaves.
  Leaving goes back to the live screen.
- **`d`** stages the word at cursor as a file path; `d` on a second
  path opens the two in a diff viewer pane. `c` cancels staging.
- **`t`** runs `gtrash put` on the file at the cursor.

Copy mode has no `/` search of its own: `q`, then `⌘g /` searches the
scrollback.

`d` and `t` only type into a pane that is sitting at a shell prompt
and only if the tool is installed. `copy output` in the palette puts
the last command's output on the clipboard. Mouse drag selects and
copies on release; `⌘c` / `⌘v` copy and paste. On Linux a selection is
also the X primary selection, and a middle click pastes the primary
selection (Shift+middle click when the program in the pane takes the
mouse).

## Reading diffs

`diff` in the palette opens a viewer pane beside the focused pane:

```
diff                 git diff of the pane's directory (working tree)
diff staged          the index (git diff --cached)
diff HEAD~1 -- src   anything git diff accepts
diff a.rs b.rs       two files
diff fix.patch       a unified-diff file
```

The viewer is `delta` when installed (side by side when the pane is
wide), else `bat -l diff`, else `less -R`; `q` closes the pane. An
empty diff says so instead of flashing a blank pane. Inside the AI
sidecar, `/diff` shows the last answer's diff the same way.

## Shell integration

zsh panes get plyterm's hooks automatically through a `ZDOTDIR` shim
in `~/.ply/shell/`: your own `.zshenv` / `.zshrc` / `.zprofile` /
`.zlogin` run first, then `ply.zsh`. Nothing in your dotfiles
changes. Frameworks like powerlevel10k keep working.

The hooks emit the working directory (OSC 7) and prompt marks
(OSC 133, with each command line on its output mark, percent-encoded
the way kitty does it), which power prompt jumps, `copy output`,
`fix last`, the history pickers, pickers opening in the right
directory, the "only type at a prompt" guard, and the terminal
context the AI sidecar receives.

Turn it off with `[shell] integration = false`. For other shells,
source `~/.ply/shell/ply.zsh` from an equivalent hook or emit the
same OSCs yourself. A change to `[shell]` applies to the next pane
you open; shells already running keep the hooks they started with.
A new ply release brings new hooks the same way: the install's
in-place daemon swap rewrites them, and new panes load them. Nothing
needs the daemon restarted.

### Command history and directories

From those marks the daemon keeps a log of every command a pane runs
to completion — the line, where it ran, its exit status, when, and in
which session — for every pane, whether or not a window shows it. It
is written to the encrypted state with the layouts, at most every
5 seconds, and keeps the newest 50 000 commands. A command typed with
a leading space is never recorded (zsh's `hist_ignore_space`).

- **`⌘g r`** (`history`) lists commands newest first, one row per
  distinct command line, with its directory and a red `✗ <status>`
  when it failed; the side column shows the whole command. Typing
  filters. Enter types it at the focused pane's prompt, ready to edit;
  `⇧Enter` runs it.
- **`⌘g d`** (`dirs`) lists the directories those commands ran in or
  `cd`'d to, best first by zoxide's frecency (visits × 4 within the
  hour, × 2 the day, × ½ the week, × ¼ after), leaving out ones that
  no longer exist. Enter types `cd -- '<dir>'` and runs it.

Either one types only into a shell sitting at its prompt by its own
marks; on a pane running something, or one without shell integration,
it types nothing and says why. What it types replaces whatever was
half-typed on the line (`^Y` brings that back).

`[shell] history = false` records nothing (applies at the next save,
no restart) and the pickers say history is off. `clear history` in the
palette forgets everything recorded; `clear all sessions` leaves the
history alone, since the commands aren't the panes they ran in. The
history is part of the state, so `ply store export` carries it (see
[the encrypted state](#the-encrypted-state-ply-store) for how an
import treats it).

## Finished-task notices

Ply tells you when something happens in a pane you aren't looking at:
a command finishes, or a program rings the bell or asks for you with a
notification. "Not looking" means the pane is in another tab, in
another session, or Ply's window doesn't have the keyboard. The pane
in front of you never gets one.

- **Marks.** The pane's tab gets a mark: a green **✓** when the command
  exited 0, a red **✗** when it failed, a yellow **•** when a program
  wants you. It shows on the tab in the tab bar (`tab_bar = "top"` or
  `"bottom"`), on the tab's row in the ⌘t / ⌘s sidebar, and the
  session's row there counts its tabs' marks ("✗ 2✓"). The corner badge,
  bottom right, counts every mark in every session, whatever the tab
  bar. A tab with several marked panes shows the most urgent (✗, then
  •, then ✓); a newer mark on a pane replaces its older one. Looking at
  the pane clears its mark: switch to its tab or session, or bring
  Ply's window back to the front. Marks survive plyd's in-place
  upgrades; they don't survive a restart.
- **Notices.** A command that ran at least `[notify]
  min_seconds` (10) also puts up a notice. It leads with the tab,
  named as the tab bar shows it: "build finished" or "build failed
  (exit 1)", then "work · build · pane 1" and "cargo test · ran 3m
  12s" ("Tab 2" and "pane 1" where you haven't named them). A program
  going quiet says "build went quiet", with "claude · ran 4m 12s",
  at most once every 30 seconds per pane. A bell or a program's
  notification goes up whatever it took ("build wants attention", with
  the program's own text), at most once every 10 seconds per pane. It
  goes up whichever other tab or session you are on, and with several
  Ply windows open, one shows it (the one with the keyboard); with none
  open there is only the mark. Nothing about the tab you are on goes
  up, not even about a pane of it hidden behind a zoom or in a stack.
- **Toasts.** With Ply's window in front, the notice is a toast Ply
  draws itself, top right over the panes, read like a desktop banner:
  a solid blue card (the theme's blue made dark enough for white text,
  else the blue of dunst's banners), the title in bold, the program's
  words or the command under it, then where it came from (`work ·
  build · pane 1`) dimmer, and `Esc dismiss` under the stack. A stripe
  down a toast's left edge says what happened: green finished, red
  failed, yellow wants you. The title wraps over up to two lines and
  the words over up to four, so a message like Claude Code's shows
  whole; only past that is it cut with `…`. A toast is at most about
  50 columns wide. The newest three show, newest on top, as many as
  fit the window's height, and the line under them counts the rest
  ("+2 more · Esc dismiss"); a newer notice from a pane replaces its
  toast. A toast stays until you press **Esc** (one
  press takes the newest, and that Esc never reaches the pane: Claude
  Code, say, won't be interrupted by it), go to its tab, or click it,
  which goes to its pane; clicking the `Esc dismiss` line takes them
  all. Going to other tabs, leaving Ply and coming back, more notices,
  or the program getting busy again don't take one down. Esc keeps its
  usual meaning in Ply's own modes and overlays (copy mode, help, the
  palette, a question, a pending ⌘p / ⌘g group); with no toast up it
  goes to the pane as ever. `toast = 8` makes them go after 8 seconds
  instead; `toast = "off"` draws none. A window narrower than 30
  columns or shorter than 6 rows draws none.
- **Desktop banners.** With Ply's window in the background, the notice
  is a desktop banner instead, and waits as a toast for when you come
  back (timed toasts count their seconds from then); if you come back
  to its tab, it was seen and doesn't show. On macOS the
  banners are Plyterm's own: the first one asks for permission, and
  they are switched in System Settings › Notifications › Plyterm (a
  window started outside Plyterm.app, or refused permission, falls
  back to `osascript`, which macOS files under Script Editor). Clicking
  a banner goes to its pane. On Linux it is `notify-send`, when
  installed. `desktop = false` turns off only the banners.
- **Going back.** **⌘g n** (`last notice` in the palette) goes to the
  pane of the newest notice this window showed, its toast up or not;
  pressed again within a few seconds, to the one before, back through
  the last ten.
- **Peeking.** **⌘g p** (`peek`) puts another pane of this session
  over yours, live, about 70 % of the window, without leaving the pane
  you are in: read what a Claude session in another tab said, answer
  it, carry on. It opens on a list of the session's other panes, each
  row `tab · program · title` with its mark, the marked ones first
  (newest mark first), then the most recently busy; type to narrow,
  Enter peeks. **⌘g P** (`peek newest`) skips the list for the pane
  with the newest mark; `peek <tab name>` (or its number) in the
  palette for that tab's pane.
  - The title strip names the tab, the program and the directory.
    The pane keeps its own size: one bigger than the peek is shown
    from its bottom left, where the prompt is, and the title says
    `cropped`. ↑ ↓ (or `k` `j`) and PgUp / PgDn scroll its history,
    ← → (or `h` `l`) pan, End goes back to the bottom.
  - Keys go to the peek, never to the pane. **`i`** or **Enter** opens
    a one-line field, `send to <tab>:`; Enter there types the line
    and a Return into that pane alone, even in a synchronized tab,
    and the peek stays so you can watch the answer. A paste of more
    than one line is refused, saying so. Esc closes the field, then
    the peek (`q` too).
  - **Tab** / **⇧Tab** go to the next pane in the list, **`g`** goes
    to the pane for real (its tab, its focus) and closes the peek.
  - Looking is seeing: while the peek shows a pane and Ply has the
    keyboard, the pane's mark (and its toast) goes, as if you had
    gone to its tab. Nothing of a peek is kept once it closes.

Where they come from:

- **Commands:** the shell integration's prompt marks (`OSC 133`). A
  shell without the integration gives no command marks.
- **Programs:** the bell, `OSC 9` (iTerm2's notification), `OSC 777 ;
  notify ; title ; body` (Ghostty's, rxvt's) and `OSC 99` (kitty's).
  Panes say `TERM_PROGRAM=ghostty`, so Claude Code's default
  notification channel picks Ghostty's, `OSC 777`: when it finishes or
  waits for your permission or input in another tab, its tab gets a •
  and the desktop says what it said.
- **Going quiet:** a program that says none of these when it is done
  (Claude Code between turns, a REPL running a job, a TUI). It counts
  as finished when it printed for at least `min_seconds` (10), never
  pausing longer than `quiet_seconds` (5), and then printed nothing
  for `quiet_seconds`. What a program prints within a second of a key
  you sent it is its answer to you, not work, so typing in a pane
  never makes it busy. A shell at its prompt is left to the prompt
  marks, and a command those marks report isn't reported twice. It is
  a guess from the outside: a build that prints nothing for a while
  mid-way looks finished too; raise `quiet_seconds` if that happens to
  you, or set it to 0 to turn this off.

```toml
[notify]
enabled = true       # marks, toasts and banners; `notify off` in the palette
toast = "stay"       # a notice stays in the window until Esc or you visit
                     # its tab; a number is seconds (toast = 8); "off": none
min_seconds = 10     # a finished command is reported from this long
quiet_seconds = 5    # busy, then this long silent: finished (0: off)
desktop = true       # a banner while Ply is in the background
sound = false        # the banner plays the system sound
```

To go back to toasts that time out, one line: `toast = 8`.

`notify on` / `notify off` in the palette switches it and saves it to
`config.toml`. Every window and plyd follow an edit within seconds.

## The command palette

`⌘:` (`palette`) opens it; type a command and Enter. Esc cancels.

```
split | sp            split the focused pane downward
vsplit | vsp          split the focused pane to the right
new pane              new pane (split right)
close | x             close the focused pane
focus left|right|up|down|next
resize left|right|up|down | grow | shrink
move pane [dir]       swap the pane with its neighbour
zoom                  toggle zoom of the focused pane
sync                  toggle synchronized input for the tab
break pane            move the pane to its own tab
float | embed         move the pane into / out of the floating layer
floating              show / hide the floating layer
new floating pane     spawn a shell as a float
move float <dir>, grow float, shrink float
stack | unstack       stack the pane with its sibling / split it back out
new stacked pane      spawn a shell stacked on the focused pane
stack next | stack prev
layout even-horizontal|even-vertical|main-vertical|main-horizontal|tiled|next
layout master         toggle dwm tiling for the tab: a master pane left, the rest stacked right
promote | master      make the pane the master (dwm zoom); from the master, the next pane takes over
masters + | masters - one more / one fewer pane in the master column (dwm's nmaster)
new tab, close tab, next tab, prev tab, tab <n>, move tab left|right
rename pane | rename tab <name> | rename session <name>
sessions              the sessions sidebar, searching (Cmd+o)
new session <name>    create / switch to a session
copy mode             enter copy mode
copy | paste
search | find         incremental scrollback search
scroll up|down|page up|page down|half up|half down|bottom
prompt prev | prompt next
copy output           copy the last command's output
fix last              ask the AI pane for a corrected version of the last failed command
history               every pane's commands, newest first (Enter types one, ⇧Enter runs it)
dirs                  directories by frecency (Enter cds the pane there)
clear history         forget the command history (sessions are untouched)
peek [<tab name>]     look at another pane of this session and send it one line, without leaving yours (bare: pick the pane)
peek newest           peek at the pane with the newest mark (finished, failed, asking)
files | open          file picker
rg | grep             ripgrep picker
ai | ai down          open the AI sidecar right / below
theme <name>          switch theme and save it (built-in, Ghostty name, or file)
themes                theme picker with live preview; Enter saves, Esc reverts
font <family>         switch font and save it (any installed face)
fonts                 font picker with live preview; Enter saves, Esc reverts
font size <pt>        set and save the size; font bigger | smaller | reset zoom this run
keys                  show the key hint for this level and hold it (Tab: next page; Esc closes)
decorations           toggle the title bar (⌘b); see `[window] titlebar`
maximize              toggle maximized
fullscreen            toggle fullscreen (⌃⌘f)
mode <name> | normal  enter / leave a key mode
help                  the help overlay
clear all sessions    wipe every session on the daemon
inspect               the pane's terminal state, plyd and window side by side, to the clipboard
probe keys            show what the next keys send instead of sending them (Esc ends)
```

The same words are what `[keys]` bindings map to.

## The AI sidecar

**`⌘i`** (`ai`) toggles a `ply-ai` pane to the right; **`⌘g i`**
(`ai down`) one below. A second press closes it.

If you have text selected in copy mode when you press `⌘i`, that
selection is sent into the sidecar as context: it prints under a
`selection captured` heading and is combined with your first prompt.

**`⌘g x`** (`fix last`) is for the command that just failed. It opens
a new sidecar below (an open one closes; the new one resumes its
history) with the command line, its exit status, the cwd
and the last 200 lines of its output (under `context captured`), and
asks for the corrected command in one code block without waiting for
you to type. `/paste` types the answer into the pane, `/run` runs it.
It does nothing but say why when the pane has no shell integration,
a command is still running, or the last command succeeded.

Every sidecar opened from a pane also gets **terminal context**: that
pane's directory, the last command's exit status and output, and the
visible screen, refreshed whenever the pane returns to a prompt. It
is sent with each turn and kept out of the on-disk history.

For any provider not on this machine (anything but `localhost`,
`127.x`, `::1`), secret-looking text in the context, your question and
the earlier turns (API keys, tokens, private key blocks, `PASSWORD=…`
style assignments) is replaced with `[redacted]` before it is sent, and
a dim `[N secrets redacted before sending to …]` line says so. Ollama
on localhost gets the text unchanged; the list of patterns is in
`docs/security.md`.

The sidecar **knows plyterm**: its system prompt describes the
multiplexer, palette, config and providers, and each launch hands it
your live key bindings and the palette list
(`~/.ply/run/keymap.txt`). Ask "how do I float this pane?" and it
answers with the chord you actually have bound, with any provider.

### Slash commands inside the pane

| Command          | Effect                                                                  |
| ---------------- | ----------------------------------------------------------------------- |
| `/models [name]` | List installed Ollama models. With a name, switch right away.           |
| `/ctx [on\|off]` | Show / toggle the terminal context sent with each turn.                 |
| `/paste`         | Type the last answer's code block into the origin pane (no Enter).      |
| `/run`           | Same, and press Enter. Nothing runs without one of these two.           |
| `/keys`          | Print plyterm's current key bindings and palette commands.                 |
| `/diff`          | Open the last answer's diff in a viewer pane beside the origin pane.     |
| `/reset`         | Clear history (in-memory **and** the per-session log file).             |
| `/q` / `/quit`   | Close the pane.                                                         |
| `/help`          | Reminder list.                                                          |

Colon prefixes (`:models`, `:q`) also work.

### Picking a provider

Default is Ollama, no API key needed (`brew install ollama`,
`ollama serve`, `ollama pull llama3.2`). Configure others in
`~/.ply/config.toml`:

```toml
[ai]
default = "ollama"

[ai.providers.ollama]
kind = "ollama"
# url   = "http://localhost:11434"
# model = "llama3.2"   # omit → auto-detect from `ollama list`

[ai.providers.aalpaca]
kind  = "aalpaca"      # local, policy-gated, Ollama-compatible
url   = "http://127.0.0.1:11435"
model = "qwen3-30b-a3b"
# bin  = "/path/to/aalpaca"   # if not on PATH; `aalpaca serve` is started for you
# config = "/path/to/aalpaca.toml"
# tier = "default"

[ai.providers.claude]
kind        = "anthropic"
api_key_env = "ANTHROPIC_API_KEY"
model       = "claude-sonnet-4-6"

[ai.providers.gpt]
kind        = "openai"    # also any OpenAI-compatible gateway via `url`
api_key_env = "OPENAI_API_KEY"
model       = "gpt-4o"

[ai.providers.copilot]
kind  = "copilot"         # GitHub Copilot via the gh CLI
model = "gpt-4o-mini"
```

Switch with `default = "..."`, or per launch with
`ply-ai --provider claude`. Resolution order: `--provider` → active
profile's `default` → `[ai].default` → first provider.

### Profiles — home vs work

```toml
[ai]
default_profile = "home"

[ai.profiles.home]
default = "ollama"

[ai.profiles.work]
default = "copilot"
```

Active profile: `ply-ai --profile work` → `PLY_AI_PROFILE` →
`[ai].default_profile`.

### GitHub Copilot

`kind = "copilot"` needs the `gh` CLI logged in and a Copilot license
on that account. Optional knobs for corporate policies: `gh_bin`,
`editor_version`, `integration_id`, `token_exchange_url`. Tokens are
exchanged per session and never written to disk.

### Chat history

`~/.ply/ai_history/<session>.jsonl`, append-only; `/reset`
truncates it. Reopening the sidecar resumes the conversation. Running
`ply-ai` from a plain shell keeps everything in memory.

### Standalone use

```sh
ply-ai --once "explain $(cat err.log)"
ply-ai --provider aalpaca --model qwen3-30b-a3b
ply-ai --list-models
ply-ai --help
```

## Configuration recipes

`~/.klugutils/data/ply/config.toml`; every section optional. Every
option Ply reads is in `config.example.toml` beside it, commented at
its default (`ply config-template --example` prints it): Ply keeps that
file current and never rewrites your `config.toml` for it. See the
README's [Configuration](../README.md#configuration).

### Look like Ghostty with Dracula at 85% and blur

```toml
[theme]
preset     = "dracula"
bg_opacity = 0.85

[window]
blur       = 20
decorations = false
maximized  = true
```

### Pick a theme

`themes` in the palette opens a picker; each theme is drawn on the
whole window as you move through the list. Enter writes it to
`[theme] preset` in `config.toml`, so it is there next launch; Esc
puts the old one back. `theme tokyo night` does the same for a name
you already know.

Built in, so nothing needs installing: `ply`, `dracula`, `one_dark`,
Tokyo Night (and Storm, Moon, Day), Catppuccin Mocha and Latte,
Gruvbox Dark and Light, Nord, Monokai Pro and Classic, Solarized Dark
and Light, Rose Pine, Kanagawa Wave, Everforest Dark, GitHub Dark and
Light, Ayu Mirage, Night Owl, Snazzy, Material Ocean. Spelling is
loose: `tokyo-night`, `TokyoNight` and `Tokyo Night` are one theme,
and a family word (`monokai`, `catppuccin`, `gruvbox`) means its
headline variant.

Any other theme: drop a Ghostty-format file in `~/.ply/themes/` (its
file name is the theme's name), or give a path. With Ghostty installed
its 400+ bundled themes are in the list too.

```toml
[theme]
preset = "Catppuccin Mocha"     # or a file in ~/.ply/themes/, a Ghostty
                                # theme name, or a path to a theme file
```

### Pick a font and size

`fonts` lists every installed monospace face and previews each one on
the window as you move; Enter saves it to `[font] family`, Esc
reverts. `font JetBrains Mono` does the same by name. `font size 15`
sets and saves a size (`13.5` works); the line height follows it
unless you set one. `⌘=` and `⌘-` zoom a point at a time for this run
only, `⌘0` goes back to the file (`font bigger`, `font smaller`,
`font reset` are the same words in the palette).

```toml
[font]
size        = 14.0
line_height = 18.0              # optional; follows size when left out
family      = "Iosevka"         # any installed face; setting one avoids
                                # a fallback scan and keeps typing snappy
ligatures   = true
```

### zellij muscle memory

```toml
[keys]
preset = "zellij"
```

### Initial window size

```toml
[window]
cols = 120
rows = 40
```

### Padding

```toml
[window]
padding   = 4   # the default: logical px left and right of the grid
padding_y = 0   # the default: above and below it
```

With `padding_y = 0` the first row starts at the window's top edge and
the bottom keeps only what is left of a row (always less than one
line). Both are clamped to 0..64. A program that paints its own
background (an editor with a theme) fills the side padding next to its
first and last columns too, so it reaches the window's edges.

Panes side by side or one above the other are told apart by one line
between them, never two, and no line runs along the window's edges:
the window's edge is the line there. The lines along the focused
pane's sides are drawn in the accent colour (`border_active`), the
rest muted (`border_inactive`); where the focused pane's side meets
the window's edge, a short accent bracket turns from the line along
that edge into the pane, so with two panes you can still tell which
side has the keyboard. A tab showing one pane (a zoomed one too) draws
no lines: there is nothing to tell it from, and a window manager that
outlines the focused window draws the only line. Floating panes keep a
frame of their own.

### Opaque window

```toml
[theme]
bg_opacity = 1.0
```

### Tab bar

```toml
[window]
tab_bar = "sidebar"   # the default; or "hidden", "bottom", or "top"
```

`"sidebar"` and `"hidden"` give the grid the whole window. The
session and its tabs come up in a popup, in the which-key sheet's
style, for a moment after you switch tab or session; daemon refusals
and a staged diff file show there too, and a sticky mode (resize,
move) or SYNC gets a badge in the bottom-right corner. They differ in
what `⌘t` / `⌘s` show: `"sidebar"` opens the searchable sessions ▸
tabs panel at the top left (see [Tabs](#tabs)), `"hidden"` the
popup on top of the group's which-key sheet.
`"bottom"` draws the strip along the bottom edge, with the which-key
sheet and the `:` palette opening above it; `"top"` is the strip where
it used to be, always on. A change applies when you save the file.

### Full screen

```toml
[window]
fullscreen = "overlay"   # or "native", the default
```

Control+Command+f toggles full screen. `"native"` is the green
button's: the window gets a Space of its own, which has only black
behind it, so a see-through window loses the desktop. `"overlay"`
covers the whole screen, menu bar included, in the Space you are in,
so the desktop still shows through. It has no slide animation and no
separate Space to swipe to. Linux ignores the key. Any other value is
refused with a warning naming the two, and the window keeps `"native"`.

### Title bar

There is none by default (`decorations = false`): the panes start at
the window's top edge, and a tiler such as Tatami places the window.
Cmd+b (`borders` in the palette) toggles it for this run. To keep it:

```toml
[window]
decorations = true
```

With `decorations = true` (or after Cmd+b) the traffic lights float
over plyterm's own canvas, over the terminal's colours, with no title
text: the Ghostty look. With `tab_bar = "top"` they sit in the tab
strip, which grows to the title bar's height with its chips starting
right of the lights; otherwise the grid starts below their band. Drag
the strip or that band to move the window; the strip works on a
borderless window too. For the plain system bar above the window
instead:

```toml
[window]
titlebar = "native"
```

### Clipboard reads by programs in panes

A program in a pane can ask the terminal for the clipboard with OSC 52;
neovim's OSC 52 provider pastes over ssh this way. So can anything
else in a pane, including the remote host at the other end of an ssh.
The first time a program asks in a session, ply asks you on the sheet
at the bottom of the window, naming the pane, what runs in it and its
title (over ssh the title usually names the host):

```
pane 2 (ssh · vg@box: ~/src) wants to read your clipboard. allow for this session?
  y       allow clipboard reads for this session
  n Esc   refuse them for this session
```

`y` lets every pane of the session read it until the window closes or
moves to another session; `n` or Esc refuses them all, and each asker
gets an empty clipboard, as if the terminal had no OSC 52. Enter, and a
`y` in the first moment the sheet is up, don't count: it opens on its
own, maybe while you are typing. The question waits while the palette,
a picker or a ⌘ group is open, and the program waits with it. Writes
(a program setting the clipboard) are never asked about.

```toml
[clipboard]
osc52_read = "ask"     # default; "allow" answers every query, "deny"
                       # answers with an empty clipboard (true / false
                       # from 2.8 still mean allow / deny)
```

### Debug logging

```sh
RUST_LOG=info ply 2> plyterm.log
RUST_LOG=ply_ai=debug,ply_gui=info ply 2> plyterm.log
PLY_LATENCY=1 ply                    # per-frame render timings
```

## Diagnostics

[UPGRADING.md](UPGRADING.md) walks through checks with expected output
and the fix for each; the short version:

```sh
ply --version
ply ls                     # what sessions does the daemon know about? With two or
                           # more windows on one: "N clients, sized to the smallest
                           # (cols×rows)" — the bigger windows show empty space
pgrep -laf plyd            # is the daemon running? from which binary?
gh release view v3.11.1 --repo dhishumb/plyterm --json assets
```

- A version or protocol mismatch between `plyterm` and a running `plyd`
  restarts the daemon automatically on launch.
- Image previews refusing to render in a third-party tool: open a
  fresh pane first (detection env only reaches shells spawned after
  launch); `chafa some.png` is the direct check.
- `⌘i` opens and closes at once: `ply-ai` is not next to `plyterm` and
  not on `PATH`. `PLY_AI_BIN=/path/to/ply-ai ply` overrides.
- AI sidecar problems: the per-session history file is the first
  place to look; malformed lines are logged, never fatal.

### If the prompt looks wrong

Typed text drawn over the prompt, spaces that don't show, a command that
runs as something other than what you typed: look before you clear the
screen or press Enter, because a redraw erases the evidence. Don't type
into the pane; both of these leave it alone.

1. **The pane's state.** With the pane focused, open the palette (`⌘:`)
   and type `inspect`. The report goes to the clipboard and the band
   says whether plyd and the window agree. From another tab or
   terminal, `ply inspect <pane id>` prints the same (`ply ls --json`
   lists pane ids; `ply inspect --session <name>` takes that session's
   focused pane). Opening a split next to the pane resizes it, which
   makes the shell redraw: use a new tab or another terminal.
2. **What your keys send.** Palette, `probe keys`, then press the keys
   that misbehaved (Option+Space, Space, …). Each shows in the band
   instead of reaching the pane: the key, the modifiers Ply saw, the
   bytes it would send (`SP`, `ESC SP`, `NUL`, `CSI 32;3u`) and the
   encoding in effect. Esc ends it; it also ends after 12 keys or 15 s
   without one. Nothing is sent, logged or kept.

The report has the pane's size, cursor and whether a wrap is pending
(text reached the last column and the next character starts a new row),
every mode that changes what keys send or where text lands (application
cursor keys, autowrap, bracketed paste, mouse and focus reporting, a
held synchronized update, the DEC graphics charset, the scroll region),
both kitty keyboard stacks, and every cell of the cursor's row and the
prompt's row (shell integration marks it) with its code point and width.
A cell Ply made wider than its character (`/2 (base 1)`, an emoji
variation selector) is where Ply and a shell counting with the system's
`wcwidth` disagree. Lines that differ between plyd and a window start
with `!`. The report holds those two rows and nothing else of the
screen, no scrollback; it is never logged. Paste it into a bug report
with what the probe showed.

### If a window stops responding

A window drawing at the wrong size, or that seems deaf to keys, can be
set right from anywhere else: another terminal, an ssh login, a text
console.

```sh
ply window heal dev            # the window(s) on session dev
ply window heal                # every open window
ply window heal --reopen dev   # close it instead; prints `ply attach dev`
```

`heal` tells the window to redraw at its real size, let go of any key
it thinks is held and leave any key mode. If it still doesn't answer,
`--reopen` closes it and prints the command that opens a new one.
Neither talks to `plyd` or signals it, so it works while the daemon is
busy, and every shell keeps running: the shells live in `plyd`, not in
the window.

A window from before `ply window heal` has nothing to answer it with:
`heal` closes it, as `--reopen` would. Its shells survive; `ply attach
<session>` brings them back.

## Uninstalling

```sh
rm ~/.local/bin/{ply,plyd,ply-ai}
rm -rf /Applications/Plyterm.app
rm -rf ~/.ply/               # also drops every session, config and AI history
```
