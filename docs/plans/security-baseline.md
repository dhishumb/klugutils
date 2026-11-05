# Security baseline for kludge (7.0)

## Goal

Meet the cross-product security baseline that Pluck coordinates
(`~/source/rust/clippro/pluck/docs/plans/security-baseline.md`, pluck
c67ca91), so that a work machine's scanners find nothing to flag in
kludge and nothing leaves kludge that the user did not mean to send. It
has four parts:

1. `cargo audit` reports 0 vulnerabilities and is a release gate.
2. `~/.kludge/kludge.db` is SQLCipher 4, keyed from the macOS Keychain.
3. Files are 0700 / 0600, and the socket checks the peer's uid.
4. `docs/security.md` lists every way data leaves kludge.

## Design

### W1 - dependencies (ships first, as 6.15.1)

- `cargo update` within semver. 15 vulnerabilities before the update, in
  rustls, rustls-webpki, webpki-roots, quinn-proto, h2, crossbeam-epoch
  and quick-xml. Every one except quick-xml has a semver-compatible fix.
- quick-xml 0.39 comes in through `syntect -> plist`. If a newer `plist`
  in range moves to quick-xml 0.41 or later, take it. Otherwise leave it
  ignored with a reason: plist only parses syntect's bundled
  theme / syntax dumps and the user's own `.tmTheme` files, never network
  input.
- `audit.toml` (`[advisories] ignore`) keeps every remaining warning,
  each with a one-line reason. The same reasons go in `docs/security.md`.
  A warning that a small bump fixes gets the bump instead.
- `scripts/audit.sh` runs `cargo audit --deny warnings`. The exit code
  is the gate.

### W2 - the encrypted store (part of 7.0.0)

The store's format changes, older builds cannot read it, and a migration
runs on first start. That makes this a major release.

- **SQLCipher.** `rusqlite` builds with `bundled-sqlcipher` on macOS,
  using CommonCrypto. Verify that no OpenSSL is linked:
  `otool -L target/release/kludge` must show the Security framework and
  no libcrypto. Other targets use `bundled-sqlcipher-vendored-openssl`;
  this is the ubuntu CI. Those targets have no Keychain, so their builds
  refuse to open a store. vendor/sqlite-vec compiles against the
  `sqlite3.h` that libsqlite3-sys exports (`DEP_SQLITE3_INCLUDE`), not
  the copy vendored beside it. Delete that copy if nothing else needs it.
- **Opening.** The first statement on every connection is
  `PRAGMA key = "x'<64 hex>'"`; the writer, every reader and
  `open_read_only` all do this. Then `PRAGMA cipher_memory_security`,
  ON only if the bench shows the cost is under about 10%; otherwise OFF,
  with the reason written down. WAL stays on.
  `SqliteStore::open` / `open_read_only` / `open_at` take a `&DbKey`, or
  resolve one through a key provider. Either way:
  - no test ever reaches the Keychain;
  - a release binary can never open a store without the real key.

  `DbKey` is 32 bytes. Its `Debug` prints `DbKey(****)`, and it is zeroed
  on drop. `open_in_memory` needs no key.
- **The key.** Kept as a Keychain generic password with service
  `dev.dhishumb.kludge`.
  - The account is `db-key` for the default data dir (`~/.kludge`) only.
    Any other data dir uses `db-key-<first 12 hex of sha256(canonical
    data dir)>`; that covers `KLUDGE_DB_PATH`, a scratch HOME and isolated
    daemons. This is Pluck's guard: a scratch run can never read,
    overwrite or delete the real item.
  - Access is `WhenUnlockedThisDeviceOnly` where the API allows it. That
    access class needs the data-protection keychain, which needs an
    entitlement that self-signed binaries cannot have. If so, use the
    login keychain, which is never iCloud-synced, and record that
    deviation in `docs/security.md`.
  - Use the `security-framework` crate, already in Cargo.lock at 3.7.
    Flag it in the report as a new direct dependency of kludge-storage
    (or kludge-core).
  - Created once with 32 bytes from `getrandom` / `SecRandomCopyBytes`.
  - Release builds: the Keychain only.
  - Debug builds: the Keychain, or `KLUDGE_TEST_DB_KEY=<64 hex>` when set.
    Tests and isolated daemons set it. A release build ignores it.
  - `cfg(test)` code paths use a fixed test key and never call the
    Keychain.
  - No Keychain (Linux, SSH, a locked keychain, a denied prompt): print
    one line and exit 1. The line is
    `kludge: the store key is in the macOS Keychain, which is unavailable here (<why>); the store stays closed`.
    Never fall back to plaintext or to a key file.
- **Migration** (`kludge-storage` `encrypt_migration.rs`, run by every
  opener before it opens):
  1. Detect a plaintext file by its 16-byte header `SQLite format 3\0`.
  2. Take an exclusive `flock` on `kludge.db.lock`. If a server of an
     older version answers the socket, refuse with
     `stop the running server first: kludge server restart`.
  3. On the plaintext file, run `PRAGMA wal_checkpoint(TRUNCATE)`.
  4. Get the key, creating it if needed: write it to the Keychain, then
     read it back. If the write or read-back fails, the plaintext stays
     and there is no migration.
  5. `ATTACH 'kludge.db.enc-tmp' AS enc KEY "x'..'"`,
     `SELECT sqlcipher_export('enc')`, copy `user_version`, `DETACH`.
  6. Open the temp file fresh with the read-back key. Check
     `PRAGMA integrity_check` = ok and `cipher_integrity_check` is empty.
     Check that the row counts of every table, shadow tables included,
     equal the plaintext's. Check that one vec0 KNN query and one FTS5
     query answer.
  7. fsync, then `rename` it over `kludge.db`.
  8. Delete `kludge.db-wal` / `-shm` from the plaintext file, and every
     `lance.bak-*` directory beside it (the plaintext 3.x backups that
     nothing reads since 6.1).
  9. Log one line with counts only: `store encrypted: N tables, M rows`.

  A crash at any step leaves the plaintext file and retries on the next
  start; a leftover `enc-tmp` is deleted first. Running it again on an
  encrypted file does nothing. The read-only CLI openers (`db rows`,
  `__complete`, `ask`, `kg search`...) migrate too. This is a one-time
  conversion, and the alternative would be refusing every Pluck call
  until the server restarts.
- **Other plaintext copies.** `VACUUM` / `kludge db compact` and anything
  that copies the database must produce an encrypted file. Grep for
  `VACUUM INTO`, `backup` and `copy` of the db. `~/.kludge/imported/*.toml`
  (legacy configs, already in the db) is left alone. It is tightened to
  0600 and listed in `docs/security.md`.
- **Signing.** Port `scripts/codesign-lib.sh` from Pluck: identity
  `kludge-codesign`, knobs `KLUDGE_SKIP_CODESIGN` /
  `KLUDGE_CODESIGN_CERT`, ASCII-only output. `scripts/install.sh` signs
  the installed binary (`kl` is a symlink to it) and prints a warning
  when signing is skipped. Without a stable signature, the Keychain
  prompts after every rebuild.
- **Modes.** `umask(0o077)` is the first line of `main`. On start, the
  server and every CLI opener make `~/.kludge` and its subdirectories
  0700 and the files kludge owns there 0600: the db and its wal / shm,
  `server.log`, `server.json`, `run/`, `models/`, `slm/`, `imported/`.
- **Peer uid.** On every accepted socket connection, `getpeereid` (macOS)
  or `SO_PEERCRED` (Linux) must equal `geteuid()`. Anything else is
  closed, and one line is logged with the uid only.
- **Visible.** `kludge db list` gets a line
  `store: encrypted (SQLCipher <ver>, key: Keychain dev.dhishumb.kludge/<account>)`.
  There is no `--json` change and no protocol change, so Pluck sees the
  same JSON.

### W3 - egress inventory, logs, history (part of 7.0.0)

- `docs/security.md`, with one table:
  `what | where to | when | what it carries | user asked?`. It covers:
  - chat agents: ollama / aalpaca endpoints, ACP agents spawned as
    processes, Copilot, azure-oauth, the in-process local model. For each
    one it names exactly which text is sent: the turn, attachments, RAG
    context, help excerpts, commit / PR diffs, `kludge ask`'s packed
    context.
  - embeddings: bundled in-process, or ollama / openai-compat.
  - the HTTP tab: user-directed requests, OAuth token endpoints, proxy
    and TLS behaviour (rustls, certificate checks, any
    `danger_accept_invalid_certs`).
  - the Cloud tab: AWS endpoints, Valkey, Vault.
  - `fetch-models` (GitHub releases).
  - the update check: `[ui] update_check`, `git ls-remote` of the install
    checkout's own remote. It stays on by default, as a listed exception:
    it is the owner's feature and contacts only their own git remote.
  - spawned processes and what they get (argv / env / stdin): git, gh,
    LSP, DAP, `$SHELL` / pty, hurl, login commands, `open`, `$EDITOR`.
  - clipboard writes.
  - the Unix socket.
  - files written outside `~/.kludge`: the notes vault, exports, `-o`
    files.
- Fix anything surprising, especially TLS checks turned off by default,
  a secret in argv, or a secret in a log line or a `Debug`. Sweep every
  `dlog!` / `log`, every `{:?}` of a type that may hold a token / header /
  password / body, and every panic message. Secret-holding types get a
  redacting `Debug`. A child's env should be what it needs; where the
  whole parent env flows to a child that does not need it, record it,
  and trim it if that is cheap.
- **Git history secret scan.** gitleaks is not installed, so write a
  pattern scan over `git log -p --all`: AWS `AKIA...`, private-key
  headers, `ghp_` / `gho_` / `github_pat_`, `sk-`, `xox[bp]-`, JWTs, and
  `password|secret|token\s*[:=]\s*\S{8,}`. Report commit, path and kind,
  never the matched value. Confirm `.gitignore` covers `target/`,
  `dist/`, `*.db`, `.env*`.

## Files

- **W1:** `Cargo.lock`, `audit.toml` (new), `scripts/audit.sh` (new),
  the version, the CHANGELOG.
- **W2:**
  - `crates/kludge-storage/{Cargo.toml, src/sqlite_store.rs, src/opening.rs, src/key.rs (new), src/encrypt_migration.rs (new), CLAUDE.md}`
  - `vendor/sqlite-vec/build.rs`
  - `crates/kludge-core/src/{main.rs, server/mod.rs, paths.rs, db_cmd.rs}` and every `SqliteStore::open*` caller (46 files)
  - `scripts/{install.sh, codesign-lib.sh (new)}`
  - the root `CLAUDE.md` (tech stack row, a rule), the CHANGELOG
- **W3:** `docs/security.md` (new), redaction fixes where found,
  `scripts/secret-scan.sh` (new).

## Tests that must pass

- The full gate (`scratchpad/gate-any.sh`): workspace tests,
  `kludge-core` build, the slim check, dev + release all-targets
  builds, 0 warnings.
- `scripts/audit.sh` exits 0.
- New kludge-storage tests:
  - a store opened with key A cannot be opened with key B or with no key
    (`file is not a database`);
  - the file's first 16 bytes are not `SQLite format 3\0`;
  - migration of a plaintext fixture with KV rows, a vec0 table and FTS
    rows gives equal counts, a working KNN and a working FTS match, and
    no plaintext / wal / shm / `lance.bak-*` left;
  - a migration interrupted before the rename leaves the plaintext
    readable and retries cleanly;
  - migration with a failing key provider leaves the plaintext untouched;
  - `DbKey`'s `Debug` never shows the bytes.
- The Keychain account is `db-key` for the default dir and
  `db-key-<12 hex>` for any other dir. This is a pure-function test.
- Peer uid: a pure function decides accept / reject; it is tested
  directly.
- No test or gate run touches the real Keychain item.
  `security find-generic-password -s dev.dhishumb.kludge` (metadata only,
  never `-w` / `-g`) shows the same items before and after the gate.

## Measurement

- A store bench (`#[ignore]`) runs in one binary, since SQLCipher with no
  key is plain SQLite:
  - open
  - 5,000 KV writes
  - 10,000 384-dim vectors inserted and 100 KNN queries
  - 100 FTS queries

  It compares plaintext, encrypted, and encrypted with
  `cipher_memory_security` ON. Report each, median of 3. The bar is
  encrypted at most 25% slower on KNN and FTS. Run it while aalpaca /
  ollama are idle; check `ps` for GPU / CPU-heavy processes first.
- A scratch end-to-end proof:
  1. Use a scratch HOME with a fake 6.15.0 plaintext store (fake notes,
     HTTP history, profiles).
  2. Start the signed release build of this branch as an isolated daemon
     (`HOME`, `XDG_RUNTIME_DIR`, `KLUDGE_DB_PATH` under the scratch dir)
     with the real Keychain path. Its account is `db-key-<hash>`, never
     `db-key`.
  3. Show the migration log line, `head -c 16` of the file, and
     `kludge db rows` / `notes ls` / `kg search` answering.
  4. Show `ls -la` modes of the scratch `~/.kludge`.
  5. Then delete the scratch Keychain item with a drop guard and list
     what was created and removed.

## Builder brief

Three agents, each in its own worktree. None of them commits. The session
merges W1 first, then W2 and W3 together as 7.0.0.

Standing rules for all three:
- Never read, print, migrate or delete the user's `~/.kludge`.
- Never touch the Keychain item `dev.dhishumb.kludge` / `db-key`.
- Never stop or restart the user's kludge server.
- Tests never open windows, never wait on the clock, and never reach the
  network or the Keychain.
- Zero warnings in the crates you touch.
- No `git stash`, `checkout --`, `restore` or `reset --hard`, and no
  `cargo fmt --all`.
- Run `cargo clean` in your worktree at the end.

Report back:
- what changed (by file);
- test counts;
- numbers for every measurement;
- every dependency added;
- every deviation from this plan, and why.

## Addendum A - move to a new Mac (7.0.0, folded into W2)

Pluck's spec is section 2b of its baseline. The contract is recorded in
pluck `docs/plans/pluck-move-mac.md` (8d59255).

- **`kludge db export <file> [--json]`**
  - Writes SQLCipher in passphrase mode with the default KDF. The ATTACH
    key is a bound parameter.
  - The file is 0600, written as a temp file and renamed into place.
  - Before success it is verified: reopened with the passphrase, then
    integrity_check and counts.
  - An existing `<file>` is refused.
  - Works while a server runs.
- **`kludge db import <file> [--replace] [--json]`**
  - Refused while a server runs.
  - A wrong passphrase leaves the store untouched.
  - A store that holds user data is refused unless `--replace`, which
    keeps the current store as `kludge.db.before-import-<stamp>`, still
    encrypted.
  - The import is re-encrypted under this Mac's key.
  - A fresh store counts as empty.
- **Passphrase.** Prompted on /dev/tty with echo off (twice for export)
  when stdin is a terminal; otherwise one line from stdin. At least 12
  characters, or exit 2. Never argv or env.
- **Exit codes.** 0 ok, 1 failure, 2 usage. The error strings are pub
  consts with verbatim tests.
- **Key invariant.** A new key is minted only for a missing or plaintext
  store. An encrypted store with no key, or with a key that does not open
  it, fails with a `kludge db recover` / `db import` hint and never
  overwrites the item.

## Addendum B - recovery key (7.1.0)

Pluck's spec is section 2c of its baseline (9a440cd). The contract as
sent to Pluck:

- **Sealing.** Kludge seals the 32-byte key with the `age` crate (a new
  dependency, flagged) to the recipient in `$DHISHUMB_RECOVERY_PUB`, or
  else in `~/.config/dhishumb/recovery.pub`.
  - Output: `<data dir>/db-key.age` and `db-key.age.recipient`, both
    0600.
  - Resealed on every store open when the blob is missing or was sealed
    to another recipient. Log line: `recovery: key sealed to <recipient>`.
- **`kludge db seal [--check] [--json]`** - `{"recovery":
  "sealed"|"stale"|"none", "recipient", "sealed_to", "blob"}`. The same
  line appears in `db list`.
- **`kludge db recover [--json]`**
  - Refused while a server runs.
  - Reads the age secret from /dev/tty with echo off, or as one line on
    stdin.
  - Decrypts, proves the key opens the store, then writes it into the
    Keychain under the account rule. It replaces an item only when that
    item's key does not open the store.
  - JSON: `{"account", "changed"}`.
  - Errors: no sealed key, a wrong secret, a sealed key that does not
    open this store (all exit 1), and a malformed secret (exit 2).
- **Tests and proof.** A scratch age pair, sealing, recovery into a
  second scratch dir, a wrong secret refused. Fake key providers come
  first; the real Keychain only with the owner's OK.

## Addendum C - log retention (7.1.0)

The owner's rule for every product (pluck baseline ebb26a7; Tatami 1.3.3
shipped it first, so match it):

- **Which logs.** Every log kludge writes:
  - `~/.kludge/server.log`
  - `dap.log` (kludge-lsp `server.rs`, with its `/tmp/kludge-dap.log`
    fallback)
  - `draft.log`, plus its rotated `draft.log.1`
  - any other log a grep for `.log` finds (per-job logs, a launchd
    stdout / stderr file if one exists)
- **Retention.**
  - Lines older than one hour are dropped.
  - Error and panic lines are kept for 24 hours.
  - The trim runs from the front, in place: rewrite to a temp file,
    then copy back over the same inode or truncate-and-write. That way a
    process holding an append handle, launchd included, leaves no gap and
    no stray file.
  - It runs on start and every 5 minutes, on the server's background
    ticker, never on the render loop.
- **Timestamps.** Every line needs a leading timestamp the trimmer can
  parse. Lines with no timestamp belong to the stamped line before them,
  so a continuation such as a panic backtrace goes with its line.
- **Format.**
  - Plain text, with ANSI color only when writing to a terminal.
  - Rotated or old log files (`*.log.1`, `*.log.old`) are deleted, and
    `draft.log`'s rotation is replaced by the trim.
- **Tests.**
  - The trimmer is a pure function over (text, now), tested for the
    1-hour cutoff, the 24-hour cutoff for errors, continuation lines,
    and an empty or garbled file.
  - An in-place trim test checks that an open append handle still
    appends after the trim.
- **Panic hook** (Tatami 1.3.4). Rust's default panic message carries no
  timestamp, so the trim would drop it as too old. Before the default
  hook runs, the server installs a hook that writes a stamped
  `ERROR panic: <message> at <location>` line. Its `catch_unwind` around
  sessions stays as it is. Trimming works by record: one stamped line
  plus the unstamped lines after it. A record is kept for 24 hours only
  when its level field is ERROR or its text contains `panicked at `. An
  INFO line that merely mentions "ERROR" in its message is kept for one
  hour, and a test pins that.

## Addendum D - search text on stdin (7.1.0)

Pluck asked for this because argv is visible to any process through
`ps`, and a search query can be the secret being looked for.

- **Which verbs.** `kludge notes search`, `kludge kg search` and
  `kludge kg symbol` take `-` as the query, the same way `ask` does.
  `kl http history [query]` and `kludge kg show` get the same form, since
  they take search text too.
- **Reading stdin.** `-` reads all of stdin, drops one trailing newline,
  and trims the result. An empty result exits 2 ("the query is empty").
  `-` must stand alone, or it exits 2, exactly as `ask`'s rule does.
- **Terminal stdin.** If stdin is a terminal, the verb exits 2 with
  `kludge: - reads the query from stdin, which is a terminal`; it does
  not wait on a tty. `ask` gets the same refusal if it lacks one.
- **Everything else is unchanged.** Output, `--json` and exit codes
  stay the same. Completions offer `-`. The CLAUDE.md rows name it.
- **Shared code.** One shared parser for every verb, in `cli_out` or
  beside it, with tests: stdin read, `-` not alone, terminal refused,
  and empty input.

## Addendum E - the Keychain partition by cdhash (7.1.0)

The finding comes from Ply 3.0.x, relayed by Pluck. A self-signed binary
has no team ID, so macOS keys its item's partition list by cdhash. That
makes every rebuild a new app to the Keychain:

- a read with UI disabled gets `errSecAuthFailed`;
- a read with UI allowed prompts once, and "Always Allow" then asks for
  the login password.

The fix has five parts:

- **`kludge db unlock [--json]`.** A foreground open with the UI allowed.
  It migrates a plaintext store, then proves the key works.
- **No prompts in the background.** The server, and any CLI opener whose
  stdin and stderr are both non-terminals, read with the UI disabled and
  a bound of about 5 s. When that fails, the store stays closed and the
  opener exits 1 with: `kludge: this build cannot read the store key
  without a prompt (account <account>); run in a terminal: kludge db
  unlock`. No key is minted.
- **Key handoff.** `kludge`, `kludge server start` and `kludge server
  restart` resolve the key in the foreground, then hand it to the daemon
  over `--key-fd N`: a pipe whose read end alone crosses to the child,
  never argv or env.
- **install.sh.** After signing and before the server restart, it prints
  one line about the prompt, then runs `kludge db unlock` in the
  foreground.
- **`scripts/upgrade-proof.sh`.** Build A creates a scratch item. Build
  B, with a different cdhash, fails headless. `B db unlock` prompts once
  (the owner answers it), and after that B headless succeeds.

## Addendum F - safe upgrade (7.1.0)

From Pluck's baseline section 2: Ply 3.0.1's upgrade locked a live
session.

- **New commands.**
  - `kludge db backup --tag <t> [--keep 2]` writes an encrypted
    `kludge.db.pre-<t>` (0600) and keeps the newest two.
  - `kludge db unlock --dry-run` migrates a copy under a throwaway key,
    with no Keychain access, and prints the plan.
  - `kludge db unlock --no-migrate` makes the one Keychain prompt in the
    foreground while the old server still runs.
- **The install order** (`install.sh --upgrade`, when a store exists):
  1. Stage and sign the new build.
  2. Dry-run the migration.
  3. Unlock: on Deny the install aborts and the old server keeps
     running.
  4. Back up the store.
  5. List the sessions, say what survives a restart, and ask before
     restarting.
  6. Install, then restart; the key goes to the new server over
     `--key-fd`.
  7. Post-check that `store: encrypted` shows and the server answers.
     - If the store is still plaintext, put the old binary back.
     - If it is already encrypted, a 6.x binary cannot read it, so
       report instead of rolling back.
- **Documentation.** What survives a server restart is written down in
  `docs/security.md` and in the installer's prompt.
- **The first upgrade can roll back** (Pluck's point: this is the
  upgrade most likely to fail).
  - **Install order.** When the store is plaintext, the install runs:
    1. stage and sign the new build;
    2. dry run;
    3. unlock;
    4. backup;
    5. the sessions prompt;
    6. stop the old server;
    7. `db unlock --keep-rollback`, which keeps the checkpointed
       plaintext as `kludge.db.rollback-6x` (0600) and leaves the
       `lance.bak-*` dirs;
    8. install the new binary;
    9. start the server, with the `--key-fd` handoff;
    10. post-check;
    11. `db unlock --drop-rollback`.
  - **On a failure in steps 7-10:**
    - the encrypted store becomes `kludge.db.failed-<version>`;
    - the rollback copy goes back to `kludge.db`;
    - the old binary is restored and the old server started;
    - the reason is printed.
  - **A leftover rollback copy is never deleted silently.** `db list`
    and the log name it.
  - **The sessions prompt defaults to No.** It names the unsaved buffers
    that would be lost.
