# Pluck security notes

What Pluck keeps, where it is, and every way data leaves the process.
The standard is `docs/plans/security-baseline.md` (shared by Pluck,
Kludge, Ply, Tatami, Issei and Ermine). This file is checked against the
code for each release; the last check was 3.17.1.

## Data at rest

| What | Where | Protection |
| --- | --- | --- |
| Clipboard history (text, file paths, image metadata) | `~/.pluck/items.json` | XChaCha20-Poly1305 (`crypto.rs`, header `HRDR1\0`, fresh 24-byte nonce per write), 0600 |
| Images | `~/.pluck/blobs/<id>.png` | same, 0600, dir 0700 |
| Notes | `~/.pluck/notes.json` | same, 0600 |
| Secret labels and slots | `~/.pluck/secrets.json` | same, 0600 |
| Secret values | login keychain, service `Pluck`, account `<id>` (`<id>-<12 hex>` for a non-default data dir) | Keychain |
| Artifactory login | `~/.pluck/artifactory.json` | same AEAD, 0600; `Creds`' `Debug` prints neither half |
| The data key (32 random bytes) | login keychain, service `dev.dhishumb.pluck`, account `db-key` (`db-key-<first 12 hex of sha256(canonical data dir)>` for any other data dir, so a scratch `$PLUCK_HOME` never reads, overwrites or deletes the real item) | Keychain; no key file on disk since 3.17.0 |
| The data key, sealed for recovery | `~/.pluck/db-key.age` + `db-key.age.recipient` | age X25519 to the user's recovery recipient, 0600; useless without the offline secret |
| Settings | `~/.pluck/config.json` | plaintext, 0600 (no secrets in it) |
| Logs | `~/.pluck/pluck.log`, `~/.pluck/launchd.log` | plaintext, 0600; counts, ids, kinds, names, timings (see Logs) |

- **Keychain accessibility.** `keyring_core`'s macOS store writes to the
  login keychain: a file-based keychain that is never iCloud synced and
  locks with the user's session. `WhenUnlockedThisDeviceOnly` exists only
  in the data-protection keychain, which needs an entitlement a
  self-signed binary cannot carry, so it is not set (the standard for
  every product).
- **Signing.** Every installed binary (`/Applications/Pluck.app`, which
  `~/.local/bin/pluck` links to) is signed with the stable self-signed
  identity `pluck-codesign` (`scripts/codesign-lib.sh`), so the Keychain
  items' ACL keeps trusting rebuilds. The identity's private key is
  imported with `-T /usr/bin/codesign` only (no `-A`, no `-T
  /usr/bin/security`), because the data key's ACL trusts that identity
  and no other app may sign with it; an identity made before 3.17.0 is
  narrowed by hand in Keychain Access (its private key's Access Control:
  only codesign).
- **Migration (3.17.0).** At the daemon's first start the old
  `~/.pluck/.key` is written into the Keychain item, read back, proved by
  decrypting an existing encrypted file with the read-back key, and only
  then deleted. Any failure keeps `.key` and keeps using it, with one log
  line (no key material).
- **Every rebuild is a new binary to the Keychain** (3.17.1). With no
  team ID macOS files the item's access by cdhash, so a new build reads
  it only after one dialog ("Always Allow" asks for the login
  password), per build when installed by hand. `klug update`
  (klugutils' klug 0.4.0) asks the login password once per update and,
  when `codesign-lib.sh` signs the bundle (`"${KLUG_GRANT:-:}"`), adds
  its cdhash to the data key and to every Secret (service `Pluck`)
  whose access list trusts it. A Secret made by a build signed with the
  old `pluck-codesign` trusts only that certificate: it needs one Always
  Allow from a klugutils-codesign build, once, and is granted after that. The data key is therefore read with Keychain dialogs off
  (`SecKeychainSetUserInteractionAllowed(false)` through
  `security-framework`, held for that one call) and at most 5 s. A read
  that would have asked (errSecAuthFailed), a locked login keychain or
  a Keychain that does not answer leaves the store closed, with one
  line in the panel, `pluck doctor` and the log: "Pluck's data is
  locked: run `pluck store unlock` in a terminal". The daemon never
  prompts, hangs or mints a key. `pluck store unlock`, typed in a
  terminal, is the only call that allows the dialog. It reads the key
  (never writes or mints one), proves it against the encrypted files,
  and reads it again with dialogs off, so "Allow" is told apart from
  "Always Allow". `scripts/install.sh` runs it in the foreground before
  it swaps anything (see Upgrades). Secret values (service `Pluck`) are
  read as before, when the user picks one.
- **Linux, the Secret Service:** before every call (the data key and each
  Secret value) Pluck reads the default collection's `Locked` property,
  which never prompts, and asks nothing while the keyring is locked,
  missing or not answering, so GNOME Keyring's unlock dialog
  (gcr-prompter, which grabs the keyboard and pointer) never comes up
  from the daemon. Each call is bounded (5 s); after one that failed or
  did not answer the process asks nothing more. The store stays closed
  with one line naming `pluck store unlock` (in a terminal, the only call
  that asks) and `pluck daemon restart`. The systemd unit restarts the
  daemon on failure only, at most 5 times in 10 min.
- **No Keychain** (an SSH session, a locked login keychain): the log and
  `pluck doctor` say so and the encrypted files stay closed: nothing is
  read, moved aside, swept or written. Never plaintext, never a new key
  file.
- **Never a fresh key over data.** Encrypted data with no Keychain item,
  or with an item that does not open it: the store stays closed and the
  item is not touched; the line names `pluck store recover` and `pluck
  store import`.
- **Upgrades** (3.17.1, the safe-upgrade rule). `install.sh` stages
  and signs the new build, runs `<staged> store unlock` (Deny or any
  failure: nothing changes, exit 1), copies the data files to
  `~/.pluck/backup/pre-<version>/` (`pluck store backup`: the encrypted
  files as they are, each proved with the key; a plaintext one would be
  encrypted on the way in; 0700/0600; the newest two kept), keeps the
  installed app as `Pluck.app.prev`, swaps, restarts the daemon, and
  checks with `pluck doctor --json` (counts and state, never data) that
  the store is open with the same counts. If not, it puts the previous
  app back. The daemon is restarted by launchd, not by itself, so there
  is no exec to hand the key across (`--key-fd`). A restart of the same
  build does not ask.
- **Tests.** Unit tests use a fixed `cfg(test)` key and never reach the
  Keychain or `~/.pluck` (`paths::dir` is a temp dir under `cargo test`).
  The end-to-end tests use `PLUCK_TEST_KEY` (honoured by debug builds
  only, and only with `$PLUCK_HOME` set; since 3.17.1 proved against the
  files like the Keychain's key, so a wrong one never writes over them). `tests/keychain_scratch.rs`
  uses the real Keychain under scratch accounts and deletes them with a
  drop guard (`pluck store forget-keychain`, refused for `~/.pluck`).

## Moving to a new Mac, recovery

- `pluck store export FILE` writes every data file (decrypted) and the
  Secret values into one file, 0600, encrypted with XChaCha20-Poly1305
  under an Argon2id key from a passphrase (64 MiB, 3 passes, 1 lane,
  stored in the header with the salt). The passphrase (12+ characters,
  asked twice on a terminal) comes from the terminal with echo off or one
  stdin line, never argv or env. The Keychain data key is never exported.
- `pluck store import FILE [--replace]` runs only with the daemon stopped
  (it holds the instance lock, so a LaunchAgent copy waits): it checks the
  passphrase, stages the files re-encrypted under this Mac's key, puts
  the Secret values into this Mac's Keychain (account rule above), then
  renames the files in. `--replace` keeps the current files in
  `before-import-<UTC stamp>/` (still encrypted) with their Secret values
  in `secret-values.json` (encrypted the same way). A wrong passphrase
  touches nothing.
- `pluck recovery create | rotate` makes an age X25519 pair, prints the
  secret once (never stored, logged or put in history) and writes the
  recipient to `$HOME/.config/dhishumb/recovery.pub` (0600, dir 0700;
  `$DHISHUMB_RECOVERY_PUB` overrides, honoured in every build). The daemon
  seals its data key to it at start (`db-key.age`). `pluck store
  recover` takes the secret from the terminal (echo off) or stdin, opens
  the blob, proves the key opens the store and writes it into the
  Keychain. Old secrets still open old copies.

## Egress inventory

Every way data leaves the Pluck process (3.17.0). "Asked" says whether
the user's own action causes it.

### Network

| What | Where to | When | Carries | Asked |
| --- | --- | --- | --- | --- |
| Artifactory REST calls | `/usr/bin/curl` to the host in `artifactory_url` (config) | opening or refreshing the Artifactory source, Test, Restore | the AQL / path, and the login in curl's stdin config (`-q -K -`: no `~/.curlrc`; `user = "id:password"` only in the config, never argv); `https://` only (plain `http://` only to `127.0.0.1` / `localhost` / `[::1]`), no `user:pass@` in the URL, no `-k`, certificate checks on, no redirects followed, `proto =http,https`, `noproxy localhost,127.0.0.1`; curl's environment is only the proxy (`http(s)_proxy`, `ALL_PROXY`, `NO_PROXY`), CA (`CURL_CA_BUNDLE`, `SSL_CERT_FILE`, `SSL_CERT_DIR`) and locale variables | yes |
| Pluck's own network | none: no HTTP client, no socket code, no telemetry, crash upload or update check; no dependency in `Cargo.lock` makes network calls on macOS | never | nothing | — |

Kludge, Issei and Podman/Docker make their own network calls (Kludge's
`http send`, `cloud login`, models); Pluck only starts them (below).

### Processes Pluck starts

Every child is started directly (no shell) through `command.rs` or
`terminal.rs`. Tools are found on `$PATH`, then `~/.local/bin`,
`/opt/homebrew/bin`, `/usr/local/bin`; system tools by absolute path.
Children other than curl inherit Pluck's environment: under launchd
that is launchd's small environment; a daemon started from a terminal
without the LaunchAgent (`pluck daemon start` with no agent installed)
carries that terminal's environment to the user's own tools, which may
need it (Kludge's AWS profile, Issei's PATH).

| Child | argv | stdin | env | Output |
| --- | --- | --- | --- | --- |
| `kludge` (3.48.0, Debug, Kludge 8.15.0) | `debug --set <name> --ended <app> --reason -` once per app when an app of a debug launch ended after Kludge opened; `--entry <app>=<file>` on the Kludge pane's `debug --set` (a file path from Issei's `debug_ready`) | the reason: its first line, ANSI removed, at most 300 characters (Issei's `fail` reason, which Issei masks), on stdin | inherited | log: the app and Kludge's answer (exit code), never the reason |
| `kludge` (3.48.0, Debug, Kludge 8.15.0) | `debug --set <name> --relaunch --app <app>=<dir>:<port>:<adapter>... [--entry <app>=<file>...]` once per Debug that reuses the set's Kludge pane, when the apps are ready; `debug --set <name> --close` before a new Kludge pane opens with the set. Control calls (no server, session or window started), 5 s each | none | inherited | log: the set, Kludge's exit code and, on exit 3 (its running server is another version), its one stderr line, also in the footer |
| `kludge` | verbs, profile / key / table / collection names, request paths, presets, `db get <table> <key>`, `db rows` with the typed key prefix, `http import <path>`, the typed text of `kg why`, `kg neighbourhood` and `kg links` (Kludge reads no `-` for them); `-` in place of the search text for Kludge 7.1.0+ (below 7.1.0: the text itself) | 7.1.0+: **the typed search text** of `notes search`, `kg search`, `kg symbol` and `kg show` (also the searches Ask Kludge… runs on the question, and a hit's symbol for `kg show`); the Ask question (`ask -`), a profile value (`profile set … --secret`), a curl command from the clipboard (`http import --curl -`) | inherited | shown in the panel; the log gets the verb (first two args), exit code, time and the first stderr line masked when it looks secret |
| `issei` | slugs, app and env names, key names, `launch … --env --mode`, `restore --json [--run N]`; `doctor --json` for `recovery status` (2.0.0+, never `--apply`); 3.47.0, per Debug start: `settings get editor-command\|editor-args\|open-editor-on-debug\|editor-is-a-terminal-app --json` (none a secret; a `secret: true` answer is refused), and once the apps settle `debug attach-config <slug> --json` (ports, folders, VS Code configurations; no env values) | an env value (`env set`) | inherited, `PATH` from `issei_path` + toolchains | panel; log as above |
| `ply` | `run <session> --tab … --cwd <root> --title <t> -- <argv>` (an Issei launch or a Kludge run; 3.48.0: `run debug --split right --size 35% --at <kludge pane> --at-title "kludge: <name>" … --keep -- <issei argv>` for Issei beside a reused Kludge pane), `close-pane`, `ls`, `delete`, `send <session> <shell-quoted line>` (types into the user's session), `attach`; 3.0.0+: `store status --json` (read-only: only `recovery` and `state` are read; for `recovery status` and a session listing's "locked" note). Never `store unlock`, `seal`, `recover` or `import` | none | inherited (`PATH` for Issei) | session, pane and tab ids logged, never the command |
| `yoink` (3.35.0) | `ls --json`; `reveal <id> --field password\|card.number\|notes` (the entry's id from `ls`, never a value); `gen --length N [--no-symbols] [--save <title> [--username u] [--url u]]`; `store status --json` for `recovery status` (2.0.0+); and in a terminal window `store unlock` (the user answers the Keychain there; Pluck never reads or writes Yoink's key). Never `adopt`, `password change`, `migrate` or `recover` | none | inherited | the list: titles, usernames, sites, tags (no secrets in it); a revealed or generated password is read from the stdout pipe straight into `paste::paste_secret` (`copy_secret` after Open site: no keystroke), written with the concealed, transient and Pluck no-history pasteboard types (`paste::SECRET_TYPES`, as `copy_text(_, false)`), never shown, logged or kept in history; the log gets the verb, exit code, time and the first stderr line |
| `tatami` | `list-windows --all --json`, `list-monitors --json`, `list-workspaces --all --json`, `focus --window-id N`, `close`, `move-node-to-workspace <name>`, `workspace <name>` (names from Tatami's own listing) | none | inherited | window titles and workspace names shown; first stderr line logged |
| `podman` / `docker` | `ps`, `machine list`, `stop|start <name>`, and in a terminal `exec -it <name> sh`, `logs -f`, `machine ssh` | none | inherited | names shown; first stderr line logged |
| `/bin/ps`, `/bin/kill` | `-x -U <uid> -o …`; `-TERM|-KILL <pid>` (Pluck's own pid refused) | none | inherited | — |
| `/bin/launchctl` | `print|bootstrap|bootout|kickstart gui/<uid>/com.dhishumb.pluck` | none | inherited | status |
| `/usr/bin/open` | `-na Ghostty|kitty|Plyterm --args …` (a container or Ply command), the System Settings Accessibility URL, `~/.pluck/pluck.log` | none | inherited | — |
| `/usr/bin/osascript` | `tell application "Terminal" to do script "<shell-quoted command>"` | none | inherited | — |
| `/usr/bin/pkill` | `-f "ply attach <session>$"` (Pluck's own throwaway sessions) | none | inherited | — |
| `/usr/bin/curl` | `-q -K -` | the config above | proxy, CA, locale only | body and status |
| Issei's editor (3.47.0, the Debug editor route) | Issei's `editor-command` and `editor-args` with `{root}`/`{files}` the project's root, `--wait`/`-w` dropped; only when Issei's *open editor on debug* is on and it is no terminal app or Kludge; once per project per debug run | none | inherited, `PATH` the launch's; its own process group, in the project's root | — (the argv is logged: a command and a folder) |
| `pluck` itself | `daemon`, `settings` (detached) | none | inherited minus `__CFBundleIdentifier`, `XPC_SERVICE_NAME` | — |

### Files written outside `~/.pluck`

| File | When | Mode |
| --- | --- | --- |
| `~/Library/LaunchAgents/com.dhishumb.pluck.plist` | Launch at login on, install, a moved binary | 0600 |
| `$HOME/.config/dhishumb/recovery.pub` (or `$DHISHUMB_RECOVERY_PUB`) | `pluck recovery create | rotate`, Settings › Security | 0600, dir 0700 |
| the export file the user names | `pluck store export FILE` | 0600 |
| `$TMPDIR/pk-<hex>` and `.go` | opening a Plyterm tab for a command (deleted by the script itself) | 0600, created new (never follows an existing name) |
| `~/.pluck/backup/pre-<version>/` (inside the data dir) | `pluck store backup`, run by `install.sh` before a swap | 0700 / 0600, encrypted as the data files are; the newest two kept |
| `/Applications/Pluck.app.prev` | `install.sh`, the build it replaced (put back if the post-check fails) | as installed |
| Keychain items | data key: first start, `store import`, `store recover`; Secret values: saving a Secret, `store import` | Keychain |

### Clipboard, keystrokes, Accessibility, notifications

| What | When | Carries | Asked |
| --- | --- | --- | --- |
| Clipboard write | picking an item, `pluck copy`, `pluck paste --clipboard` | the item | yes |
| Clipboard write, kept out of history | copying a token, a curl command, a revealed value, a secret detail, the recovery key | the text, marked `org.nspasteboard.ConcealedType` (other clipboard managers skip it) and `dev.dhishumb.pluck.no-history` (every Pluck daemon skips it) | yes |
| Secret paste | picking a Secret | the value, then the previous text put back (or the clipboard cleared) 0.5 s after the paste, 5 s if the keystroke failed, at most 30 s | yes |
| Synthesized Cmd+v / Cmd+c | paste on select (Accessibility granted), the global copy chord | key events | yes |
| Accessibility API | start (asks once unless isolated), focus restore | reads: trusted state, modifier key state, frontmost app, window owner pids | — |
| AppleScript | only Terminal.app `do script` above | the command | yes |
| Notifications | none | — | — |

macOS can hand any clipboard write to the user's other devices
(Universal Clipboard, when Handoff is on); the concealed type does not
stop that.

### The local socket

`~/.pluck/pluck.sock`, 0600 inside the 0700 data dir; every connection's
peer uid is checked (`getpeereid`) and another user's is refused. Any
process of the same user can: list and read the history (`List`, `Get`),
copy, remove, pin, clear, open the panel, the note editor, Settings or a
menu, reload the config, quit, move legacy Secret values, run the Kludge
and store doctors. No Secret value and no key ever crosses it.

### Logs

`pluck.log` carries counts, ids, kinds, names (hotkeys, profiles,
sessions, containers), timings, paths under the data dir, and the first
stderr line of a failed tool (masked when it looks secret). Never
clipboard text, a note, a Secret label or value, a token, an env value,
the Artifactory login or curl config, a Kludge question or answer, or a
menu's lines. serde errors from a tool's answer and panic messages have
their quoted parts removed. Both logs keep one hour (error and panic
records a day).

### Accepted, with reasons

- **Kludge search text in argv: fixed for Kludge 7.1.0** (3.17.1).
  For 7.1.0 and later (`kludge --version`, asked once per panel),
  `notes search`, `kg search`, `kg symbol` and `kg show` get `-` and
  the text on stdin, so it never shows in `ps` or EDR argv logging. A
  Kludge below 7.1.0 still gets the text as an argument (it has no
  other way). `kg why`, `kg neighbourhood` and `kg links` take no `-`
  in 7.1.0 and keep their typed text in argv; that needs a Kludge
  change. Pluck uses no `http history` search.
- **Inherited environment for the user's tools.** Kludge, Issei, Ply and
  the container engines need the user's environment. Only curl, which
  talks to a remote host, gets a cleaned one.
- **Unmasked first stderr lines** from tatami, podman/docker, `ps` and
  launchctl: these tools do not print user secrets.

### Fixed in 3.17.1

Kludge 7.1.0's queries on stdin (above); the data key read with Keychain
dialogs off and bounded, a locked store said in one line, `pluck store
unlock`; the installer's safe upgrade (prove the key, back up, keep
`.prev`, check, roll back); `PLUCK_TEST_KEY` proved against the files.

### Fixed in 3.17.0

The data key moved from `~/.pluck/.key` into the Keychain; `umask 077`
and owner-only modes on the data dir, its files, the log and the lock
(tightened at start); the socket's peer uid check; `atomic_write` resets
a stale tmp file's mode; curl: `-q` (no `~/.curlrc`), TLS only (plain
http only to loopback), no login in the URL, a cleaned environment; the
Plyterm temp script 0600 and created new; no-history copies marked
concealed and with Pluck's own type (so a Settings window's copy never
enters the daemon's history); `paste_text` / `paste_secret` do nothing in
an isolated daemon; `open` by absolute path; a Secret's label no longer
logged; unexpected daemon answers logged by kind, never with contents;
serde errors and panic messages logged without quoted values.

## Dependencies

`./scripts/audit.sh` (`cargo audit --deny warnings`) is a release gate.
3.17.1: 0 vulnerabilities (450 crates; `security-framework` 3.7, already
under `apple-native-keyring-store`, is now also a direct macOS dependency
for the dialog-free data-key read). Ignored in `.cargo/audit.toml`, both
informational "unmaintained" advisories in build-time-only proc macros
of `age` (its `i18n-embed-fl` localisation macro), not linked into the
binary:

- `RUSTSEC-2026-0374` basic-toml (parses age's bundled `i18n.toml` at
  compile time).
- `RUSTSEC-2026-0173` proc-macro-error2.

`age` stays on 0.11: 0.12 adds `p256` / `crypto-bigint` 0.5
(`RUSTSEC-2026-0387`, timing side channels, fixed only in 0.7), which
Pluck's X25519 use does not need. No bundled C code: no SQLite, no
`vendor/`.

## Git

`git log -p --all` was scanned for keys, tokens, passwords and private
keys (AWS, GitHub, Slack, OpenAI/Anthropic, Google, JWT, bearer tokens,
PEM private keys, age secret keys, `password = "…"`-style assignments,
URLs with a login, 64-hex strings). Hits were only fake test values
(`src/sources/artifactory/creds.rs`, `src/sources/artifactory/tests.rs`,
`docs/plans/pluck-kludge.md`, Kludge fixtures under
`src/sources/testdata/`), container ids in Podman/Docker fixtures and
`src/sources/containers.rs`, and `Cargo.lock` checksums. The installer's
fixed PKCS#12 transport password in `scripts/codesign-lib.sh` protects a
bundle that exists for a moment in a temp dir and is deleted after
import. `target/`, `dist/`, `.env*`, key, PEM, PKCS#12, age, export and
database files are in `.gitignore`.
