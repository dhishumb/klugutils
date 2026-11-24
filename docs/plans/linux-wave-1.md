# Everything on Linux (megabox), wave 1

## Goal

The user, 2026-11-24: "next step is to get this on linux and have it work
there. then i migrate work and we freeze individual repos", and "linux
stuff will add things to the repo mind you so we might have to test here
again". On Pluck: "Everything".

Every product except Tatami installs through `klug` on megabox (Arch,
x86_64, X11 and dwm) and works there. The macOS behaviour is unchanged, and
the Mac rehearsal passes again afterwards.

## Where megabox stands (read-only check, 2026-11-24)

- **The klugutils checkout** is at 925b80a0 (klug-2026.11.21).
- **klug's registry** has two installs (run 1, 2026-11-23): Ermine 3.5.0
  and Yoink 1.2.0. `~/.klugutils/data` holds only `yoink`.
- **Installed outside klug,** from the old repos:
  - **Ply 2.1.0:** `~/.ply` (`state.redb`, config). **plyd 3774 is live**
    and holds the user's shells. dwm's `termcmd` is `ply-main`, a script
    in `~/.local/bin`.
  - **Kludge 5.5.0:** `~/.kludge/kludge.db`, 288 KB, with WAL, from the
    checkout `~/source/rust/kludge` (2026-10-19). **This is real data.** How
    its store is keyed on Linux is not yet known.
  - **Ermine:** `~/.ermine/cache` from an older install.
- **Not on the box:** Issei, Pluck, Tatami.
- **The Secret Service now runs:** gnome-keyring-daemon
  (`--components=secrets`), unlocked by PAM through `ly`
  (`/etc/pam.d/ly`). `lsof` is installed.
- **dwm:** `MODKEY` is Alt (Mod1Mask). Alt+p runs dmenu, Alt+Shift+Return
  opens the terminal, Alt+Shift+c kills, Alt+Space sets the layout,
  Alt+Shift+Space floats. `~/.xinitrc` can also start a Linux `tatamid`
  (`wm tatami`), which is not installed and out of scope here.
- **Toolchain:** Rust 1.99.1 and cargo 1.99.1.

## Design

1. **One Linux key store for every product.**
   - Use the Secret Service through the `keyring` crate v3,
     `sync-secret-service`, as Ply and Yoink already do.
   - Each product uses the same names as on macOS: service
     `dev.dhishumb.<t>`, account `db-key`. Ermine keeps its own scheme.
   - If no Secret Service is reachable: no key file (Kludge's rule, now for
     all three). The product says plainly "no Secret Service (start
     gnome-keyring); the store stays closed" and exits non-zero. It never
     creates a key it can't keep.
   - The recovery key (`db-key.age`, `~/.klugutils/recovery.pub`) works
     unchanged.
   - Keychain-only code (grants, codesign, the ACL warm-ups in the
     installers) is gated to macOS. On Linux the installers skip it with
     one line.
2. **Kludge (medium):**
   - **The key provider:** as Design 1.
   - **The install.sh Linux path:** `~/.local/bin`, a systemd user unit
     or the existing server autostart (whichever Kludge already uses on
     Linux), and an unlock step that writes the key to the Secret Service
     on first install.
   - **Clipboard:** arboard with a long-lived handle, or OSC 52 in the TUI.
   - **The Linux test failures** from docs/linux.md: the thread-name
     length, git 2.56, timing.
   - **The upgrade from megabox's 5.5.0.**
     - Find out (read-only: code at the `kludge-v5.5.0`-era tag and
       megabox's `~/.kludge/install.json`) how 5.5.0 keyed its store on
       Linux.
     - Then make `--migrate` and `--upgrade` carry that key into the Secret
       Service, following the "upgrades never disrupt" order: back up,
       prove the key opens the store, write it, read it back, and only then
       retire the old source. On failure, roll back.
     - If 5.5.0's store can't be opened by any key the box has, stop with
       a clear message. Never create a new store over it.
3. **Issei (small):** the key provider, `pbcopy` replaced by arboard on
   Linux (keep it on macOS), and `lsof` documented as a Linux dependency.
   `install.sh` gets its Linux path.
4. **Yoink (small):**
   - a long-lived clipboard handle, so a copy survives on bare X11
     (Linux only; on X11 the copy lives while the process does, so hand it
     to a short-lived `yoink` helper process that serves the selection
     until another owner takes it, or the existing clear timeout ends it);
   - check that the 2.0.1 vault key goes to the Secret Service and that
     `yoink adopt` works.
5. **Ply (small, but megabox is live):**
   - **Linux items:** primary selection, a `.desktop` file, the install.sh
     hot-swap check via `/proc/<pid>/exe`, a GL fallback if wgpu has no
     Vulkan, and a timeout on Secret Service writes.
   - **The upgrade from 2.1.0 with plyd 3774 live.** Find out whether
     3.13.0's plyd can adopt a 2.1.0 daemon's handoff.
     - If yes, the upgrade swaps in place and the shells live.
     - If not, `install.sh --upgrade` and `--migrate` must refuse while an
       old plyd runs, saying exactly what restarting would end ("plyd 3774
       holds 4 shells; they end on restart; run `ply restart` when ready"),
       and never kill it. klug reports that product as waiting, and the run
       goes on with the others.
   - `ply-main` (the user's script) is left alone.
6. **Pluck (large, "Everything"):**
   - **Running:** a systemd user unit (`pluck.service`), an install.sh
     Linux path (binary in `~/.local/bin`, no .app), and `xdg-open` for
     links.
   - **Clipboard:** one long-lived clipboard context (fix the X connection
     leak). History works on X11.
   - **The panel:**
     - shown on the monitor with the pointer, centred, positioned at start;
     - window class `pluck` and title "Pluck panel", so dwm can float it.
       Document the dwm rule
       `{ "pluck", NULL, "Pluck panel", 0, 1, -1 }`;
     - it hides on focus loss, as on macOS.
   - **Hotkeys (X11 global grabs):**
     - Defaults avoid dwm's Alt and the terminals' Ctrl+Shift+c/v: Super+v
       clipboard, Super+y passwords, Super+space the launcher. The builder
       checks Ply's Linux keymaps for Super collisions and picks free chords
       if any collide; the report names them.
     - The config overrides them as on macOS.
     - A grab that fails, because another client holds it, is logged by
       name, not silently.
   - **The store:** the key provider (Design 1).
   - **The launcher:** desktop entries (`.desktop` in the XDG dirs) as
     apps. The terminal is Ply (`ply-main` if present, else `ply`).
     Browser means Ermine.
   - **Integrations:** ungate Kludge, Issei, Yoink (Passwords) and Ermine
     on Linux, behind the same version checks as on macOS. The Tatami
     integration stays macOS-only.
   - **A terminal-safe paste:** after picking a clip, paste with
     Ctrl+Shift+v into terminals (by WM_CLASS: ply, st, alacritty, kitty)
     and Ctrl+v elsewhere.
   - **Linux tests:** the headless-clipboard tests use a scratch Xvfb or
     are skipped with a reason. Window-sizing tests run on Xvfb.
7. **Ermine (not built here):** Ermine's own session does it. The user
   carries a brief:
   - `--password-store=gnome-libsecret`;
   - the Alt pane chords collide with dwm's Alt. Move them on Linux to
     Super, or Ctrl+Alt, matching Ply's choice.
   - Ermine 3.5.0 already runs.
8. **klug:**
   - `klug.toml` `platforms` gains `"linux"` for kludge, issei and pluck,
     with the comments updated.
   - `klug migrate` on Linux moves `~/.ply`, `~/.kludge` and `~/.ermine`
     into `~/.klugutils/data`, as on macOS. There's no certificate step.
   - `klug adopt` records Ply and Kludge only once they are at the pinned
     version, so on megabox they upgrade through the products' own
     `--migrate`.
9. **The Linux rehearsal:** `scripts/migrate-e2e.sh` runs on megabox.
   - It uses a scratch HOME, its own D-Bus session bus
     (`dbus-run-session`) with its own gnome-keyring-daemon unlocked by a
     test password, and KLUG_SCRATCH.
   - It starts from megabox's versions (Ply 2.1.0, Kludge 5.5.0, Ermine
     3.5.0, Yoink 1.2.0, each built from its tag), then migrates and
     updates to HEAD, and verifies. Issei and Pluck are fresh installs.
   - It checks that the user's live plyd (3774) and gnome-keyring are
     untouched.
10. **Docs:**
    - `docs/linux.md`, rewritten as the state after this wave;
    - each product's README, USER_GUIDE and CHANGELOG Linux sections;
    - `docs/RELEASING.md`: Linux is a rehearsal gate.
    - Versions: Kludge 8.10.0, Issei 3.4.0, Yoink 2.1.0, Ply 3.14.0,
      Pluck 3.38.0, klug 0.5.x (with cleanup).
11. **Then the Mac again:** the Mac `migrate-e2e.sh`, all seven products,
    must pass after the merge, before any tag.

## Files

- **Kludge:** `crates/kludge-storage` (the key provider), the clipboard
  crate, `scripts/install.sh`, and tests.
- **Issei:** the key module, the clipboard, `scripts/install.sh`.
- **Yoink:** `crates/yoink-core` (the clipboard), `scripts/install.sh`.
- **Ply:** `crates/ply-gui` (primary selection, GL fallback),
  `crates/ply-daemon` (the keyring timeout, adopt compatibility),
  `scripts/install.sh`, and a `.desktop` file.
- **Pluck:** `src/` (platform modules, hotkeys, panel, clipboard,
  launcher, integrations), `scripts/install.sh`, a systemd unit, and
  testdata.
- **klug:** `klug.toml`, `scripts/migrate-e2e.sh` (Linux mode).
- Docs as in Design 10.

## Tests that must pass

**On megabox, each in a scratch HOME with its own D-Bus and
gnome-keyring:**
- **Kludge:**
  - the store opens, closes and reopens with the key in the scratch
    Secret Service;
  - with no Secret Service, it refuses with the message, and no file is
    created;
  - a 5.5.0-made scratch store upgrades with its key carried over, and an
    unopenable one stops unchanged;
  - the workspace tests pass, apart from documented, Linux-specific skips.
- **Issei:** the key round-trip, the clipboard copy on Xvfb, and the
  workspace tests.
- **Yoink:**
  - a copy outlives the command (a reader on Xvfb gets it after `yoink`
    exits);
  - the vault opens from the Secret Service;
  - `yoink adopt` works.
- **Ply:**
  - **The adopt answer, proven on scratch:** a 2.1.0 plyd built from its
    tag, with a shell, then the 3.14.0 install. Either the shell survives
    or the install refuses with the message, and the 2.1.0 plyd is still
    running;
  - the workspace tests.
- **Pluck:**
  - the service starts;
  - on Xvfb, the panel shows on the pointer's monitor and a picked clip is
    pasted;
  - the hotkey grab, and a collision is logged;
  - the integrations list Kludge, Issei and Yoink data from scratch
    stores;
  - the workspace tests, with Linux skips documented.
- **The Linux rehearsal** (Design 9) passes, with the live processes
  unchanged.

**On the Mac:**
- every product's existing gates still pass;
- the Mac `migrate-e2e.sh` passes.

## Measurement

- **The Linux rehearsal and the Mac rehearsal, both green,** are the gate.
- **The real proof is the user's.** They pull klugutils on megabox and run
  `./klug migrate` (there's no Keychain password on Linux). Ply waits if
  plyd can't be adopted.
- **The screen checks are the user's:** the panel, the hotkeys, the
  terminal paste.

**Noise on megabox:**
- Never touch plyd 3774, `~/.ply`, `~/.kludge`, `~/.ermine`,
  `~/.klugutils` or the user's gnome-keyring and its login collection.
- Every test uses its own HOME, `XDG_RUNTIME_DIR`, `XDG_DATA_HOME`,
  `XDG_CONFIG_HOME`, `PLY_STATE_DIR`, `DBUS_SESSION_BUS_ADDRESS` (via
  `dbus-run-session`) and gnome-keyring.
- Xvfb runs on a free display, never `:0`.
- Never `sudo`, never pacman, never install into `~/.local/bin`, never a
  bare `ply`. Builders work under `~/scratch/kw-<name>/` on megabox,
  synced from their Mac worktree.

**Noise on the Mac:** the usual list. Never touch plyd 47053, Kludge 9259,
tatamid 12095, Pluck 15690, the login keychain or the real stores.

## Builder briefs

There are five builders, one worktree each, all branched from main:

| Builder | Worktree | Branch | Scope |
|---|---|---|---|
| A, Kludge | `~/source/rust/kw-kludge` | `kludge-linux` | Design 1–2 |
| B, Issei + Yoink | `~/source/rust/kw-iy` | `issei-yoink-linux` | Design 1, 3, 4 |
| C, Ply | `~/source/rust/kw-ply` | `ply-linux` | Design 5 |
| D, Pluck | `~/source/rust/kw-pluck` | `pluck-linux` | Design 1, 6 |
| E, klug | `~/source/rust/kw-klug` | `klug-0.5.0` | the klug-cleanup.md plan first, then Design 8–9, which waits for A–D to merge |

Each builder:
- reads its product's CLAUDE.md first;
- builds and tests on the Mac and on megabox (`ssh megabox`; rsync its
  worktree to `~/scratch/kw-<name>/`);
- follows the Noise lists;
- leaves its work uncommitted, and bumps the versions in Design 10;
- reports the files changed, the gates with counts on both machines, each
  test above by name, and anything changed from the plan.
