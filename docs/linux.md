# Linux: where each tool stands (checked 2026-11-14)

The user asked whether everything except Tatami runs on Linux; their goal is their own window manager in place of dwm. This was checked in a Debian trixie container (aarch64) and on **megabox**: Arch, x86_64, dwm with picom, Rust 1.99.1. Each tool was built from its `klugutils/products` release tag and its tests run in a scratch HOME. Nothing was installed. The raw logs are in this session's scratchpad (`container-logs`, `megabox-logs`).

| Tool | Builds on megabox | Tests | Runs on Linux today |
|---|---|---|---|
| Ply 3.5.1 | yes, 96 s | 316 pass, 5 fail (macOS font in tests, scratch-HOME artifact) | **Yes, nearly full.** Missing: IME, primary selection, blur. Vulkan only. |
| Kludge 8.3.1 | yes, 244 s | 3096 pass, 5 fail (Linux thread-name length, git 2.56, timing) | **No.** A release build refuses to open its store: no key provider off macOS. |
| Issei 3.1.0 | yes, 63 s | 325 pass, 4 fail (`lsof` missing) | **No.** Same store-key gap. Also uses `pbcopy`, and needs `lsof`. |
| Pluck 3.38.0 (2026-11-24, wave 1) | yes | 821 pass, 0 fail, headless and on Xvfb (the clipboard tests accept the refusal with no display, and say so) | **Yes, on X11.** The store key in the Secret Service (closed, with a plain line, without one), a systemd user unit, one clipboard context, the panel on the pointer's monitor as a dialog dwm floats, Super hotkeys, a Ctrl+Shift+v paste into terminals, Kludge, Issei, Yoink, Ermine and an Apps source. Tatami stays macOS-only. |
| Ermine 3.2.0 / 3.3.0 | yes, 145 s | 546 pass, 0 fail; smoke 230 pass | **Yes, full on X11,** once a Secret Service runs. Without one, its store stays closed. |
| Yoink 1.0.0 | yes, 14 s (core and desktop) | 33 pass | **Yes.** Clipboard copy vanishes on bare X11 (the handle is dropped too early). |
| Tatami 1.6.0 (2026-11-24) | yes | 334 pass, 0 fail; smoke-x11 30, install-x11-test 27, migrate-test 64 | **Yes: it is the X11 window manager,** in dwm's place (`~/.xinitrc` starts it). Its keys are Alt chords (no Super, no Ctrl+Alt). `install.sh` swaps a running one in place and never stops it. 1.3.6 had no Linux build (objc2); the `linux-x11` branch is merged as 1.6.0. |

## The one shared decision: a store key on Linux

Kludge, Issei and Pluck keep their store key in the macOS Keychain and have no Linux equivalent. Kludge's policy forbids a key file. **megabox has no Secret Service running:** no gnome-keyring, KeePassXC or kwallet, and nothing on the user bus. So Ermine's store and Yoink 2.0.0 would fail there today too.

The options:
1. **Secret Service for everyone (recommended).** Run gnome-keyring standalone under dwm, unlocked at login through PAM (`pam_gnome_keyring`). This is the same model as the macOS login keychain. Ply and Ermine already use it; Kludge, Issei and Pluck add a Secret Service provider (keyring-core has one). The recovery key (`db-key.age`) works unchanged.
2. Ply's pattern: Secret Service, else a 0600 key file. Simple, but it breaks Kludge's "never a key file" rule.
3. The kernel keyring (keyutils): per-session, so it doesn't survive a reboot without another source.
4. A passphrase typed at start: unlike macOS, and every daemon has to ask.

## Work per tool, for a dwm-style box
- **Pluck: large.**
  - Small: the clipboard connection leak (keep one context), a systemd user unit and an install.sh path, `xdg-open`, Linux hotkey defaults (Ctrl+Shift+v and Ctrl+Shift+c collide with st), the hotkey reload, the panel shown at start, and a terminal-safe paste chord.
  - Medium: the key store.
  - Small to medium: cursor and monitor placement.
  - Small each: ungating Kludge, Issei and Ermine once those work.
  - Medium: the terminal and Ply launcher.
  - The Tatami integration becomes the user's own WM.
- **Kludge: medium.** The key provider, plus clipboard persistence or OSC 52, the install.sh unlock step, and Linux test fixes.
- **Issei: small to medium.** The key provider, `pbcopy` replaced with arboard, and `lsof` documented as a dependency or replaced by reading `/proc`.
- **Ply: small.** Primary selection, a `.desktop` file, the install.sh hot-swap check (`/proc/PID/exe`), a GL fallback and a keyring write timeout. IME is medium.
- **Ermine: small.** A Secret Service running, `--password-store=gnome-libsecret`, and the Alt pane chords, which collide with dwm's Mod1.
- **Yoink: small.** A long-lived clipboard handle.

## dwm and custom-WM notes
- **Key collisions:** Ermine's Linux pane chords use Alt (dwm's default MODKEY), Ply's use Super (if MODKEY is Mod4); Pluck 3.38.0 grabs Super chords only where Ply's keymap leaves them free (Super+v, Super+Space, Super+y, Super+a, Super+c, Super+Shift+n, Super+Shift+k, Super+Shift+1…9), not Ctrl+Shift+v or c.
- **Focusing windows:** dwm turns `_NET_ACTIVE_WINDOW` into an urgency hint instead of focusing. Your own WM should honour it.
- **Pluck's panel** can't be resized, so dwm floats it. Match class `pluck` or title "Pluck panel". Its rounded, transparent look and Ply's transparency need a compositor; picom covers that.

## Installing on a Linux desktop (klug 0.7.0)

From a terminal in the X session, in the klugutils checkout on `main`:

    ./klug setup kludge ermine yoink issei pluck     # the first time
    ./klug update                                    # every time after

`setup` selects those products (a product never selected, such as Tatami on megabox, is never looked at; Earwig is selected only when named: `./klug setup earwig`, which also sets up its packet capture once with `sudo` at a terminal; its password is asked before anything is built: when the keyring question below comes, it is the same prompt and the password that unlocked Login is offered to sudo once, with sudo's own prompt only if its password differs; else sudo asks right after the plan. Earwig is then installed first and the script runs right after it, with no further question), pulls, then: if the login keyring has no unlocked default collection and a product about to run needs it (Kludge, Issei, Ermine, Pluck; Yoink once it has a vault; Ply falls back to a 0600 key file, Tatami keeps no key), it says so and asks your login password (twice when it makes the keyring), and runs `gnome-keyring-daemon --replace --unlock --components=secrets` with the password on stdin. That replaces the running daemon with one that has "Login" made or unlocked; where your login runs `pam_gnome_keyring`, it unlocks Login at each login after. Then it installs and upgrades them (one whose files are still in its old folder is left alone with a `needs you:` line: moving old folders ended with the klugutils tag `last-migrate`), and ends with `status` and `verify`. A shell whose DISPLAY names no X server (a Ply shell that kept `:0` while the desktop is `:1`) is fixed for the installers when exactly one X server runs. `./klug keyring --check` says where the keyring stands without asking anything; reading it never prompts (the bus is asked with auto-start off; nothing is written to the keyring).

Why the order matters: `klug install` with an old folder still there installs that product fresh beside it; `setup` and `update` move it first. Why the keyring first: without it Kludge, Issei and Pluck refuse and roll back, and Ermine's installer raises gcr's "Choose password for new keyring" dialog, which grabs the keyboard for about two minutes. klug never runs one of those installers without an unlocked Login, and asks again right before each one.

## On megabox, to be installed by the user
`lsof` (Issei), a Secret Service (`gnome-keyring` with PAM, or KeePassXC), and `webkit2gtk-4.1` only for Yoink's mobile preview.

## Where this fits
Linux support is product work for each tool. It ships as each tool's own releases, not as part of the move into klugutils (PLAN, "The rule"). klug.toml's `platforms` lists Linux only where a tool works there today: ply, ermine and yoink.
