# Upgrading, verifying, and fixing an install

A checklist for a machine that already runs plyterm, written so that
you — or an AI assistant with a shell (Copilot, Claude, …) — can run
it top to bottom, compare against the expected output, and apply the
matching fix. Every command is safe to run on a working install.

## 0. Before a reboot or an OS upgrade

Sessions already survive a reboot: layouts, tabs, pane names and
directories live in `~/.ply/state.db`, and the daemon saves every
session when the OS sends it SIGTERM at shutdown. A checkpoint is the
belt to those braces — a copy you can put back if the upgrade eats
`~/.ply`, plus a note of how to pick up where you were.

```sh
ply checkpoint pre-os-upgrade        # daemon keeps running and copies the state itself
ply checkpoint --stop pre-os-upgrade # stops plyd first for a guaranteed-consistent copy (every shell ends)
ply checkpoints                      # what you have
ply restore pre-os-upgrade           # only if the state is gone after the upgrade
```

The checkpoint directory (`~/.ply/checkpoints/<name>/`) holds
`config.toml`, `keymaps/`, `state.db` (encrypted, under this Mac's
keychain key), `db-key.age`, `last_session`, `ai/` and a
`README.txt` that lists the sessions at the time and the three steps
to get back: launch plyterm, restore only if needed, and
`cd <where you were> && claude --continue` to resume Claude Code in
that folder.

Then reboot. On the way down macOS stops the daemon with SIGTERM, which
persists everything one last time.

## 1. Upgrade

```sh
cd ~/source/rust/plyterm            # your checkout
git pull
./scripts/install.sh --upgrade      # builds release binaries, installs, refreshes Plyterm.app
```

Run it from inside plyterm if you like: an install never ends a running
shell. The installer compares each new binary with the one it installed
last time and then:

- **daemon unchanged** — relaunches just the window on the new build.
  Every shell keeps running.
- **daemon changed, running daemon can hot-swap** — tells it to
  switch (SIGUSR1). The daemon execs the new `plyd` over itself: same
  pid, every shell and every program in a pane keeps running, with its
  screen and scrollback. The installer prints `daemon is now plyd …,
  same pid`. Then the window follows: one from 3.14.1 on re-executes
  itself on the new `ply` (same place, session and focused pane); an
  older one is relaunched as above (on Linux too: a new window on the
  old one's display, attached to its session, then the old one closed).
- **daemon changed, running daemon too old to hot-swap** — restarts
  nothing, and says so. Your shells keep running on the old daemon
  until you choose: open the palette (`⌘;`) and type `restart now`.
  The window quits, the daemon saves and stops, and plyterm opens again
  on the new build. `restart` alone only explains what `restart now`
  would do. The first install of the release that brings hot-swap
  always lands here — the daemon you are running predates it — and it
  is the last one that does: once you have done that one `restart
  now`, installs no longer end shells.
- `upgrade` in the palette switches the daemon to whatever `plyd` is
  installed, in place, at any time; it says "already current" if
  nothing new is there.
- `PLY_NO_RELAUNCH=1` leaves a running plyterm alone either way.

`--upgrade` never touches `~/.ply/config.toml`. `SKIP_BUILD=1` reuses
an existing `target/release/`; `PLY_SKIP_MACAPP=1` skips the .app
rebuild (only useful when iterating on the binaries).

### Moving to `~/.klugutils/data/ply` (`--migrate`)

`klug migrate` runs `./scripts/install.sh --migrate` in place of
`--upgrade`, once per Mac. It renames `~/.ply` to
`~/.klugutils/data/ply` while plyd runs, leaves `~/.ply` as a symlink
to it, installs, and hot-swaps the daemon: no shell ends. Shells
started before the move keep their `~/.ply` paths through the link;
new ones get the new folder. The key stays `db-key` in the login
keychain (both paths are the same folder). If any check fails —
the key, the socket, a shell from before — the folder, the binaries
and the daemon go back and it exits 1. It refuses up front when
`PLY_STATE_DIR` or `XDG_DATA_HOME` is set, or the running plyd can't
hot-swap. Run again, it is `--upgrade`. `ply daemon shells --before
<the time in ~/.klugutils/data/ply/migrated-at + 1>` lists the shells
from before the move; klug removes the symlink once there are none.

### What happens when the daemon restarts

- `restart now` first has the new `plyd` read the saved sessions' key
  (macOS may ask once: Always Allow), and stops nothing if it can't;
  `restart anyway` skips that. A daemon that does come up without the
  key runs with its saved sessions locked, not lost: every window says
  so in a band at the top, and `unlock` in the palette (or `ply store
  unlock`) brings them all back without another restart (USER_GUIDE,
  **Locked**).
- After `restart now` the new `ply` starts the new `plyd`. If instead
  you quit plyterm and open it again, a new `ply` that finds an old
  `plyd` from a different release or protocol fails the handshake on
  purpose. A daemon that can hot-swap and finds a new `plyd` installed
  switches to it in place (shells survive); otherwise the daemon is
  restarted from the new binary and the window reattaches. A daemon of
  the same release keeps serving until `restart now` or `upgrade`.
- Sessions, tabs, pane layout, pane names and each pane's directory
  come back from `~/.ply/state.db`. The **shells inside are fresh**:
  anything running in a pane at that moment is gone. Finish or detach
  long-running work before restarting the daemon.
- The daemon rewrites the shell-integration shim in `~/.ply/shell/`
  on start, so new hooks land in the next pane you open.

## 2. Verify

Run each check in a **pane inside plyterm** unless it says otherwise.

| # | Check | Expected | If not |
| - | ----- | -------- | ------ |
| 1 | `ply --version` (any terminal) | the version you just pulled | §3.1 |
| 2 | `pgrep -laf plyd` | one line, path `~/.local/bin/plyd` | §3.2 |
| 3 | `ply ls` | your sessions, current one starred | §3.2 |
| 4 | `echo $PLY $PLY_SHELL_INTEGRATION` | `1 /Users/<you>/.ply/shell/ply.zsh` | §3.3 |
| 5 | `typeset -f _ply_precmd >/dev/null && echo hooked` | `hooked` | §3.3 |
| 6 | press `⌘g` then `k` | cursor jumps to the previous prompt | §3.3 |
| 7 | `ls /Applications/Plyterm.app/Contents/MacOS/ply` | exists | §3.4 |
| 8 | in another terminal: `ply` | prompt returns at once, a plyterm window opens with the real icon | §3.4 / §3.5 |
| 9 | `ply keymaps` | `ply built-in`, `zellij built-in`, plus your files | §3.6 |
| 10 | `⌘p` then `⌘←` a few times | a new pane; divider moves left in small steps; no stray prompt pieces | §3.7 |

## 3. Fix recipes

### 3.1 Wrong version after upgrade

`which ply` must print `~/.local/bin/ply`. If it prints something
else (Homebrew, an old `/usr/local/bin/ply`), remove or reorder it in
`PATH`. If `~/.local/bin` is missing from `PATH`, add
`export PATH="$HOME/.local/bin:$PATH"` to `.zshenv` (not `.zshrc`, so
the .app shim finds it too).

### 3.2 Daemon problems

```sh
pgrep -laf plyd                      # which binary is running?
ls -l "${XDG_RUNTIME_DIR:-$HOME/.ply/run}/ply/sock" 2>/dev/null || ls -l ~/.ply/run/sock
```

- Two daemons, or one from an old path: `pkill -x plyd`, relaunch
  plyterm. Sessions persist (fresh shells).
- `ply ls` hangs or says it cannot connect: the socket file above is
  stale. `pkill -x plyd; rm -f ~/.ply/run/sock`, relaunch.
- Daemon logs: `pkill -x plyd; RUST_LOG=info ~/.local/bin/plyd` in a
  spare terminal, then launch plyterm and read that terminal.

### 3.3 Shell integration not active

Symptoms: check 4 prints only `1`, check 5 prints nothing, prompt
jumps do nothing, new panes open in `$HOME` instead of the current
directory, resizing a split leaves fragments of the old prompt.

Facts the fix relies on:

- Integration is **on by default** (`[shell] integration = true`).
- It arrives through `ZDOTDIR`: the daemon spawns `zsh` with
  `ZDOTDIR=~/.ply/shell/zsh`. That directory's `.zshenv` / `.zprofile`
  / `.zshrc` / `.zlogin` each source your real file of the same name
  (from `$PLY_ZDOTDIR_ORIG`, your own `ZDOTDIR` or `$HOME`), and
  `.zshrc` then sources `~/.ply/shell/ply.zsh`. Your dotfiles are never
  edited.
- `ply.zsh` bails out early unless `$PLY` is set and the shell is
  interactive.

Diagnose in a pane, in order:

```sh
grep -n integration ~/.ply/config.toml          # `integration = false` → set true, pkill -x plyd, relaunch
ls ~/.ply/shell/ply.zsh ~/.ply/shell/zsh/.zshrc # missing → daemon could not write ~/.ply; check permissions, pkill -x plyd, relaunch
echo $ZDOTDIR $PLY_ZDOTDIR_ORIG                 # ZDOTDIR should be your own dir (or empty) after startup
grep -n 'ZDOTDIR\|exec zsh\|exec .*sh' ~/.zshenv ~/.zshrc ~/.zprofile 2>/dev/null
```

The last line finds the usual culprit: a dotfile that **re-exports
`ZDOTDIR`** to another directory or **`exec`s a different shell**
before `ply.zsh` gets a chance. Fix: keep your `ZDOTDIR` export in
`.zshenv` only (the shim reads it through `PLY_ZDOTDIR_ORIG`), and if
you must `exec` into another shell, source
`"$PLY_SHELL_INTEGRATION"` from that shell's rc instead.

Manual fallback that always works: add to the end of your `.zshrc`

```sh
[[ -n $PLY_SHELL_INTEGRATION ]] && source "$PLY_SHELL_INTEGRATION"
```

(the guard inside `ply.zsh` makes a second load a no-op).

Other shells: fish and bash have no hook file yet; the integration
only covers zsh.

### 3.4 `ply` from a terminal keeps the shell busy / generic Dock icon

Expected since v1.2: typing `ply` in a terminal re-launches through
`/Applications/Plyterm.app` and returns immediately, so the window is
a proper app with the real icon. If the prompt stays busy or the icon
is generic:

```sh
ls /Applications/Plyterm.app/Contents/MacOS/ply    # missing → ./scripts/macapp.sh --install
ply --version                                      # must be ≥ 1.2.1; older builds ran in the foreground
```

`ply -f` (or `PLY_FOREGROUND=1 ply`) deliberately keeps it attached —
use that to read logs (`RUST_LOG=info ply -f 2> plyterm.log`).

### 3.5 Codesign / Keychain prompt during install

`install.sh` signs the binaries with a local `ply-codesign` identity
when one exists in the keychain, and skips signing when it doesn't.
A Keychain dialog that never gets answered stalls the install at the
`codesign` step. Answer it, or run with `PLY_SKIP_CODESIGN=1` (the
only cost is re-granting Documents / Downloads access after some
upgrades). Details: `docs/CODE_SIGNING.md`.

### 3.6 Keys don't match the docs

- `[keys]` changes apply on the **next launch** of plyterm, not live.
- `ply keymap ply` prints the exact preset this build ships; compare
  it with what you expect before assuming a bug.
- A file `~/.ply/keymaps/ply.toml` **replaces** the built-in `ply`
  preset by name; rename it if that is not what you want.
- A group chord (`⌘p` `⌘t` `⌘s` `⌘g`) doing nothing: something else
  owns it. Check AeroSpace / Karabiner / macOS Keyboard Shortcuts.
- Alt chords are only in the `zellij` preset; the default preset
  never uses Alt.
- No bar of chords along the bottom any more (1.5): the which-key
  sheet replaced it. Pause after `⌘p` (or hold ⌘ alone) and it opens;
  `⌘.` opens it and holds it. A `hints` binding in your config still
  parses and now does that.

### 3.7 Resizing a split corrupts the pane

Fixed in v1.3.0 for shells with integration (the
reflow leaves the shell's prompt rows alone; see the CHANGELOG). If it
still happens: run checks 4–6 — a pane **without** integration gets the
generic reflow, which any prompt with a right-aligned segment (p10k
clock, starship time) can trip over.

## 4. Notes for an AI assistant working on this machine

- Never edit `~/.zshrc` / `~/.zshenv` to make integration work unless
  §3.3's diagnosis points at them; the shim is the supported path.
- Never launch the GUI with `nohup …/Contents/MacOS/ply &` or by
  running the binary from a script: use `open -a Plyterm` or `ply`.
- `pkill -x plyd` is safe for layout/state (it persists) but kills
  every shell in every session. Say so before doing it.
- The one config file is `~/.ply/config.toml`; keymaps live in
  `~/.ply/keymaps/*.toml`; state in `~/.ply/state.db`; the last
  session name in `~/.ply/last_session`; the shell shim in
  `~/.ply/shell/`; the daemon socket in `$XDG_RUNTIME_DIR/ply/sock` or
  `~/.ply/run/sock`.
- Environment a pane inherits: `PLY=1`, `PLY_SHELL_INTEGRATION`,
  `PLY_ZDOTDIR_ORIG`, `KITTY_WINDOW_ID`, `TERM_PROGRAM=ghostty` (so
  image tools use the Kitty graphics protocol).
- Source of truth for bindings: `crates/ply-config/keymaps/*.toml`.
  Source of truth for the shell hooks: `crates/ply-daemon/shell/ply.zsh`.

## 5. Coming from Ghostty + zellij

- Ghostty's shell integration and plyterm's coexist; remove nothing.
- Ghostty theme names work as-is: `[theme] preset = "Catppuccin Mocha"`;
  the `themes` palette command previews every Ghostty theme live.
- zellij's "detach" is closing the window; the daemon keeps the
  session. `ply` or `⌘o` reattaches.
- zellij muscle memory: `[keys] preset = "zellij"` adds its Ctrl modes
  on top of the ⌘ chords, but it uses Alt for focus, which collides
  with AeroSpace. The default preset (⌘ chords + ⌘ group chords) avoids
  Alt entirely.
