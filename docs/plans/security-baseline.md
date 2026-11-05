# Security baseline (all products)

One standard for Pluck, Kludge, Ply, Tatami, Issei and Ermine, coordinated
from Pluck (2026-11-05). Each product's own session does its own repo and
reports back against the checklist at the end. Goal: a work machine's
scanners (EDR, DLP, dependency scanners) find nothing to flag, and nothing
leaves a product that the user did not mean to send.

## 1. Dependencies

- `cargo update` (within semver), then the newest compatible majors where
  the change is small. Rust toolchain current stable.
- `cargo audit` (RustSec, installed at `~/.cargo/bin/cargo-audit`) ends
  with **0 vulnerabilities**. Each remaining warning (unmaintained, yanked,
  unsound) is replaced, or kept with a one-line reason in
  `audit.toml` (`[advisories] ignore = [...]`) and in `docs/security.md`.
- Bundled C code counts: the SQLite / SQLCipher amalgamation version, and
  everything under `vendor/` (sqlite-vec etc.): name each version and
  check it against its upstream advisories.
- Add `scripts/audit.sh` (runs `cargo audit --deny warnings` unless
  ignored) and make it one of the release gates.

## 2. Data at rest: encrypted, key in the Keychain

What a scanner flags: a plaintext `SQLite format 3` file holding tokens, a
key or PEM file in the home directory, files other users can read.

- **Database.** SQLite becomes SQLCipher 4 (rusqlite feature
  `bundled-sqlcipher`; on macOS it should build with CommonCrypto, no
  OpenSSL: verify, and do not vendor OpenSSL unless it must). Opened with
  `PRAGMA key = "x'<64 hex>'"` (a raw key, no passphrase KDF) as the first
  statement, then `PRAGMA cipher_memory_security = ON` if the cost is
  fine. WAL stays on (WAL frames are encrypted). Extensions such as
  sqlite-vec are built against the SQLCipher `sqlite3.h`.
  Ply moves its `state.redb` to SQLCipher too (`~/.ply/state.db`,
  migrated once from the redb), so every product with a database uses
  the same engine. Pluck keeps its encrypted JSON files
  (XChaCha20-Poly1305, `crypto.rs`), its key moving to the Keychain.
- **Key.** 32 random bytes per product, made once, stored as a macOS
  Keychain generic password: service `dev.dhishumb.<product>`, account
  `db-key`, accessible `WhenUnlockedThisDeviceOnly` (never iCloud
  synced). Where that needs the data-protection keychain and an
  entitlement a self-signed binary cannot have, the item goes in the
  login keychain instead (never iCloud synced; its ACL trusts only the
  product's signed binaries, so any other process gets a password
  prompt). No key file on disk. The Keychain item's ACL trusts the
  product's binaries, so each product signs with its own **stable**
  self-signed identity (`<product>-codesign`, made once by the existing
  `scripts/codesign-lib.sh` pattern; Pluck, Ply and Tatami already do),
  never ad hoc: an ad hoc signature changes every build and the Keychain
  would prompt or refuse after each rebuild.
  **The signing key itself must not be usable by every app**: since the
  Keychain trusts whatever that identity signs, a program that can sign
  with it can read the store key silently. Import it with
  `security import ... -T /usr/bin/codesign` only: never `-A` and never
  `-T /usr/bin/security`. `codesign` then asks once on the first signing
  ("Always Allow"). Identities already made with `-A` keep their
  certificate (so TCC grants and Keychain ACLs still match) and get
  their private key's access list narrowed to codesign by the user once
  in Keychain Access. Every binary that opens the
  store (CLI, daemon, app) is signed with that identity.
- **Why not a public/private key pair.** The same process reads and
  writes the store, so an asymmetric pair adds nothing over a symmetric
  key: its private half would still have to live somewhere, which is the
  Keychain's job. (A Secure Enclave key would need an Apple Developer
  team ID for its entitlement; out of reach for self-signed builds.)
- **Every rebuild is a new binary to the Keychain** (found by Ply 3.0.x):
  with no team ID, macOS partitions the item by cdhash, so a new build
  reads it only after one prompt ("Always Allow" asks for the login
  password); with interaction disabled it gets errSecAuthFailed. So the
  installer opens the store once in the foreground after signing (the
  prompt comes at install time), background processes read without
  interaction under a short bound and report "locked" with the unlock
  verb rather than hang, and a process that re-execs itself hands the
  key across the exec (a pipe whose read end alone crosses, `--key-fd`).
- **No Keychain** (an SSH session, a locked login keychain): the product
  says so and does not open the store. It never falls back to plaintext
  or to a key file. Tests use a test-only override (`<PRODUCT>_TEST_KEY`
  honoured only in `cfg(test)` / debug builds, or a scratch Keychain).
- **Migration** on first start of the new version: open the plaintext
  file, `ATTACH ... KEY`, `SELECT sqlcipher_export(...)`, `PRAGMA
  integrity_check` and row counts on the new file, atomic rename, then
  delete the plaintext file with its `-wal`, `-shm` and any `*.bak`
  copies the product made. Logged as counts only. Idempotent; a crash
  halfway leaves the plaintext file in place and retries.
- **An upgrade never leaves the running product worse off** (Ply 3.0.1
  locked a live session and lost its tab names and panes, 2026-11-05):
  1. Before a storage migration, an automatic encrypted backup of the
     current store (`<store>.pre-<version>`, 0600; the last two kept).
  2. The installer proves the *new* build can read the key in the
     foreground (the one prompt) before it stops or swaps the old one;
     if it cannot, the old one keeps running and the installer says why.
  3. After a swap or restart, the installer checks that the store is
     open; if not, it puts the old build back.
  4. State that lives only in a running process (layouts, names, open
     sessions) is handed across the exec, never rebuilt from a store the
     new build cannot read yet.
  5. The migration is dry-run first on a copy (counts, integrity) and
     the installer prints what will change before it does.
- **A real store is never touched by a test or a build.** Migration is
  proved on scratch copies of fake data. The user's own store migrates
  when the user runs the installed new version.

## 2b. Moving to a new Mac

The key lives only in this Mac's login keychain. Migration Assistant
carries the login keychain (and the `<product>-codesign` identity) across,
but a fresh setup, which is what work IT often does, would leave every
store unreadable. So each product with a store gets:

- `<product> store export <file>`: writes a copy of the store encrypted
  with a **passphrase** the user types (SQLCipher passphrase mode, its
  default PBKDF2-HMAC-SHA512 KDF; Pluck: its files in one archive under
  an Argon2id-derived key). The passphrase comes from the terminal or
  stdin, never argv or env; at least 12 characters, asked twice. The raw
  Keychain key is never exported. The file is `0600`.
- `<product> store import <file>`: asks for the passphrase, checks the
  copy (`integrity_check`, counts), then re-encrypts it under this Mac's
  own Keychain key (`sqlcipher_export` into a new file, atomic rename).
  It refuses when the store here already has data, unless `--replace`,
  which first keeps the current store aside as an encrypted backup.
- No `--json` change to anything else. Pluck gets a "Move to a new Mac"
  action that runs every installed product's export into one folder
  with one passphrase (sent to each on stdin), and the import the same
  way.
- Tests: export on scratch, import into a second scratch data dir with a
  different scratch Keychain account, rows identical; wrong passphrase
  refused without touching the store.

## 2c. The master (recovery) key

One key the user keeps offline (written down, or in a password manager)
that opens every product's store on any Mac, without the Keychain.

- **A key pair, age format** (the `age` crate, X25519). The secret half,
  `AGE-SECRET-KEY-1...`, is made once by `pluck recovery create`, shown
  once (and copyable without entering clipboard history), and never
  stored by anything. The public half (`age1...`) is written to
  `$HOME/.config/dhishumb/recovery.pub` (`0600`; tests point
  `DHISHUMB_RECOVERY_PUB` at a scratch file and never use the real one).
- **Each product seals its own data key to it**: `<data dir>/db-key.age`
  (`0600`), the 32-byte Keychain key age-encrypted to the public key.
  Done on start when `recovery.pub` exists and the blob is missing or
  sealed to another key, and on `<product> store seal`. Sealing needs
  only the public half, so the products never hold the master key. The
  blob is useless without the secret half; it is not a key file a
  scanner would flag.
- **The green light**: `<product> store recover` reads the secret key
  (TTY with echo off, or one line on stdin; never argv or env), opens
  `db-key.age`, proves the key opens the store, and writes it into this
  Mac's Keychain (the account rule of section 2 applies). Works on a new
  Mac with the data dir copied across (or after an import), when the
  Keychain item was lost, or after a password reset. Exit 1 with one
  stable line when the key does not match.
- **Rotation**: `pluck recovery rotate` makes a new pair, shows the new
  secret once and replaces `recovery.pub`; every product reseals on its
  next start or `store seal`. Old secrets still open old copies
  (backups), and the docs say so.
- `pluck recovery status` lists each installed product: sealed to the
  current key, sealed to an old one, or not sealed.
- A hardware key (a YubiKey through `age-plugin-yubikey`) can later be
  the holder: its recipient goes in `recovery.pub` and nothing else
  changes.

## 3. Files, sockets, processes

- `umask 077` (or explicit modes) from the first line of `main`: data
  dirs `0700`, files `0600`, sockets `0600` in a `0700` dir; existing
  files and dirs tightened on start. Sockets check the peer uid.
- Logs carry counts, ids and kinds, never a secret, a value, a token, a
  note or clipboard text, or a full command line that may hold one.
  Types holding secrets get a redacting `Debug`; panics never print them.
- Child processes: no secret in argv (stdin, a `0600` file or an env var
  set only for that child); the child's env is what it needs, not the
  whole parent env when that env holds tokens.
- Config backups (`*.bak*`) inherit the original's mode.
- **Log retention: one hour** (the user's decision, 2026-11-05). Every log
  a product writes (its own log file, a launchd stdout/stderr file it
  names, logs it keeps of what it ran) drops lines older than an hour,
  trimmed from the front on start and every 5 minutes, in place (launchd
  appends, so no gap). Error and panic lines are kept for 24 hours so an
  overnight failure still leaves a trace. Logs are plain text (colour only
  to a terminal). Rotated or old log files (`*.log.1`, `*.old`) are
  deleted. Tatami 1.3.4 is the reference: a record is a stamped line plus
  the unstamped lines after it (backtraces), and a panic hook writes a
  stamped `ERROR panic: …` line first, since Rust's panic message carries
  no time to keep it by.

## 4. What leaves the product (egress inventory)

Add `docs/security.md` to each repo with one table: every way data
leaves the process. Columns: what, where to (host / path / process),
when, what it carries, and whether the user asked for it.

- Network: every host, scheme (TLS only, certificate checks on), proxy
  behaviour. No telemetry, crash upload or update check unless listed
  and opt in.
- Processes spawned, and what goes to them (argv, env, stdin).
- Files written outside the product's own directory.
- Clipboard, pasteboard, notifications, AppleScript and Accessibility
  events.
- Local sockets and who can connect.
- LLM / embedding calls: which endpoint, what text is sent (Kludge).
- Git: `git log -p` scanned for secrets (gitleaks or an equivalent
  pattern scan of the whole history); `dist/`, `target/`, databases and
  `.env` files ignored and never committed.

Anything surprising is fixed, not just listed.

## Report back to Pluck (pluck-a3)

1. `cargo audit` before and after (counts), and what stays ignored and why.
2. Store encrypted: which files, SQLCipher / AEAD, Keychain service name,
   signing identity, migration proved on scratch (how).
3. Modes after the change (`ls -la` of the data dir, from a scratch HOME).
4. The egress table, and what was fixed.
5. `store export` / `store import` proved on scratch (rows identical,
   wrong passphrase refused).
6. `store seal` / `store recover` proved on scratch (a scratch recovery
   pair; recover into a second scratch dir; a wrong key refused).
7. Version released, and the one command the user runs to upgrade.

The usual rules hold: scratch stores with fake values only; never read,
print or log the user's real data or secrets; never send to real external
services; Ply scratch daemons isolated (`XDG_RUNTIME_DIR`, `PLY_STATE_DIR`,
`HOME`) and stopped with `ply daemon stop --force`.
