# Security

tatami is a window manager: it needs the Accessibility grant, which is a
large one, and it uses it for one job, arranging windows. It has no
network code, no telemetry, no update check and no crash upload. This
page lists what it keeps, what it looks at, and every way data leaves the
process, so a scanner's finding can be checked against it.

## What tatami keeps

| Path | What | Mode |
|---|---|---|
| `~/.local/state/tatami/` (`$TATAMI_STATE_DIR`, `$XDG_STATE_HOME/tatami`) | `state.json`, `desks/*.json`, `profiles/*.json`: the layout, with each window's bundle id and **title** (titles match windows back to their tiles after a restart) | dirs `0700`, files `0600` |
| `~/.local/state/tatami/log/tatamid.log` | the daemon's log (launchd's stdout and stderr), the last hour only (warnings, errors and panics: the last day); the daemon cuts older lines on start and every 5 minutes | `0600` |
| `~/.config/tatami/` (`$XDG_CONFIG_HOME/tatami`, `$TATAMI_CONFIG`) | `config.toml`, `config.example.toml` (every option, rewritten by tatami), `keymaps/` | dirs `0700`, files `0600` |
| `~/.tatami/run/` (`$XDG_RUNTIME_DIR/tatami`, `$TATAMI_SOCK`) | `sock` (the control socket), `swap-status`, the hot-swap manifest (a layout, for the one image it is handed to, then deleted) | dir `0700`, files `0600` |

Since the move (`scripts/install.sh --migrate`, which ended with klugutils
tag `last-migrate`) the three folders are one, `~/.klugutils/data/tatami/`
(`0700`): `config/`, `state/` (log included) and `run/`, with the same
contents and modes. The overrides above still
win. `tatami paths` prints what a binary resolves.

New files and directories are made with these modes
(`tatami_protocol::private`). On every start the daemon tightens the
three trees above: an install from before 1.3.2 had `0755` dirs and
`0644` files, and launchd creates the log `0644`. Symlinks are not
followed, and a path named by `TATAMI_CONFIG` or `TATAMI_SOCK` has only
the file itself tightened, since its directory may be the user's.

Nothing is encrypted at rest: there is no secret to protect, only window
titles, and the files are the user's alone. There is no database.

## What the log may say

Only the last hour of it exists (`tatamid/src/logtrim.rs`): kept longer,
even a log without titles is a diary of which apps were used when.
Warning, error and panic lines stay a day, so a failure overnight, or a
window that refused its frame during a meeting, still leaves a trace; a
panic is logged as a stamped error line first for that reason. The
info lines that say what happened to the desk at a lock, an unlock, a
dock or a restore (`session:`, `screens:`, `desk`, `layout:`, `profile`,
`restor…`) stay a day too: monitors, workspaces and counts, and for a restore the apps it
launched or gave up on; they are what explains a desk found wrong the
next morning.

Counts, ids, kinds, bundle ids, frames, workspace names and errors.
Never a window title (it can be a document name, a URL or a mail
subject), never a key the user typed (a trace log records only chords
tatami swallowed), never an `exec` command line. A window is named by
its app's bundle id and its window-server number
(`app=com.microsoft.teams2 window=WindowHandle(6738)`).

## What tatami looks at

- **Accessibility, per window:** position, size, role, subrole, title,
  minimized, fullscreen, modal, and whether the close and zoom buttons
  exist and are enabled. Per app: its windows, the focused window,
  frontmost, and `AXEnhancedUserInterface` (switched off for the length
  of a frame write, because Chromium animates every write while it is
  on). Never a window's contents: no text, value, selection or menu.
- **Accessibility, writes:** position, size, minimized, main and
  frontmost, the raise action, and a press of the close button (the
  `close` command).
- **The key tap** (a session `CGEventTap`) sees key down, key up and
  modifier changes, decides on the spot whether a key is a tatami chord,
  swallows it if so and passes everything else through unchanged. Keys
  are never stored, logged (beyond a swallowed chord at trace level) or
  sent anywhere.
- **The window server** (`CGWindowListCopyWindowInfo`): each window's
  number, owner pid and name, layer and on-screen flag. Not its title
  (that would need Screen Recording, which tatami never asks for).

## What leaves the process

| What | Where to | When | What it carries | Asked for by the user |
|---|---|---|---|---|
| Control socket | `~/.tatami/run/sock` (migrated: `~/.klugutils/data/tatami/run/sock`), `0600` in a `0700` dir; a client whose uid is not ours is refused (`getpeereid`) | any `tatami` command, Pluck's Tatami source | requests in; replies and `subscribe` events out, which include window titles, bundle ids, frames | yes (a command they ran) |
| `/bin/sh -c <cmd>` | a child process with tatamid's environment (launchd's, plus `RUST_LOG`) | an `exec` binding or command fires | the command from the user's own config | yes (their config) |
| `/bin/sh -c "<editor> <config path>"` (`open -t` when unset) | a child process | `tatami edit-config`, the menu's "Edit config…" | the config file's path | yes |
| `tatami service enable\|disable` | the CLI next to the daemon | the menu's "Start at login" toggle | nothing but the flag | yes |
| `tatamid --adopt <manifest>` | a new daemon image, the listening socket as its stdin | `tatami hot-swap`, `install.sh --upgrade`, `SIGUSR1` | the layout, in a `0600` file it deletes on reading | yes (an upgrade) |
| App launch (`NSWorkspace openApplication`) | the app with a saved bundle id | a restore (daemon start, a profile loaded, a set of monitors coming back), for an app that was running when the layout was saved and is not now; not for bundle ids in `restore.ignore` | the bundle id | yes (on by default; `restore.launch_apps = false` turns it off) |
| `~/Library/LaunchAgents/com.vgupta.tatami.plist` (`0644`, as launchd expects) | launchd | `tatami service install\|enable` | the daemon's path, the log's path, `RUST_LOG=info` | yes |
| `launchctl`, `pgrep -x tatamid\|Rectangle\|…`, `defaults read com.apple.spaces spans-displays` | child processes of the CLI | `tatami service …`, `tatami doctor` | fixed arguments | yes |
| Menu bar item, overlays (which-key sheet, overview and its outline) | the screen | always / on a chord | workspace names, app names, window titles in the overview | yes |
| `git rev-parse` | a build-time child of `tatami-protocol/build.rs` | `cargo build` only | nothing; reads the commit hash | yes (a build) |

No clipboard or pasteboard, no notifications, no AppleScript, no
network.

`scripts/install.sh` runs on the user's machine and, once, makes the
`tatami-codesign` signing identity: `openssl` writes a key into a
`mktemp -d` directory it deletes, and `security import -T
/usr/bin/codesign` puts it in the login keychain, usable by codesign
alone (it asks once, "Always Allow"; under klug, klugutils-codesign's
key is given `codesign:` in its partition list instead, so it doesn't), with user-domain code-signing
trust. The PKCS#12 password in the script is a fixed local one for that
transient file, not a secret.

**An identity made before 1.3.3 was imported with `-A`**: any app may
sign with its key without a prompt, and whatever it signs gets
tatami's Accessibility grant. The installer leaves that key alone (the
grant is tied to the certificate) and does not warn about it: the only
way to read a key's access list from a script is `security
dump-keychain -a`, which walks every item in the login keychain, prints
an undocumented format, and is what a credential-dumping tool looks like
to an endpoint scanner. Narrow the key once by hand instead:
`docs/CODE_SIGNING.md`, "Narrowing an older key".

## Dependencies

`scripts/audit.sh` (`cargo audit --deny warnings`) is a release gate
(`docs/RELEASING.md`). On 2026-11-05: 102 crates, 0 vulnerabilities,
0 warnings, nothing ignored. There is no bundled C code and no
`vendor/`.

## Git history

Scanned 2026-11-05 (all 72 commits, `git log --all -p`) for AWS, GitHub,
Slack, OpenAI, Anthropic, Google and GitLab tokens, JWTs, PEM private
keys and `password|secret|token|api_key = …` assignments: nothing.
No key, `.env`, database, `target/` or `dist/` file was ever committed;
`.gitignore` keeps them out.
