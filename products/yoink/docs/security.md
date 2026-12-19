# Security: what yoink keeps, and every way data leaves it

The standard this follows is shared by the klugutils tools (Pluck, Kludge,
Ply, Tatami, Issei, Ermine, Yoink; `products/pluck/docs/plans/security-baseline.md`
§2, §2b, §2c, §3): a work machine's scanners find nothing to flag, and
nothing leaves a tool that the user did not mean to send. Checked for
2.0.0 (2026-11-23).

## The vault at rest

| What | Where | How it is kept |
|---|---|---|
| The vault (every entry: titles, usernames, passwords, URLs, notes, card fields, tags; the settings) | `~/.klugutils/data/yoink/vault.db` once that folder exists, else `~/.yoink/vault.db`; `$YOINK_DIR` overrides both; `config.toml`'s `db_path` for a vault used in place (`yoink adopt --in-place`) | **SQLCipher 4** (4.20.0 on SQLite 3.54.1, the amalgamation bundled by `libsqlite3-sys` 0.40 under rusqlite 0.42, the same as Issei and Ermine; CommonCrypto on macOS, OpenSSL on Linux). Raw 32-byte key (`PRAGMA key = "x'…'"`, no KDF), `cipher_memory_security = ON`, WAL on (frames are encrypted). Edited in place: a save writes its rows inside a transaction. File `0600` (created so; the `-wal` / `-shm` SQLite makes while it is open are created under `umask 077`), folder `0700`, both tightened on every open. |
| The key, day to day | macOS: the login keychain, generic password, service `dev.dhishumb.yoink`, account `db-key`, the key in hex. Linux: the Secret Service (`keyring` 3, `sync-secret-service`), the same service and account | Made once from the OS random source, written, **read back and compared** before anything is encrypted with it. The login keychain never syncs to iCloud. The item's access list trusts the binary that made it; every build is signed with one stable self-signed identity (`SIGN_IDENTITY`, else `klugutils-codesign`, else `yoink-codesign`, `scripts/codesign-lib.sh`), but with no team ID the keychain goes by the binary's cdhash, so **a rebuilt yoink gets one dialog** when installed by hand ("Always Allow"; `klug update`, klugutils' klug 0.4.0, grants it instead with the login password typed once per update, as `codesign-lib.sh` calls `"${KLUG_GRANT:-:}"` after signing): `install.sh` takes it by running `yoink store unlock` in the foreground, and `yoink store unlock` does the same by hand. **A program's call** (`--json`, or no terminal on stdin: Pluck's) reads with keychain interaction off (`SecKeychain::disable_user_interaction`) and within 5 s (a reading thread with a time limit): a refused read is exit 3 with the line that names `yoink store unlock`, never a dialog nobody answers. The account is `db-key` only for the real folder, old (`~/.yoink`) or new (`~/.klugutils/data/yoink`), under the passwd database's home (never `$HOME`), and only while neither `YOINK_DIR` nor `KLUG_HOME` is set (klug-paths' `key_account`); every other folder (a scratch run, a test) uses `db-key-<12 hex of sha256(canonical dir)>`, so nothing run against a scratch vault can touch the real key. Proved on 2026-11-23 against the real login keychain with a hashed scratch account (`key::tests::platform_keystore_round_trip_on_a_scratch_account`, `--ignored`): written, read back with interaction off, deleted. |
| The key, for another computer | `vault.key` beside `vault.db`, `0600` | The key wrapped with the user's **transfer password**: `YOINKK01 | version | Argon2id m,t,p | salt (32) | nonce (24)`, then XChaCha20-Poly1305 over the 32 key bytes with that header as associated data. Argon2id at 64 MiB, t=3, p=1 or stronger (a migration keeps the 1.x vault's costs when they are higher; a password change never lowers them). The password is read from the terminal with echo off, or one stdin line; never argv or env. Minimum 8 characters. `yoink adopt` unwraps it on the other computer, checks the key opens the vault, and only then copies anything or writes the keychain; a wrong password changes nothing. `yoink password change` re-wraps it; the database is unchanged. |
| Linux: a locked keyring | the Secret Service | Before every call yoink reads the default collection's `Locked` property, which never prompts, and asks nothing while it is locked, missing or not answering, so GNOME Keyring's unlock dialog (gcr-prompter, which grabs the keyboard and pointer) never comes up by itself: a program's call gets the line naming `yoink store unlock`, a terminal gets the transfer password (said in one line), `init` and `adopt` keep no key. Each call is bounded (5 s); after one that failed or did not answer the process asks nothing more. Only `yoink store unlock` at a terminal asks (`key::allow_unlock_dialog`). Tested by `key::tests::gated` and `scripts/keyring-locked-test.sh` (a scratch gnome-keyring in a container). |
| No keystore here | | An SSH session, a Linux box without a Secret Service: the CLI and TUI ask for the transfer password (a terminal, or `--password-stdin`) and keep the key in memory only (`Key` is zeroised on drop). **No plaintext fallback, no key file**: tested by `with_no_keystore_a_password_per_run_session_works_and_writes_no_key_file`, which scans every file for the raw key and its hex. A program's call there exits 3. |
| The recovery copy of the key | `<vault folder>/db-key.age` + `db-key.age.recipient`, `0600` | The key sealed (age 0.11, X25519 only, no plugins) to the recipient in `$DHISHUMB_RECOVERY_PUB`, else `~/.klugutils/recovery.pub` when it exists, else `~/.config/dhishumb/recovery.pub`, whose secret half the user keeps offline (made by `pluck recovery create`). Sealed on every open when missing or stale, and by `yoink store seal`. `yoink store recover` reads the secret from the terminal (echo off) or one stdin line, proves the sealed key opens the vault, and puts it into this machine's keystore (a key there that already opens the vault is never overwritten). |
| The 1.x vault | `vault.yoink.pre-2.0.0` (and `vault.yoink.bak`), `0600`, where the 1.x vault was | Yoink 1.x's file, kept byte for byte by the migration: Argon2id (the master password) + XChaCha20-Poly1305. The same offline-guessing exposure as before 2.0; delete it once 2.0 is settled. |
| The migration | | `yoink migrate` (and the installer, `store unlock`, the TUI): the master password, asked twice at a terminal (two different answers stop before anything is decrypted or written; one line with `--password-stdin` or no terminal), decrypts `vault.yoink`; `vault.db.migrating` and `vault.key.migrating` are written; the database is reopened with the key **as the keystore gives it back** and `vault.key` with the password, and every entry and setting is compared field by field (an error names the entry and the field, never a value); only then are both renamed into place and `vault.yoink` renamed to `.pre-2.0.0`. Any failure removes what the run made. The installer backs the data folder up first and restores it on any later failure. |
| `config.toml` | the data folder, `0600` | `db_path`, `replica_of`, `[serve] devices`, `[serve] port`, each listed as a commented line with its default when unset; a 1.x `vault_path` is read to migrate that file, then dropped. No secrets. |
| A replica's copy | `vault.db` (and `vault.key`) in a replica's data folder, `replica.json` beside them | The master's two files as they are, still SQLCipher and still wrapped: the same at rest as on the master. Opened **read-only** (`SQLITE_OPEN_READ_ONLY`, journal mode DELETE, so no `-wal`/`-shm` is made); every edit is refused before the vault opens. `replica.json` holds the copy's sha256, entry count and two times; no secret. A pull downloads to `replica-download` (0600, removed on any failure), checks the length and sha256 the server announced, opens the copy with this machine's key, runs `quick_check`, and only then renames it over the old copy. |
| The server's snapshot | `serve-snapshot` in the master's data folder, `0600` | `yoink serve`'s copy of `vault.db` and its `-wal` (encrypted pages, copied as bytes: the server has no key). One at a time; replaced when the vault changes, deleted after 24 h unused, at SIGTERM / SIGINT and at the next start. |
| Logs | none | Yoink writes no log file. Errors go to stderr as one line; a value is never in one. |
| Clipboard | the system clipboard | `get --copy`, `y` in the TUI: the password, cleared after the clipboard timeout (15 s by default, **24 h at most** whatever the vault holds) if it is still there. Clipboard managers may keep history. Pluck copies through its own self-clearing secret path. The copy is held by a helper, `yoink serve-clipboard <secs>` (this binary, its own session, stderr to /dev/null; Linux since 2.1.0, macOS since 2.4.1, where `get --copy` exited before its clearing thread ran and **the copy was never cleared**): the password goes to it on a stdin pipe, never argv or the environment, and is read into memory that is zeroed when let go, each buffer it outgrows too (`clipboard::read_secret`; `tests/no_copies.rs` scans every freed heap block for it). On Linux an X11 copy dies with its owner, so the helper serves the selection until another program takes it or the timeout passes. On macOS it reads the pasteboard's change count (never its text) every 250 ms and exits untouched once anything else is copied. At the timeout it clears the clipboard only if nothing was copied since and it still holds the password, and exits; a watchdog thread ends it 5 s after the timeout on the wall clock whatever it is waiting on (a sleeping machine clears on waking). At most one runs: a newer copy, by yoink or anything else, ends the older one. Marked `x-kde-passwordManagerHint: secret` on Linux (arboard's `exclude_from_history`), `org.nspasteboard.ConcealedType` on macOS. Not ours to zero: arboard's copy of the text (Linux), the NSString and the pasteboard server's (macOS). Any program can read the clipboard while the copy is there, as with any copy. Debug builds only: `YOINK_TEST_CLIPBOARD=<file>` puts a file in its place, so no test touches the real clipboard; the macOS AppKit path is tested on a private pasteboard (`pasteboardWithUniqueName`, released after). |
| The open vault (TUI) | memory | Entries and settings while unlocked. Locked after the idle timeout (5 min by default, **24 h at most** whatever the vault holds, counted on the wall clock as well, so a sleep counts), by `l`, or on quit; a lock drops the session (the key, zeroed) and the entries, whose password, notes and card fields are zeroed on drop (2.4.1; `tests/no_copies.rs`). A password half typed on the unlock screen, where there is nothing to lock, is zeroed after the idle time. Not zeroed: the TUI's other text fields (the editor's form, the generator's current password, the password-change fields) while their screen is open; they go with the screen, at the idle lock at the latest. |
| Process-wide | | `umask 077` on the first line of `main`, so anything yoink creates without an explicit mode is the user's alone. |

## What leaves the process

Nothing is sent anywhere unless the owner sets up replicas (below). No
telemetry, no update check.

| What | Where to | When | What it carries | Asked for by |
|---|---|---|---|---|
| `ls --json`, `get --json` | stdout | a program asks | `[{id, title, username, url, category, tags, updated_at, fields}]`: no password, no notes, no card fields; `fields` is the names of the non-empty fields only (tested: no fixture secret appears anywhere in either output) | the caller (Pluck) |
| `reveal <id> --field f` | stdout, no newline | a program asks | that one value | the caller (Pluck); tested never to be in any process's argv (`ps` while it runs) or in any file |
| `gen` | stdout (and with `--save` the new login's id on stderr) | asked | a new password | the caller |
| `store status --json` | stdout | asked | paths, the keystore account, the key's state, the entry count, the recovery shape; never a key | the caller (Pluck's `recovery status`, the installer) |
| The keystore | the login keychain / the Secret Service | `init`, `adopt`, `migrate`, `store unlock`, `store recover` write; every open reads | the vault key | the user |
| Clipboard | the system pasteboard or, on Linux, the X11 CLIPBOARD selection, held by the `serve-clipboard` helper | `get --copy`, `y` in the TUI | one password, cleared after the timeout (24 h at most) | the user |
| `yoink serve` | a device listed in `[serve] devices`, over the tailnet | that device asks | `/v1/state` (a counter, sha256, size), `/v1/snapshot` (the encrypted `vault.db` and `-wal`), `/v1/vault.key` (the key wrapped with the transfer password) | the owner, by running `yoink serve` and listing the device |
| `yoink replica join / pull`, the TUI on a replica | the master named in `replica_of`, port `[serve] port` (22863) | `join`, `pull`, the TUI at start and every 5 minutes | an HTTP `GET` for one of the three routes; no secret, no key | the user |

### Replicas (`yoink serve`, `yoink replica`)

One machine (the master) keeps the vault; others hold read-only copies
it hands out. What this adds, and what it does not:

- **The server has no key.** It opens no keystore (tested with a
  keystore that records any touch), decrypts nothing and serves the
  encrypted files as bytes. A bug in it can leak only what a stolen disk
  would: the database and `vault.key`. (SQLite's backup cannot copy a
  SQLCipher database without the key, so the server copies `vault.db` and
  its `-wal` once both have been still for 150 ms and no `-journal` is
  there, and checks they did not change during the copy; the replica
  checks the result opens and passes `quick_check` before using it.)
- **Where it listens:** this machine's Tailscale IPv4 address only, from
  `tailscale ip -4`; never 0.0.0.0 or a LAN address. With no Tailscale
  address it says so in one line and exits 0.
- **Whom it serves:** each caller's address is looked up with `tailscale
  whois`, and only a device whose control-given machine name (or
  `100.x` address) is in `[serve] devices` gets an answer; an empty list
  (the default) serves nobody. The name a device reports about itself
  (`Hostinfo.Hostname`) is never trusted. `config.toml` is read on every
  request, so a device taken off the list is refused at its next pull.
  Tailscale is reached only through its CLI, each call killed after 3 s.
- **A transferred `vault.key` gives an attacker on an allowed device an
  offline guess at the transfer password.** Anyone who controls a listed
  device (or the master's disk) can fetch `vault.key` and try passwords
  against it at their own pace, with no rate limit and no record of it on
  the master; Argon2id at 64 MiB per guess slows that, it does not stop
  it. The transfer password is what protects every copy: make it long
  (a passphrase of several words), and list only devices you control.
- **A replica holds the key.** It keeps the master's key in its own
  keystore, as an adopted copy does. Taking a device off the list stops
  its pulls, but it keeps its last copy and the key. For a lost device:
  change the passwords that matter, and run `yoink rekey` on the master
  (a new database key; `vault.key` is re-wrapped with the same transfer
  password). An old copy still opens with the old key, so what it already
  holds stays exposed, but nothing written on the master after the rekey
  opens with that key, and every replica must `yoink replica join` again. A replica pulling
  after a rekey says so and keeps its old copy.
- **Bounded:** at most 4 connections at once (more get 503), a request
  head of 8 KiB read within 5 s, each write within 10 s and an answer
  within 120 s, three fixed `GET` routes and nothing else; one snapshot
  file, deleted after 24 h unused. A pull is bounded too: 2 s to resolve,
  connect and for each read, 60 s in all, 256 MiB at most; one pull at a
  time per data folder.
- **Joining over a vault of its own** (a trial vault) is refused unless
  `--replace` is given. Then `vault.db`, `vault.key` and the recovery
  files are moved into `before-replica-<time>/` in the data folder (never
  deleted), and the keystore item is overwritten with the master's key:
  the old vault opens again with its own transfer password (`yoink adopt
  before-replica-<time>/vault.db`). A vault with no `vault.key` is never
  replaced.

### Not in argv

A secret never goes on a command line yoink builds or reads: passwords and
the recovery secret come from the terminal or stdin; `reveal` writes its
value to stdout only.

## Dependencies

`scripts/audit.sh` runs `cargo audit --deny warnings` (a release gate
since 2.0.0). On 2026-11-23, after `cargo update` of url, tokio, rustix,
anyhow, event-listener, clipboard-win, async-executor and enumset, what is
kept is in `.cargo/audit.toml`, each with its reason:

- **In yoink-desktop's tree:** basic-toml and proc-macro-error2
  (unmaintained; only in age 0.11's compile-time i18n proc macro), paste
  (unmaintained proc macro under ratatui 0.29), bincode 1.3 (unmaintained;
  reads the oldest 1.x vault layouts, only in `yoink migrate`), chrono
  (unmaintained, informational; the 1.x format serialises its DateTime),
  lru 0.12 (unsound `pop` / `IterMut`; ratatui 0.29's layout cache, which
  only gets and puts, goes with ratatui 0.30). Two of these (basic-toml,
  proc-macro-error2) are new in 2.0.0, with age; the rest were already in
  1.2.0's lock, which had no audit gate.
- **yoink-mobile only** (dioxus 0.6, gtk, wayland, zbus; never in the
  `yoink` binary, out of the gates): quick-xml 0.39, webbrowser 0.8,
  glib 0.18, rand 0.7, fxhash, instant, proc-macro-error, zbus_names,
  zvariant, zvariant_derive.

age is 0.11 (as Ermine, Kludge, Ply), not 0.12, which keeps crypto-bigint
0.5 (RUSTSEC-2026-0387) out of the lock.

## Tests that guard this

- `crates/yoink-core`: the key (hex, wrap / unwrap, a wrong password, a
  changed byte), the account rule (never `db-key` for a scratch folder or
  with `YOINK_DIR` / `KLUG_HOME`), the store (round trip, wrong key, no
  plaintext on disk, `0600`), recovery (seal, status, unseal, recover),
  the migration of a fixture vault made by 1.2.0's own code (every field;
  a wrong password, a failure after `vault.db`, a second run, no keystore,
  a refusing keystore).
- `crates/yoink-desktop/tests/cli.rs`: the CLI contract (golden JSON, the
  four exit codes), adopt, password change, recovery, no keystore, the
  migration and the modes, `reveal` never in argv or a file. Every run
  clears the environment and uses a scratch HOME under /tmp and a debug
  test keystore (`YOINK_TEST_KEY`, `YOINK_TEST_KEYSTORE`, honoured for
  scratch accounts in debug builds only): no test touches the login
  keychain.
- `crates/yoink-desktop/tests/replica.rs` and the `replica`, `serve`
  unit tests: a master and a replica in two scratch HOMEs on 127.0.0.1,
  Tailscale stood in for by the debug-only `YOINK_TEST_TAILNET`: a listed
  device joins and pulls, an unlisted one and an empty list get 403, only
  the three routes answer, the server binds only its address and never
  touches the keystore (`YOINK_TEST_KEYSTORE=tripwire:<file>`), its
  snapshot is 0600 and gone at SIGTERM, every edit on a replica is
  refused with no byte of `vault.db` changed, a cut-off, hung, altered
  or re-keyed pull keeps the old copy, and a snapshot taken during writes
  is never torn.
- `scripts/migrate-test.sh`: the installer in scratch HOMEs, from a real
  1.2.0 and its vault, with a failure injected at every step.
- `scripts/old-folder-test.sh`: a never-moved `~/.yoink` stops every
  install mode, changing nothing (moving it ended with klugutils tag
  `last-migrate`).
