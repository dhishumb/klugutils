<p align="center">
  <img src="assets/plyterm-256.png" alt="plyterm" width="200" />
</p>

<h1 align="center">plyterm</h1>

<p align="center">
  A GPU-rendered terminal with a built-in tmux-style multiplexer,
  vim-flavored copy mode, an AI sidecar, and full Kitty graphics support.
</p>

<p align="center">
  <a href="https://github.com/dhishumb/plyterm/releases"><img alt="release" src="https://img.shields.io/github/v/release/dhishumb/plyterm?display_name=tag&style=flat-square"/></a>
  <a href="LICENSE"><img alt="license" src="https://img.shields.io/badge/license-MIT-blue?style=flat-square"/></a>
  <img alt="platform" src="https://img.shields.io/badge/platform-macOS%20%C2%B7%20Linux-lightgrey?style=flat-square"/>
</p>

> Built with [Claude](https://claude.ai). Most of the implementation work — and
> a fair amount of these docs — came out of pair-programming sessions.

> **First time here?** Read [Quick start](#quick-start) →
> [First five minutes](#first-five-minutes) → keep
> [Troubleshooting](#troubleshooting) open. If something breaks, see
> [Filing a bug](#filing-a-bug).

## Contents

- [What you get](#what-you-get)
- [Quick start](#quick-start)
  - [Install from a release](#install-from-a-release)
  - [Build from source](#build-from-source)
- [First five minutes](#first-five-minutes)
- [Architecture](#architecture)
- [Keybinds](#keybinds)
- [AI sidecar](#ai-sidecar)
- [Image previews](#image-previews)
- [Sessions](#sessions)
- [Copy mode + selection](#copy-mode--selection)
- [Configuration](#configuration)
- [Troubleshooting](#troubleshooting)
- [Filing a bug](#filing-a-bug)
- [Going deeper](#going-deeper)

## What you get

A single workspace producing three binaries:

- **`ply`** — the GUI client. winit + wgpu + glyphon; cosmic-text glyph
  shaping via a rayon pool; full Kitty graphics protocol (transmit,
  place-by-id, deletes, z-ordering, cell coverage, LRU eviction).
- **`plyd`** — the daemon. Owns PTYs, persists sessions in an encrypted SQLCipher file,
  keeps session state across GUI restarts.
- **`ply-ai`** — the AI sidecar binary. Streams chat from Ollama
  (default), aalpaca, Anthropic, GitHub Copilot, or any
  OpenAI-compatible endpoint, with profiles to switch per environment.
  Spawned as a pane command by the GUI via `⌘i`; it knows plyterm's
  features and your live key bindings.

Features at a glance:

- **Multiplexer** built in — sessions, tabs, splits, floating panes,
  layout presets, zoom, sync input, attach/detach, several windows on
  one session with independent focus; layouts persisted across
  restarts, panes come back with a clean prompt in their directory.
- **Keymaps** — ⌘ chords by default, or `preset = "zellij"` for
  zellij's `Ctrl+p/t/n/h/s/o/g` modes; every chord overridable.
- **GPU rendering** — wgpu textured-quad pipeline + glyphon for text,
  parallel row-reshape on a rayon pool. p95 frame time ~60 ms on a
  full 76×302 maximised grid.
- **Vim-style copy mode** — `⌘g [` enters; vim motions (`hjkl`,
  `w b e`, `0 ^ $`, `gg G`, `H M L`, `{ }`, counts) with or without a
  selection; `v` / `V` / `Ctrl+v` select; `y` yank; selection-aware
  actions for delta diffs (`d`) and trash (`t`).
- **Fzf/ripgrep overlays** — `⌘e` file picker, `⌘f` ripgrep (both
  with previews), `⌘:` command palette, `⌘g /` scrollback search.
- **Shell integration** — automatic for zsh: prompt jumps, copy last
  output, pickers in the pane's directory, `⌘`-click on paths and
  links.
- **Finished-task notices** — a command that finishes, or a program
  (Claude Code) that asks for you, in a tab or session you aren't
  looking at marks its tab ✓ / ✗ / • and, past 10 seconds, puts up a
  toast in the window's corner that stays until Esc (a desktop banner
  too while Ply is in the background); `⌘g n` goes to its pane.
- **AI sidecar** — `⌘i` opens a streaming chat pane that sees the
  pane's directory, last command output and screen, and can type or
  run its answers back into the pane. Selection in copy mode rides
  into the prompt as context. History per plyterm session.
- **Inline images** — Kitty graphics protocol implementation
  passes [ratatui-image] cap-detection so chafa-free yazi, kludge,
  and direct `kitty +kitten icat`-style emitters all just work.
- **Themes and fonts** — Tokyo Night, Catppuccin, Gruvbox, Nord,
  Monokai, Solarized, Rosé Pine, Kanagawa, Everforest, GitHub, Ayu,
  Night Owl, Snazzy, Material and Dracula built in, plus any of the
  400+ Ghostty themes by name and any Ghostty-format file dropped in
  `~/.ply/themes/`. `themes` and `fonts` pickers preview on the whole
  window as you move and save your pick to `config.toml` on Enter;
  `⌘=` / `⌘-` zoom the font. Opacity and macOS blur configurable.

[ratatui-image]: https://github.com/benjajaja/ratatui-image

## Quick start

### Prerequisites

- **macOS 13+** (Apple Silicon builds are published; Intel builds
  from source) or **Linux** (X11; Vulkan, else OpenGL), from source.
  On Linux the state key goes in the Secret Service (gnome-keyring);
  see [Installing and upgrading](docs/USER_GUIDE.md#on-linux).
- **GitHub CLI** logged in (`brew install gh && gh auth login`). The
  repository is private, so release downloads need it.
- **zsh** for automatic shell integration (other shells work, without
  prompt marks).
- Optional, auto-detected: `ollama` (local AI), `fd` and `rg` (faster
  pickers), `delta` and `gtrash` (copy-mode `d` / `t`), `chafa` /
  `yazi` (image previews). A monospace font you like; set
  `[font] family` to skip the fallback scan.
- Building from source only: Rust 1.85+ via https://rustup.rs and,
  on macOS, the Xcode command line tools.

### Install from a release

```sh
VERSION=3.18.0
gh release download v${VERSION} --repo dhishumb/plyterm -p '*.tar.gz'
tar xzf ply-${VERSION}-aarch64-apple-darwin.tar.gz
cd ply-${VERSION}-aarch64-apple-darwin
PLY_BIN=. ./scripts/install.sh          # first-time install
# or
PLY_BIN=. ./scripts/install.sh --upgrade # binary-only update, config untouched
```

`install.sh` puts the three binaries (`plyterm`, `plyd`, `ply-ai`) in
`~/.local/bin/` (override with `PREFIX=/usr/local`), warns if that is
not on your `PATH`, and on a first install seeds
`~/.ply/config.toml` (`PLY_CONFIG_DIR=<dir>` to relocate).

On macOS the three binaries live in `Plyterm.app` (`/Applications`, or
`~/Applications` where that isn't writable), signed with a local
certificate, and `~/.local/bin/{ply,plyd,ply-ai}` are links into it.
What programs in your panes ask macOS for (Screen Recording,
Automation, …) is asked as Plyterm, granted once, and kept across
upgrades. Drag the app onto the Dock once to pin. `PLY_NO_APP=1`
installs bare binaries instead; `PLY_SKIP_CODESIGN=1` skips signing
(grants then don't survive an upgrade).

```sh
ply --version   # → ply 3.18.0
ply             # or: open -a Plyterm
```

**Upgrading**: download the new tarball and run the `--upgrade` line —
from inside plyterm is fine; it never ends a running shell. If the
daemon (`plyd`) is unchanged, the installer relaunches just the window
and every shell keeps running. If the daemon changed, the running
daemon switches to the new build in place and every shell keeps
running too (`upgrade` in the palette, `⌘;`, does it by hand). A daemon
from before that feature can't switch; then the installer restarts
nothing: type `restart now` in the palette when you're ready — every
shell ends, sessions, tabs and scrollback come back. It first has the
new daemon read the saved sessions' key (macOS may ask once) and stops
nothing if it can't. A daemon that can't read it runs with your saved
sessions locked, not lost: every window says so in a band at the top,
and `unlock` in the palette (or `ply store unlock`) brings them back
without a restart. Quitting and
reopening plyterm also replaces a daemon from an older release, via the
version handshake. `PLY_NO_RELAUNCH=1` leaves a running plyterm alone.

### Build from source

```sh
git clone https://github.com/dhishumb/plyterm.git
cd plyterm
git checkout v3.18.0
./scripts/install.sh                          # builds, installs, seeds config
SKIP_BUILD=1 ./scripts/install.sh --upgrade   # later: reuse target/release
```

Or skip the install script and run dev builds in place:

```sh
cargo run --release -p ply-gui
```

## First five minutes

1. **Launch plyterm.** It re-attaches to the last session you used (or
   creates `default`); a second window opens a session with no window on
   it instead of sharing that one, and after a restart each window macOS
   brings back returns to the session it had. Your zsh setup runs as usual; plyterm's hooks load
   after it.
2. **Pick a keymap.** The default is unshifted ⌘ chords, nothing longer
   than two keys:
   `⌘p` `⌘t` `⌘s` `⌘g` then one letter does everything else (pause and a
   which-key sheet shows the letters; hold ⌘ alone for the rest). Coming from zellij, put `[keys] preset = "zellij"`
   in `~/.ply/config.toml` and relaunch: `Ctrl+p` pane, `Ctrl+t` tab,
   `Ctrl+n` resize, `Ctrl+h` move, `Ctrl+s` scroll, `Ctrl+o` session,
   `Ctrl+g` lock. Presets are TOML files — `ply keymap ply` prints one.
3. Press **`⌘?`** for the help overlay — what you can type into (the `⌘:` palette and its commands, the finders) first, then the live keymap, per group; type to filter.
4. Press **`⌘d`** to split right, **`⌘⇧p`** to split down, move focus
   with **`⌘⇧arrows`** (or `⌘h/j/k/l`), resize with **`⌘arrows`**; `new tab`, `float`, `layout tiled` from the
   **`⌘:`** palette.
5. Press **`⌘i`** to toggle an AI sidecar — needs Ollama running
   locally (`brew install ollama && ollama serve` once;
   `ollama pull llama3.2` for a starter model). Ask it "what key does
   X?" — it has your bindings. See [AI sidecar](#ai-sidecar) for
   aalpaca / Anthropic / OpenAI / Copilot.
6. Press **Cmd+o** to open the sessions sidebar at the top left,
   already searching: type part of a session or tab name, `Enter`
   goes there. `new <name>` in the Cmd+: palette makes a new session.

The task-by-task reference is [docs/USER_GUIDE.md](docs/USER_GUIDE.md).

## Architecture

Workspace layout under `crates/`:

| Crate           | Owns                                                                |
| --------------- | ------------------------------------------------------------------- |
| `ply-gui`      | winit window, wgpu renderer, glyphon text, input dispatch, palette  |
| `ply-daemon`   | PTY ownership, session/window/pane lifecycle, encrypted persistence |
| `ply-protocol` | postcard wire types between GUI and daemon                          |
| `ply-term`     | ANSI parser (vte 0.13) + grid + scrollback + Kitty graphics decoder |
| `ply-mux`      | session/pane tree + layout math                                     |
| `ply-config`   | `~/.ply/config.toml` schema + defaults                             |
| `ply-finder`   | file walker / ripgrep wrapper / nucleo fuzzy matcher                |
| `ply-palette`  | `:`-prefix command parser                                           |
| `ply-ai`       | Ollama / aalpaca / Anthropic / OpenAI / Copilot streaming + REPL    |
| `ply-core`     | shared types (PaneId, color, etc.)                                  |

Full architectural detail in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Keybinds

The complete list is `⌘?` inside plyterm (fuzzy-searchable) — what
follows is the most useful subset. Two kinds of chord:

- **Fast paths**: one press, one action, for the things you do every
  minute — `⌘d` split right, `⌘w` close pane, `⌘z` zoom, `⌘n` cycle
  panes, `⌘←↑↓→` resize, `⌘⇧←↑↓→` (or `⌘hjkl`) move focus, `⌘[` `⌘]`
  `⌘1`-`⌘9` tabs, `⌘o` sessions, `⌘e` `⌘f` finders. Linux/Windows muscle memory
  works via `Ctrl+Shift` as a fallback.
- **Two keys, never three**: everything else is a ⌘ group chord and one
  letter — `⌘p` panes, `⌘t` tabs, `⌘s` sessions, `⌘g` go/find. There is
  no separate leader key to press first. Pause after a group chord and a
  which-key sheet, doom-emacs style, lists the letters; hold ⌘ by itself
  and it lists the direct chords, with the groups marked `+panes`. It
  never shows for a chord typed at speed. `Esc` backs out. `⌘p r` and
  `⌘p w` enter sticky resize / move modes (`hjkl` repeats until `Esc`).

Alt is never used by the default preset, so window managers like
AeroSpace keep it.

### Keymap files

Presets are TOML files. The built-ins are embedded; drop your own in
`~/.ply/keymaps/` and point `[keys] preset` at it. A file can `extends`
another, so "ply but with two changes" is three lines:

```sh
ply keymaps                              # list presets (built-in + yours)
ply keymap ply > ~/.ply/keymaps/mine.toml   # copy one to edit
```

```toml
# ~/.ply/keymaps/mine.toml
extends = "ply"
"cmd+y" = "split down"                  # add a fast path
[modes.panes]
"x" = ["close tab", "normal"]           # rebind a key inside the ⌘p group
```

```toml
# ~/.ply/config.toml
[keys]
preset = "mine"            # "ply" (default), "zellij", a name in ~/.ply/keymaps/, or a path
which_key_delay_ms = 300   # pause before the which-key sheet opens; 0 = at once
option_space = "space"     # Option+Space types a space; "escape" sends xterm's ESC SP
"cmd+d" = "split down"     # …or just override single chords here
[keys.modes.pane]          # per-mode overrides work the same way
"z" = ["zoom", "normal"]   # a list runs in order; "normal" leaves the mode
```

Action names are the same words the palette accepts (`split right`,
`focus left`, `new tab`, `mode scroll`, …). `[modes."*"]` in a keymap
file binds into every mode (that's how the `zellij` preset gives each
mode its `Ctrl+…` switches). The `zellij` preset mirrors zellij's
defaults: `Ctrl+p` pane, `Ctrl+t` tab, `Ctrl+n` resize, `Ctrl+s`
scroll, `Ctrl+o` session, `Ctrl+g` lock, `Alt+hjkl` focus, and the ⌘
chords still work.

### Groups (a ⌘ chord, then one letter)

**`⌘p` — panes**

| Key            | Action                                        |
| -------------- | --------------------------------------------- |
| `n` `d` `s`    | New pane / split right / split down            |
| `x` `z`        | Close pane / zoom                              |
| `f` `v` `c`    | Float ⇄ embed / stack ⇄ unstack / rename pane  |
| `b` `m`        | Break pane to new tab / move pane to…          |
| `t` `p`        | dwm master tiling (toggle) / promote to master  |
| `=` `-`        | More / fewer master panes (dwm's nmaster)      |
| `r` `w`        | Resize mode / move mode (sticky)               |
| `Space`        | Next layout                                    |

**`⌘t` — tabs**

| Key            | Action                                   |
| -------------- | ---------------------------------------- |
| `n` `x`        | New tab / close tab                      |
| `h` `l` `1-9`  | Prev / next / jump to tab                |
| `r` `y`        | Rename tab / sync input                  |
| `H` `L`        | Move the tab left / right                |

While the sidebar is up, `x`, `r` and `H` `L` act on the highlighted
tab, not the one you are in: `x` (or Backspace) closes it, in any
session (a tab with a program running asks first, and only `y`
closes it), `r` renames it in its row, `H` `L` move it within this
window's session. Command+t then `x` at speed still closes the current
tab: the highlight starts there.

**`⌘s` — sessions**

| Key     | Action                                    |
| ------- | ----------------------------------------- |
| `m`     | Move pane to… (same as `⌘p m`)            |
| `!`     | Wipe **all** sessions                     |

Pause on Cmd+s and the sidebar lists every session and its tabs, each
tab with the program in it (`j` `k`, `/` to search, Enter goes there,
`r` renames the highlighted row in place, `x` or Backspace on a
session deletes it after you answer `y`). Cmd+o opens it already
searching.

**`⌘g` — go / find**

| Key            | Action                                        |
| -------------- | --------------------------------------------- |
| `f` `g` `/`    | Files / ripgrep / search scrollback            |
| `[` `y`        | Copy mode / copy last command output           |
| `k` `j`        | Previous / next prompt                         |
| `t`            | Theme picker                                   |
| `a` `i`        | AI sidecar right / below                       |
| `x`            | Ask the AI to fix the last failed command      |
| `r` `d`        | Command history / recent directories pickers   |
| `n`            | The last notice's pane (again: the one before) |

Standalone: `⌘:` palette, `⌘?` (or `⌘/`) help, `⌘.` key sheet, `⌘u`
maximise, `⌘b` borders, `⌘i` AI, `⌘r` rename pane.

### Splits & panes

| Chord          | Action                                                |
| -------------- | ----------------------------------------------------- |
| `⌘d` `⌘p n`    | Split right / new pane                                |
| `⌘⇧p` `⌘p s`   | New split down (stacked)                              |
| `⌘w`           | Close focused pane                                    |
| `⌘⇧← → ↑ ↓`    | Move focus (also `⌘h ⌘j ⌘k ⌘l`)                       |
| `⌘← → ↑ ↓`     | Resize the active split                               |
| `⌘z` `⌘p z`    | Zoom the pane to the full window                      |
| `⌘r`           | Rename focused pane                                   |

### Tabs (windows)

A session holds one or more windows (tabs), each with its own pane
tree. `⌘t n` new tab, `⌘x` close tab, `⌘]` / `⌘[` next / prev, `⌘1`-`⌘9`
jump; `⌘t r` rename, `⌘p b` break pane out, `⌘t y` sync. From the palette:
`new tab`, `close tab`, `next tab`, `prev tab`, `tab <n>`, `rename tab
<name>`, `move tab left|right`, `zoom` (focused pane alone at full
size), `sync` (type into every pane of the tab at once), `break pane`
(move the focused pane into a new tab). With `preset = "zellij"` these live under
`Ctrl+t` (tab mode: `n` new, `x` close, `1-9` jump, `h/l` prev/next,
`r` rename, `s` sync, `b` break) and `Ctrl+p f` (zoom). There is no
tab bar by default, so the window is all terminal: switching tabs or
sessions brings up a popup at the bottom naming the session and its
tabs, and pausing on `⌘t` / `⌘s` opens a panel at the top left with
every session and its tabs — `j` / `k` (or the arrows) and Enter
jump to one, `/` searches, and the tab keys act on the highlighted
row.
`[window] tab_bar = "hidden"` puts the popup there instead of the
sidebar, `"bottom"` keeps a clickable strip on the bottom edge, and
`"top"` puts it where it was before 3.8.

**Floating panes**: `float` moves the focused pane into a layer drawn
above the tiles (centred, 60% of the window), `embed` puts it back,
`floating` shows / hides the layer, `new floating pane` spawns a shell
there, `move float <dir>` and `grow float` / `shrink float` adjust it.
zellij preset: `Ctrl+p w` toggle, `Ctrl+p e` float / embed, `Alt+f`
toggle, `Alt+n` in the layer opens another float, `Ctrl+h H/J/K/L`
nudges, `Ctrl+n f` / `F` grows / shrinks.

**Stacked panes**: `stack` puts the focused pane in a stack with its
neighbour (or splits it back out); `new stacked pane` adds a shell to
the stack. Only the active member shows its content, the rest collapse
to one-row title bars you can click; `↑`/`↓` focus walks the stack,
`stack next` / `stack prev` cycle it. zellij preset: `Ctrl+p s` toggle,
`Ctrl+p S` new stacked shell, `Alt+s` toggle.

**Diffs**: `diff` opens a viewer pane beside the focused one showing
`git diff` of its directory; `diff staged`, `diff HEAD~1`, `diff a b`
(two files), `diff x.patch`. Uses `delta` (side by side when wide),
else `bat -l diff`, else `less`; `q` closes the pane. Copy-mode `d` on
two paths opens the same viewer.

**Layouts**: `layout even-horizontal | even-vertical | main-vertical |
main-horizontal | tiled` rearranges the window's tiles (the focused
pane becomes the main pane); `layout next` cycles through them, which
is `Ctrl+p Space` in the zellij preset (tmux's prefix-Space).

**dwm tiling** is how a tab tiles by default: it keeps itself in
dwm's shape — a master pane on the left, every other pane stacked on
the right — through every change, not just once. `layout master`
(`⌘p t`) turns it off and on per tab; `[layout] tiling = "manual"` in
config.toml makes new tabs free-splitting instead. A new pane takes the
master spot and the old master heads the stack; closing a pane closes
the gap; `promote` (`⌘⏎`, `⌘p p`) is dwm's zoom and moves the focused
pane to master (from the master, the next pane takes over). `⌘←` `⌘→`
set the master's share, `⌘p w` with `hjkl` reorders, `float` takes a
pane out of the tiling and `embed` brings it back as master. `masters
+` / `masters -` (`⌘p =` / `⌘p -`) are dwm's nmaster: the first *n*
panes share the master column. A MASTER chip shows in the tab bar
when it is drawn (`MASTER×2` with two masters); any one-shot `layout`
turns it off.
A new pane joins the bottom of the stack, so the pane you are in keeps
its spot; `[layout] new_pane = "master"` in config.toml makes it take
the master instead, dwm's way. `masters = 2` is the count a tab starts
with.

### Sessions

| Chord    | Action                                                  |
| -------- | ------------------------------------------------------- |
| Cmd+o    | Sessions sidebar, searching: type a session or tab name, Enter goes there, Esc closes |
| Cmd+: `new <name>` | New session                                   |
| Cmd+s, a row, `r` | Rename that session (or tab) in place     |
| Cmd+: `rename session <name>` | Rename this session                |
| `⌘s !`    | Wipe **all** sessions on the daemon (with confirmation) |

Command+s, a session's row, `x` or Backspace, then `y` deletes one session
(its shells and saved state); any other key keeps it. Not this
window's session, nor one another window is on. From a shell:
`ply delete <name>`.

### Finders & palette

| Chord  | Action                                                                  |
| ------ | ----------------------------------------------------------------------- |
| `⌘e`   | File picker (`fd` if installed, else built-in walker; nucleo ranks)     |
| `⌘f`   | Ripgrep — `pat` for raw rg, ` filter` to fuzzy-refine: `rg pat \| fzf`  |
| `⌘:`    | Command palette — every action by name: `split right`, `new tab`, `move pane left`, `theme dracula`, `search`, … |
| `themes` (palette) | Theme picker: built-ins + every Ghostty theme, previewed live as you move; Enter saves it to `config.toml`, Esc reverts |
| `fonts` (palette) | Font picker: every installed monospace face, previewed live; Enter saves it. `font size 15` sets a size; `⌘=` `⌘-` `⌘0` zoom this run |

### Search

`⌘g /` searches scrollback in the focused pane (`search` in the
palette; `s` or `/` in the zellij preset's scroll mode). Type to search
incrementally, `Enter`/`↓` for an older match, `⇧Enter`/`↑` for a newer
one, `Esc` closes and leaves the viewport where it is.

### Selection & clipboard

| Chord     | Action                                          |
| --------- | ----------------------------------------------- |
| `⌘c ⌘v`   | Copy / paste                                    |
| Drag      | Mouse select                                    |
| `⌘g [`     | Enter vim copy mode (see [Copy mode](#copy-mode--selection)) |
| `Shift`+scroll | Scrollback                                |

### AI sidecar

| Chord  | Action                                                                              |
| ------ | ----------------------------------------------------------------------------------- |
| `⌘i`   | Toggle AI sidecar (right split); closes on second press                             |
| `⌘g i`  | Toggle AI sidecar (split below)                                                     |
| `⌘g x`  | Fix the last failed command: a sidecar below gets it, its exit status and output    |

With a copy-mode selection active, the selected text rides into the
new sidecar as context — your first prompt asks *about* it. `⌘g x`
asks for you: the answer is one code block, and `/paste` types it into
the pane (`/run` runs it).

### Misc

| Chord  | Action                                                          |
| ------ | --------------------------------------------------------------- |
| `⌘u`    | Toggle maximised window                                         |
| `⌃⌘f`   | Toggle fullscreen (`[window] fullscreen = "overlay"` keeps the desktop showing) |
| `⌘b`   | Toggle window decorations                                       |
| `⌘.`   | Show the one-row key hint for this level and hold it; again: next page (Esc closes) |
| `⌘?`   | Open the full help overlay                                      |
| `Esc`  | Close any overlay                                               |
| `⌘q`   | Quit (sessions live on; reattach next launch)                   |

## AI sidecar

`⌘i` runs `ply-ai` in a fresh pane. Providers + profiles:

```toml
# ~/.ply/config.toml
[ai]
default_profile = "home"   # PLY_AI_PROFILE env or `--profile <name>` overrides

[ai.profiles.home]
default = "claude"

[ai.profiles.work]
default = "copilot"        # ollama blocked at work? swap defaults per profile

[ai.providers.ollama]
kind  = "ollama"
url   = "http://localhost:11434"
# model = "llama3.2"        # optional; auto-picks from `ollama list` when omitted

[ai.providers.claude]
kind        = "anthropic"
api_key_env = "ANTHROPIC_API_KEY"
model       = "claude-sonnet-4-6"

[ai.providers.copilot]
kind  = "copilot"           # GitHub Copilot via the gh CLI; free models on a Copilot license
model = "gpt-4o-mini"
# editor_version  = "vscode/1.95.0"   # masquerade if your corp gates by Editor-Version
# integration_id  = "vscode-chat"      # default; rarely needs changing

[ai.providers.gateway]
kind        = "openai"      # any OpenAI-compatible gateway (corp gen-AI gateway,
url         = "https://gateway.example.com/v1"   # vLLM, DeepSeek, etc.)
api_key_env = "GATEWAY_TOKEN"
model       = "gpt-4o-mini"
```

Resolution order: `--provider <name>` → active profile's `default` →
`[ai].default` → first provider. Active profile picked by
`--profile <name>` → `PLY_AI_PROFILE` env → `[ai].default_profile`.

`kind = "aalpaca"` talks to [aalpaca](https://github.com/dhishumb/aalpaca)
(local, policy-gated, Ollama-compatible on 127.0.0.1:11435): it starts
`aalpaca serve` when nothing is listening, sends `x-aalpaca-user` so the
audit chain attributes every request, and reports policy denials as a
sentence. Set `bin` if `aalpaca` isn't on `PATH`, `config` for its
`--config`, and `tier` for a workload tier.

Every sidecar opened with `⌘i` also gets **terminal context**: the
origin pane's directory, the last command's exit status and output, and
the visible screen, refreshed whenever that pane returns to a prompt
(needs shell integration). It is sent with each turn and kept out of the
on-disk history. `/ctx` shows what would be sent, `/ctx off` stops it.
`/paste` types the last answer's code block into the origin pane (no
Enter); `/run` runs it. Nothing runs without one of those.

Slash commands inside the pane:

- `/models [name]` — list installed Ollama models (or print the
  current one for paid providers). With a name, switch immediately.
- `/reset` — clear chat history (in-memory **and** the on-disk log).
- `/q` · `/quit` · `/exit` — close the pane.
- `/ctx [on|off]` — show / toggle the terminal context.
- `/paste` · `/run` — type / run the last answer's code block in the
  pane the sidecar was opened from.
- `/keys` — print plyterm's current key bindings and palette commands.
- `/diff` — open the last answer's diff (a ```diff block) in a viewer
  pane beside the origin pane. The prompt asks the model to propose
  changes as unified diffs so this always has something to show.
- `/help` — list these.

The sidecar knows plyterm. Its system prompt describes the multiplexer,
the palette, the config file and the providers, and every launch from
`⌘i` / `ai` also hands it your **live key bindings** (preset plus
`[keys]` overrides, per mode) and the palette command list, written to
`~/.ply/run/keymap.txt`. So "how do I float this pane?" is answered
with the chord you actually have bound, not a guess. Any provider can
answer these: the knowledge is in the prompt, not the model. Ollama
requests ask for an 8k context so the prompt plus terminal context fit.

Chat history is per-ply-session at
`~/.ply/ai_history/<session>.jsonl`. Opening / closing the sidecar
resumes the same conversation; the banner reads
`resumed — N prior turns loaded`.

Standalone use outside plyterm:

```sh
ply-ai --provider claude --once "explain this stack trace" < trace.txt
ply-ai --list-models
```

## Shell integration

New zsh panes get plyterm's hooks automatically through a `ZDOTDIR` shim
(your own `.zshrc` runs first; nothing in your dotfiles changes). The
hooks emit OSC 7 (working directory) and OSC 133 (prompt marks), which
give you:

- `⌘g k` / `⌘g j` — jump to the previous / next prompt in scrollback
  (`prompt prev` / `prompt next` in the palette; `[` / `]` in the
  zellij preset's scroll mode).
- `copy output` in the palette — the last command's output to the
  clipboard.
- `⌘g x` (`fix last` in the palette) — when the last command failed,
  an AI sidecar opens below with the command line, its exit status and
  the last 200 lines of its output, and answers with the corrected
  command; `/paste` types it in. A replacement for `thefuck`.
- `⌘g r` (`history`) — every command any pane in any session ran,
  newest first, with its directory and a red badge when it failed.
  Enter types it at the focused pane's prompt, `⇧Enter` runs it. Kept
  in the encrypted state (50 000 commands), not a plaintext
  `~/.zhistory`; a command typed with a leading space is never kept.
- `⌘g d` (`dirs`) — the directories those commands ran in (or `cd`'d
  to), ranked by frecency the way zoxide does it; Enter `cd`s the
  focused pane there.
- `⌘e` / `⌘f` open in the pane's directory, not plyterm's.
- Copy-mode `d` (delta) and `t` (gtrash) only type into a pane that is
  sitting at a prompt, and only if the program is installed.
- `⌘`-click a URL, an OSC 8 hyperlink, or a `path:line` token to open
  it (files open in `$EDITOR` at that line).
- Finished-task notices: a command finishing in a pane you aren't
  looking at (another tab, another session, or Ply in the background)
  marks its tab ✓ or ✗, and one that ran 10 seconds or more puts up a
  notice. The bell and programs' own notifications (`OSC 9`, `777`,
  `99`: Claude Code's) mark it • and notify at once. With Ply in front
  the notice is a toast Ply draws top right, which stays until Esc
  (that Esc is not typed into the pane), a click on it, or a visit to
  its pane; `[notify] toast = 8` makes it go after 8 seconds. With Ply
  in the background it is a desktop banner, and the toast waits for
  you to come back. `⌘g n` (`last notice`) goes to the newest notice's
  pane, again for the one before. The corner badge counts the marks in
  every session; looking at the pane clears its mark. See the user
  guide.

Turn it off with `[shell] integration = false`, or source
`~/.ply/shell/ply.zsh` yourself from another shell setup. `[shell]
history = false` keeps the hooks but records no commands (the two
pickers then say so); `clear history` in the palette forgets what is
recorded.

## Image previews

Plyterm implements the Kitty graphics protocol end-to-end: APC pre-filter
(works around vte 0.13 dropping APC payload bytes), full transmit /
`a=p` place / `a=d` delete / `a=q` query, sub-cell `X` / `Y` offsets,
`z` ordering, per-cell coverage so glyphs don't overdraw images, and
LRU eviction on a 256 MiB RGBA budget.

It advertises as `TERM_PROGRAM=ghostty` + `KITTY_WINDOW_ID=plyterm` and
responds to XTVERSION (`\e[>q`) with `ghostty <version>` so detection
in yazi, ratatui-image-based tools, kitten-style probes, etc. all
pick the Kitty adapter.

```sh
# Direct test:
chafa some.png
# Inside yazi: just navigate to an image — preview lights up.
```

If a tool still falls back to ASCII, open a *new* pane first — the
`TERM_PROGRAM` / `KITTY_WINDOW_ID` env only applies to shells spawned
after launch. See [Troubleshooting](#troubleshooting) below.

## Sessions

Sessions persist in `~/.ply/state.db`, encrypted with a key in your
login keychain (`ply store status`; see
[the user guide](docs/USER_GUIDE.md#the-encrypted-state-ply-store)). While `plyd` runs, every
pane's screen and scrollback live in the daemon; reopening plyterm
re-renders them cleanly (tmux-style). If the daemon itself restarts
(upgrade, reboot), each session comes back with the same layout and
pane names and a fresh shell in each pane's last working directory —
no stale output.

Cmd+o opens the sessions sidebar to switch; `new <name>` in the palette
spawns one. CLI:

```sh
ply attach <name>
ply ls
ply rename <old> <new>
ply delete <name>
ply send <name> 'make test'    # type into a session's focused pane (-n: no newline)
ply run <name> --cwd ~/proj -- cargo test   # run it in a new tab and show it
ply ls --json                  # sessions, tabs, panes: cwd, process, idle
ply close-pane <id>            # SIGHUP, SIGKILL after 5 s
ply focus-pane <id>            # go to a running pane: its tab, focused, window raised
ply daemon stop                # save and stop the daemon (refuses while shells run)
```

`ply run` and `ply ls --json` are for launchers and scripts; see
[the user guide](docs/USER_GUIDE.md#scripting-ply-run-ply-ls---json-ply-close-pane-ply-focus-pane-ply-daemon-stop).

To wipe **everything** on the daemon at once: **`⌘s !`**, confirm with
`y` (kills every shell, drops every saved session, leaves you in a
fresh session under the name you were on).

## Copy mode + selection

`⌘g [` enters vim-style copy mode. The cursor walks the whole
scrollback, and the view scrolls along with it; pause and the
which-key sheet shows the available chords.

| Key             | Action                                            |
| --------------- | ------------------------------------------------- |
| `hjkl` / arrows | Move (past the screen's edge scrolls)             |
| `w b e`, `W B E` | Word: next / back / end (`W B E`: split on spaces) |
| `0` / `^` / `$` | Line start / first non-blank / line end           |
| `gg` / `G`      | Oldest line of the scrollback / bottom            |
| `H` / `M` / `L` | Top / middle / bottom of the view                 |
| `{` / `}`       | Previous / next blank line                        |
| `Ctrl+u` / `Ctrl+d` | Half page up / down                           |
| `Ctrl+b` / `Ctrl+f`, `PgUp` / `PgDn` | Page up / down               |
| `1`-`9`         | Count before a motion (`3j`, `2w`)                |
| `v` / `V` / `Ctrl+v` | Select characters / lines / a block (again: drop) |
| `o`             | Swap the selection's ends                         |
| `y`, `Enter`    | Yank to clipboard and leave                       |
| `d`             | Stage file path at cursor for delta diff          |
| `c`             | Cancel diff staging                               |
| `t`             | `gtrash put` file at cursor                       |
| `Esc`           | Drop the selection; with none, leave              |
| `q`             | Exit copy mode, back to the live screen           |

The motions work the same with a selection up; the cursor is the end
that moves.

With a selection live, `⌘i` feeds the selection to the AI sidecar
as context for your next question.

## Configuration

`~/.ply/config.toml`. Every section is optional — missing fields
fall back to baked-in defaults that match the in-app look.

```toml
[font]
size        = 14.0
line_height = 18.0             # optional: follows size (14 → 18) when left out
family      = "Iosevka"        # any installed face; default = system monospace
ligatures   = true             # HarfBuzz shaping for every row

[theme]
preset      = "dracula"        # built in: ply, dracula, one_dark, Tokyo Night
                               # (+ Storm / Moon / Day), Catppuccin Mocha / Latte,
                               # Gruvbox Dark / Light, Nord, Monokai Pro / Classic,
                               # Solarized Dark / Light, Rose Pine, Kanagawa Wave,
                               # Everforest Dark, GitHub Dark / Light, Ayu Mirage,
                               # Night Owl, Snazzy, Material Ocean — spelling and
                               # case don't matter ("tokyo-night"). Also any Ghostty
                               # theme name, a file in ~/.ply/themes/, or a path.
bg_opacity  = 0.92

[window]
decorations = false            # no title bar (default): the panes start at the top
                               # edge and a tiler places the window. true brings it back
titlebar    = "transparent"    # with decorations: traffic lights float over plyterm's
                               # canvas (Ghostty style); "native" for the plain system bar
tab_bar     = "sidebar"        # ⌘t / ⌘s open a searchable list on the left;
                               # "hidden" for the bottom popup instead,
                               # "bottom" or "top" for an always-on strip
fullscreen  = "native"         # Control+Command+f: a Space of its own; "overlay"
                               # covers the screen in this Space, desktop showing through
maximized   = false
blur        = 20               # macOS background blur radius (needs bg_opacity < 1)
padding     = 4                # logical px between the window's sides and the grid
padding_y   = 0                # logical px above and below it (default 0: no bands)
cols        = 100              # initial grid size when not maximized
rows        = 32

[cursor]
blink_ms = 500
shape    = "block"             # block | bar | underline (apps may override via DECSCUSR)
blink    = true

[scrollback]
lines = 10000

[bell]
visual  = true                 # flash a border round the window
audible = false                # system alert sound

[notify]                       # what finishes where you aren't looking
enabled = true                 # ✓ ✗ • marks, toasts, banners (`notify off`)
toast = "stay"                 # a notice stays in the window until Esc;
                               # a number is seconds (toast = 8); "off" for none
min_seconds = 10               # a finished command notifies from this long
quiet_seconds = 5              # a busy program this long silent has finished (0: off)
desktop = true                 # a banner while Plyterm is in the background
sound = false                  # the banner plays a sound

[mouse]
enabled = true                 # drag-select, click-to-focus, divider drag

[clipboard]
osc52_read = "ask"             # OSC 52 clipboard queries (nvim paste over ssh):
                               # y / n once per session; "allow" = always,
                               # "deny" = reply with an empty clipboard

[shell]
# program = "/opt/homebrew/bin/fish"   # default: $SHELL
login = true                   # `-l`; default true on macOS, false elsewhere
history = true                 # record commands for ⌘g r / ⌘g d (encrypted)

[layout]                       # dwm tiling (⌘p t toggles it per tab)
tiling = "master"              # "manual": new tabs split freely, as before 2.4.0
new_pane = "stack"             # "master": a new pane takes the master spot
masters = 1                    # master panes a tab starts with (⌘p = / ⌘p -)

[ai]
default = "ollama"
# [ai.providers.<name>] — see AI sidecar section.
```

Per-launch override via env:

```sh
PLY_AI_BIN=/path/to/ply-ai ply   # for dev builds
PLY_NO_RC=1 ply                   # spawn shells with --noprofile/--norc
PLY_LOGIN_SHELL=1 ply             # force login shells (rare)
```

## Troubleshooting

[docs/UPGRADING.md](docs/UPGRADING.md) is the long form: an upgrade
checklist with expected outputs and fix recipes, written so an AI
assistant with a shell can run it.

| Symptom                                              | Most likely cause / fix                                                                                            |
| ---------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------ |
| `ply` in a terminal keeps the prompt busy / generic Dock icon | Pre-1.2.1 build, or `/Applications/Plyterm.app` missing (`./scripts/macapp.sh --install`). `ply -f` keeps it attached on purpose. |
| Prompt jumps do nothing; new panes open in `$HOME`   | Shell integration not loaded: `echo $PLY_SHELL_INTEGRATION` in a pane, then [docs/UPGRADING.md §3.3](docs/UPGRADING.md). |
| Resizing a split leaves pieces of the old prompt     | Same cause as above — the reflow needs the prompt marks to leave the shell's rows alone.                            |
| Empty window for several seconds on launch          | macOS maximize animation. Plyterm starts with `with_visible(false)` and shows after 3 stable frames; expected.        |
| `[keys]` or `[shell]` change not picking up          | Theme, font and cursor reload live; `[keys]` needs a relaunch of plyterm; `[shell]` applies to the next pane you open (running shells keep what they started with). |
| Release download returns 404                         | The repo is private: log in (`gh auth login`) and use `gh release download`, or open the release page in a browser while signed in. |
| AI sidecar says "no models installed"               | `ollama pull llama3.2` (or any model), then `/models` in the AI pane.                                              |
| Image preview says "no inline graphics"             | Open a *new* pane (env applies to fresh spawns only). If still failing, run `RUST_LOG=ply_term=debug` and check which query the tool sent. |
| A window at the wrong size or deaf to keys          | `ply window heal` from another terminal, ssh or a console; see [If a window stops responding](#if-a-window-stops-responding). |
| `⌘i` opens but immediately closes                   | `ply-ai` binary not on `PATH` and not next to `plyterm`. Set `PLY_AI_BIN=/path/to/ply-ai` or move it next to the GUI binary. |
| Typing feels slow (~8 ms a key)                      | Font fallback scanning. Set `[font] family` to an installed monospace face.                                        |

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

## Filing a bug

Open an issue at <https://github.com/dhishumb/plyterm/issues> with:

1. The output of `ply --version` and `uname -srm`.
2. What you were trying to do.
3. What you observed.
4. The relevant chunk of `RUST_LOG=info ply 2> plyterm.log` (run that
   way, repro, then attach the log).

For image-preview bugs, also say which tool (yazi, chafa, …) and
whether it worked in a freshly opened pane.

## Going deeper

- [docs/USER_GUIDE.md](docs/USER_GUIDE.md) — day-to-day reference,
  task recipes ("how do I X?").
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) — crate map, design
  rationale, performance notes.
- [docs/RELEASING.md](docs/RELEASING.md) — how the version + tarball
  + GitHub release pipeline works.
- [docs/CODE_SIGNING.md](docs/CODE_SIGNING.md) — one-time self-signed
  cert setup so macOS TCC permissions (Documents/Downloads/Desktop
  access) survive across rebuilds. Optional but recommended.
- [CHANGELOG.md](CHANGELOG.md) — what shipped when.
