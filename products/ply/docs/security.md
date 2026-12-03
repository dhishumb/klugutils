# Security

What plyterm keeps, who can read it, and every way data leaves it. Kept
to the shared baseline for the dhishumb tools (dependencies, data at
rest, files and sockets, egress). Update this page in the same commit as
any change that adds a row.

## Dependencies

`scripts/audit.sh` runs `cargo audit --deny warnings` and is a release
gate (`docs/RELEASING.md`, step 0). It passes with 0 vulnerabilities.

The warnings it is allowed to skip, all listed in `.cargo/audit.toml`,
come from the GPU text stack (glyphon 0.6, wgpu 22, cosmic-text 0.12,
winit). Clearing them means moving that stack to new majors, which is a
renderer rewrite of its own:

| Advisory | Crate | Kind | Why it stays |
| --- | --- | --- | --- |
| RUSTSEC-2024-0436 | paste | unmaintained | proc-macro, build time only (metal ← wgpu-hal 22) |
| RUSTSEC-2026-0206 | rustybuzz | unmaintained | cosmic-text's shaper; parses only fonts installed on this machine |
| RUSTSEC-2026-0192 | ttf-parser | unmaintained | fontdb, ab_glyph (winit's Wayland decorations), our glyph-coverage probe; same input |
| RUSTSEC-2026-0253 | lru | unsound | in `LruCache::pop` with a panicking key; glyphon calls only `peek_lru` / `pop_lru` |
| RUSTSEC-2026-0002 | lru | unsound | in `IterMut`; glyphon never iterates mutably |
| RUSTSEC-2026-0374 | basic-toml | unmaintained | age's i18n proc-macro, build time only, reads age's own translations |
| RUSTSEC-2026-0173 | proc-macro-error2 | unmaintained | the same proc-macro, build time only |

age is pinned to 0.11: 0.12 adds p256 "tag" recipients, which pull in
crypto-bigint 0.5 (RUSTSEC-2026-0387, timing); ply only uses X25519.

The one bundled C library is SQLCipher 4.20.0 on SQLite 3.54.1
(`sqlcipher-src` 420.0.0, via `libsqlite3-sys` 0.40 `bundled-sqlcipher`),
built against CommonCrypto on macOS and the system libcrypto on Linux.
Neither version has an open advisory. (4.19.0 / SQLite 3.53.4 had
RUSTSEC-2026-0502, fixed in 3.6.0.)

## Data at rest

Everything lives under `~/.ply` (or `$PLY_STATE_DIR`, `$XDG_DATA_HOME/ply`,
`$XDG_CONFIG_HOME/ply`). Directories are `0700` and files `0600`. `ply`
and `plyd` put that back on every start (a hot-swap counts), recursively,
without following symlinks, so files an older build or a person left
readable are fixed too.

| Path | Holds |
| --- | --- |
| `state.db` (`-wal`, `-shm`) | every session's layout, cwds, pane names, and each pane's screen and scrollback; the shell command history (`[shell] history`, 50 000 commands with their directory and exit status); **encrypted** |
| `state.db.bak-*` | what `ply store import --replace` replaced; encrypted the same way |
| `db-key.age`, `db-key.age.recipient` | the state key sealed to your age recovery recipient, and which one |
| `open_windows` | the sessions that have (or had, before a logout or restart) a window open, one line per window: its pid and session name |
| `checkpoints/<name>/` | an encrypted copy of `state.db`, `config.toml`, `last_session`, `db-key.age` |
| `ai_history/<session>.jsonl` | the AI sidecar's conversation, questions and answers |
| `run/sock` | the daemon socket (`0600`, in a `0700` dir) |
| `run/ctx-<pane>.txt` | the last 40 lines of a pane, for the AI sidecar; deleted after an hour, and on a cold daemon start |
| `run/ai-diff-*.patch` | diffs the AI proposed, for the viewer; deleted after an hour, and on a cold daemon start |
| `run/keymap.txt` | the key bindings, for the AI sidecar |
| `run/attach.lock` | empty; a starting window holds it while it picks a session |
| `shell/` | zsh integration files (`ZDOTDIR` shim) |
| `config.toml`, `config.toml.bak-*` | settings; the backups are tightened like the rest |

Scrollback is terminal output and can hold anything a program printed,
secrets included, so the state is encrypted:

- **The database** is SQLCipher 4 (`rusqlite` with `bundled-sqlcipher`;
  on macOS it uses CommonCrypto, no OpenSSL), opened with a raw 32-byte
  key (`PRAGMA key = "x'…'"`) as its first statement. WAL stays on; WAL
  frames are encrypted too.
- **The key** is 32 random bytes made once, a generic password in the
  macOS **login keychain**: service `dev.dhishumb.ply`, account `db-key`
  for the real `~/.ply` and `db-key-<12 hex of sha256(state dir)>` for any
  other (a `PLY_STATE_DIR`, a scratch `HOME`), so a scratch run can never
  touch the real item. The real home comes from the password database,
  not `$HOME`. The login keychain is never iCloud-synced;
  `WhenUnlockedThisDeviceOnly` would need the data-protection keychain
  and an entitlement a self-signed binary can't have. plyd makes the item
  and is the only process that reads it (every `ply store` verb is done
  by the daemon), so the item's ACL holds one binary: plyd as signed by
  the installer's identity. On Linux the key goes to the Secret Service
  (GNOME Keyring, KWallet), or, where there is none, a `0600` file
  `db-key` beside the state; `ply store status` says which.
- **A hot-swap hands the key over.** A self-signed build has no team ID,
  so to the keychain every rebuild is a new binary (its partition is the
  cdhash) and reading the item would need a prompt. The old image instead
  passes the key to the new one in a pipe whose read end alone crosses
  the exec, named by `--key-fd` (only the fd number is on the command
  line); the new image reads it and closes it before it spawns anything.
  It is sent only to a build whose `--version` says `keyfd 1`.
- **Under klug, no prompt.** `klug update` (klugutils' klug 0.4.0) asks
  the Mac login password once per update, at the terminal, and
  `install.sh` calls `"${KLUG_GRANT:-:}"` on each binary it signs: klug
  adds plyd's new cdhash to the item's partition list (the item's access
  list already trusts plyd signed with klugutils-codesign), so
  `--check-key` below reads with no prompt. Installed by hand, it asks
  once per build.
- **An install asks first, in the foreground.** Before it swaps the
  daemon, `install.sh` runs the new `plyd --check-key`, which reads the
  key itself; the macOS prompt a new build needs comes up there (choose
  Always Allow), and if the new build can't read the key within two
  minutes the daemon is left on the old build, untouched. After the
  swap, a state that isn't open makes the installer put the previous
  build back (all three binaries) and swap the daemon onto it.
- **Layouts cross the swap in the manifest**, so even a new image that
  can't open the state rebuilds every tab, split and name as it was.
- **A copy before each new version writes**: the first time a build
  opens the state it keeps `state.db.pre-<version>` (same key, `0600`);
  the newest two are kept.
- **plyd never waits on the keychain.** It reads the key with user
  interaction turned off and a 5 s bound, at start and on a hot-swap
  that wasn't handed the key. If that fails, it runs with persistence off: sessions work,
  nothing is written, every window says the saved sessions are locked
  (not lost) in a band of its own, `ply ls` prints a line starting
  `state: locked`, and `ply store unlock` (or `unlock` in a window's
  palette, which asks plyd over its own connection, off the window's
  thread) reads the key again letting macOS ask. Nothing on disk is
  renamed or deleted while locked, and a session ended then leaves what
  is saved under its name alone. A window's `restart now` first has the
  plyd it would start read the key (`plyd --check-key`, read-only; on
  Linux with `PLY_CHECK_KEY_QUIET`, which never asks the keyring), and
  stops nothing if it can't.
  It never falls back to plaintext, and never makes a new key over a
  state it can't open. Sessions a locked hot-swap adopted keep their
  saved layout untouched (the adopted panes each get a tab meanwhile),
  and it is put back on the live panes when the state opens.
- **Migration.** The first start of 3.0 copies `state.redb` into
  `state.db` in one transaction, checks `integrity_check` and the row
  counts, closes it, opens it again with the key read back from the
  keychain and checks again, renames it into place, and only then
  deletes `state.redb`. Any failure leaves `state.redb` for the next
  start. Plaintext checkpoints are converted the same way.
- **Moving to a new Mac.** `ply store export <file>` writes the state
  re-encrypted under a passphrase (SQLCipher's own KDF; 12 characters at
  least; never the keychain key), `0600`. `ply store import <file>`
  checks the passphrase, `integrity_check` and the counts, and stores
  the sessions under the new Mac's key; it refuses a state that has
  sessions unless `--replace`, which keeps the old one aside first.
- **Recovery.** With an age X25519 recipient in `DHISHUMB_RECOVERY_PUB`
  (the recipient, or a file holding it) or
  `~/.config/dhishumb/recovery.pub`, plyd seals the key to it as
  `db-key.age`, again whenever the recipient changes. Only the public
  half is ever on this machine. `ply store recover` reads the secret key
  from the terminal (echo off) or one line of stdin, decrypts the blob in
  the CLI, and hands the daemon the key, which proves it opens
  `state.db` before storing it.
- **Debug builds** never touch a real keychain or the real `~/.ply`
  state: they keep keys in a directory (`PLY_TEST_KEYSTORE`, else
  `<state dir>/.test-keystore`) and refuse the `db-key` account. Nor do
  they read `DHISHUMB_RECOVERY_PUB` or `~/.config/dhishumb/recovery.pub`:
  a test daemon's throwaway key is sealed only to `PLY_TEST_RECOVERY_PUB`,
  if set. A release build compiles that path out.

Owner-only modes keep other users of the machine out; the encryption
keeps the state unreadable to a scanner or a copied disk without the
key. Neither stops a process running as you.

## Sockets

`plyd` listens on `run/sock`, `0600` inside a `0700` directory, and also
checks every connection's peer uid (`getpeereid` / `SO_PEERCRED`), closing
any that is not its own user. Whoever can connect can drive every shell.

## Logs

`ply` and `plyd` log to stderr, which is `/dev/null` for the app and the
daemon unless `ply -f` runs it in a terminal. Logs carry ids, counts,
paths and errors, never pane text, keystrokes or command lines. The one
exception is opt-in debugging: `PLY_DUMP_PTY=1` logs every byte a pane
prints.

## What leaves plyterm

| What | Where to | When | Carries | User asked? |
| --- | --- | --- | --- | --- |
| Shell and `ply run` processes | child processes on a PTY | a pane opens | the daemon's environment (what launched the first `ply`) minus version-manager variables, plus `TERM`, `COLORTERM`, `PLY=1`, `TERM_PROGRAM`, `KITTY_WINDOW_ID`, `ZDOTDIR`; `ply run` adds only the caller's `PATH` | yes |
| AI sidecar → Ollama | `http://localhost:11434` (plain HTTP, loopback) | each question | the question, the conversation so far, and, when context is on, the pane's last 40 lines and the key bindings, all as they are | yes (`⌘i`) |
| AI sidecar → Anthropic / OpenAI / a custom gateway | `https://api.anthropic.com`, `https://api.openai.com/v1`, or the configured URL | each question, only with that provider configured | as above, with secrets blanked first (see below); the API key from config or env | yes |
| AI sidecar → GitHub Copilot | `https://api.github.com/copilot_internal/v2/token`, `https://api.githubcopilot.com` | first question, then each question | the token from `gh auth token` (kept in memory), then as above, secrets blanked | yes |
| `gh auth token` | child process | Copilot provider only | nothing in; reads the token out | yes |
| `ollama serve` | child process | the Ollama provider isn't answering | `--config` path only | yes |
| Clipboard (copy) | system pasteboard | a selection is yanked or copied | the selected text | yes |
| Clipboard (OSC 52 set) | system pasteboard | a program in a pane asks | what the program sent | the program did; on by default, like other terminals |
| Clipboard (OSC 52 read) | to the program in the pane, which may be a remote host over ssh | a program asks | the whole pasteboard, once you allow it | **asks by default**: the first query in a session puts a y / n question on the window naming the pane, its program and title; the answer holds for that session, and a no answers with an empty clipboard. `[clipboard] osc52_read = "allow"` answers without asking (neovim pastes over ssh this way), `"deny"` always answers empty |
| URLs | `open` / `xdg-open` | a link is ⌘-clicked | the URL | yes |
| A new window | `open -na Plyterm.app` | `ply`, `ply attach`, `ply run` with no window open | session name | yes |
| `$EDITOR`, the diff viewer | typed into a pane at a prompt | the finder or AI opens a file | the path | yes |
| Files outside `~/.ply` | none at run time; `scripts/install.sh` writes `~/.local/bin/` and `/Applications/Plyterm.app` | install | the binaries | yes |

Any provider whose URL is not `localhost`, `127.x` or `::1` gets the
question, the earlier turns and the pane context through a redactor
first (`crates/ply-ai/src/redact.rs`). Each secret becomes `[redacted]`
and the sidecar prints `[N secrets redacted before sending to <name>]`
(`ply-ai --once` prints it to stderr); `/ctx` shows the context as it
will be sent. It blanks AWS access key ids (`AKIA…`, `ASIA…`), private
key blocks (whole, or cut off by the 40-line window at either end),
`Authorization:` header values and `Bearer` tokens, GitHub (`ghp_`
`gho_` `ghu_` `ghs_` `ghr_` `github_pat_`), Slack (`xoxb-`, `xoxp-` and
kin), OpenAI and Anthropic (`sk-…`) keys, JWTs, and the value of
`NAME=value` / `NAME: value` assignments whose name says password,
passwd, secret, api key or token (`key` alone only when the value looks
generated). It is pattern matching: a secret in no known shape still
goes out. The history file keeps what you typed.

All HTTPS goes through reqwest with rustls and the bundled webpki roots;
certificate checks are on and nothing turns them off. reqwest honours
`HTTPS_PROXY` / `HTTP_PROXY` / `NO_PROXY` from the environment. There is
no telemetry, crash upload or update check.

## Repository

The whole history (`git log -p --all`) was pattern-scanned for AWS,
GitHub, Anthropic, OpenAI, Slack and Google keys, JWTs, private key
blocks and `key/secret/token/password = "…"` assignments: no hits.
The redactor's tests hold made-up credentials on purpose; the
token-shaped ones are assembled at run time, so no whole token is in
the source. No database, key or `.env` file has ever been committed;
`.gitignore` covers `target/`, `dist/`, `*.redb`, `*.db*` and `.env*`.
