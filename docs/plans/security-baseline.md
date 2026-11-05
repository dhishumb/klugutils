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
