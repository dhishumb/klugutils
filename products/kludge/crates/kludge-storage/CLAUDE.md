# kludge-storage — KV + vector + full-text traits, one SQLite file

All persistence flows through three traits:

- **`KvStore`** — byte-level KV API with a `tables()` discovery
  method. Tables are namespaced (`http/collections`,
  `chat/transcripts`, `editor/workspaces`, `editor/breakpoints`,
  `coder/index/meta`). `text_search()` hands out the backend's
  `TextSearch` when it keeps one (`None` for test fakes: callers fall
  back to a substring match). Since 5.0 (the code index): `iter_prefix`
  (every row whose key starts with a prefix, in key order: one range
  query in `SqliteStore`), `put_many` / `delete_many` (one transaction
  for a batch); the trait's defaults loop over `iter` / `put` /
  `delete_row`, so a fake store needs nothing new.
- **`VectorStore`** — `ensure_vector_table(name, dim)` + `upsert` /
  `delete` / `search(embedding, k)` / `list` / `count` / `clear`. A row
  is `(id, embedding: Vec<f32>, payload: JSON)`; `SearchHit::distance`
  is the cosine distance (`1 - cos`).
- **`TextSearch`** — `search(table, query, limit) -> Vec<TextHit { id,
  rank, snippet }>` (BM25, best first; every word of the query must
  match, each also as a prefix; matched words in `[ ]`), `search_any`
  (5.0: a row matching *any* word is a hit, BM25-ranked - the code
  index's full-text list; defaults to `search`), plus `index` /
  `unindex` / `text_tables`. `table` names the *indexed* table.

The backend is **`SqliteStore`** (`sqlite_store.rs`): one file,
`~/.kludge/kludge.db` (`$KLUDGE_DB_PATH` overrides; tests use a temp
file), `rusqlite` with the bundled **SQLCipher 4** amalgamation (7.0;
see "Encryption" below), `sqlite-vec` (vendored under
`vendor/sqlite-vec`: the crates.io 0.1.10-alpha.4 package misses two of
its C files; built with DiskANN / rescore off, against libsqlite3-sys's
SQLCipher `sqlite3.h` - `DEP_SQLITE3_INCLUDE` - not a copy of its own)
and FTS5. Created `0600` (an older looser file is tightened on open):
it holds profile secrets and stored cloud credentials. Nothing else is a backend: the 3.x
LanceDB migrator and the pre-v2 `SledStore` went after 6.0.1, and
`lib.rs`'s `guard_tests::no_legacy_store_crates` fails when a `lance*` /
`arrow*` package or `sled` reappears in `Cargo.lock`.

## Opening: `kludge_storage::open()`

Every path that opens the store goes through `open()` (the default
path) / `open_at(db)` (`opening.rs`): the server and standalone
(`server::startup_services`), and every CLI command
(`config_cmd::open_db`). It returns an `OpenedStore { kv, vec, sqlite,
db }` (`describe()` is `kludge server status`'s `store:` line). Before
opening, kludge-core refuses a home that holds only a store this build
cannot read - a live `lance/` or a sled `db/` beside a missing
`kludge.db` - so no empty database is created over it
(`legacy_store::legacy_store_notice`; it names v6.0.1, the last release
that converts both).

The one exception is `SqliteStore::open_read_only(path)`: an
existing file only (a missing one is an error, never created), one
`query_only` connection, no schema work, no schema migration - every
write fails. Shell completion (`kludge __complete`, kludge-core
`completions.rs`) reads through it. It still runs the one-time
encryption of a plaintext file (below): a conversion, not a write to the
data. Test: `sqlite_store::tests::a_read_only_open_reads_and_refuses_writes`.

## Encryption (7.0): `key.rs`, `encrypt_migration.rs`, `transfer.rs`

**The engine.** rusqlite 0.41 `bundled-sqlcipher` on macOS (7.3.1:
libsqlite3-sys 0.39.1, whose `sqlcipher-src` =419.0.6 is SQLCipher
4.19.0 over SQLite 3.53.4 - the SQLite of RUSTSEC-2026-0459, see
`docs/security.md`; 4.6.1 before), built against
CommonCrypto (`-DSQLCIPHER_CRYPTO_CC`, the Security framework; `otool
-L` shows no libcrypto - never set `OPENSSL_DIR` when building, or
libsqlite3-sys links that instead); `bundled-sqlcipher-vendored-openssl`
on other targets (the ubuntu CI; `openssl-src` in Cargo.lock). Every
connection's first statement is `PRAGMA key = "x'<64 hex>'"` (a raw key,
no KDF; `encrypt_migration::apply_key`): the writer, the readers,
`open_read_only`, every check. `open_in_memory` takes none. SQLCipher 4
defaults (AES-256-CBC, HMAC-SHA512 per 4 KiB page); WAL frames are
encrypted too. `cipher_memory_security` stays OFF
(`CIPHER_MEMORY_SECURITY`: measured +94% on KNN, +127% on open; in
SQLCipher 4.6 it was process-wide and could only be switched on; never
sent, so 4.19 changes nothing).
`SqliteStore::cipher_version()` / `encryption_line()` (`kludge db
list`'s `store: encrypted (SQLCipher 4.19.0 community, key: Keychain
dev.dhishumb.kludge/<account>)`).

**The key** (`key.rs`): `DbKey` (32 bytes; `Debug` `DbKey(****)`,
zeroed on drop; `hex()` / `raw_literal()` hand out a zeroed-on-drop
`Secret`). A `KeyProvider` (`get(account)`, `set(account, key)`,
`describe`, `is_test_key`) holds one key per Keychain account:
`account_for(db)` (8.8.0: klugutils' `klug_paths::key_account`, one copy
of the rule for every product) is `db-key` for the real home's data dir
only - `~/.kludge` or `~/.klugutils/data/kludge` (`real_home()`:
`getpwuid_r`, never `$HOME`, so a scratch `HOME=/tmp/x` is not the
default), and never while `$KLUDGE_DB_PATH` or `$KLUG_HOME` is set - else
`db-key-<first 12 hex of sha256(canonical data dir)>`
(`keychain_account`, the same hash as before 8.8.0; `account_for_in`
takes an injected environment for tests). `mint(provider, account)` (`mint_reporting` also says whether it minted, so no caller reads twice to find out): the item if there is one,
else 32 random bytes (`SecRandomCopyBytes`; `/dev/urandom` elsewhere)
`set`, read back and compared. Providers: `Keychain` (macOS, service
`dev.dhishumb.kludge`, the item 64 hex digits; first the
data-protection keychain as `WhenUnlockedThisDeviceOnly`, not synced -
which needs the `keychain-access-groups` entitlement a self-signed
binary cannot carry, so on `errSecMissingEntitlement` (-34018) the login
keychain, never iCloud-synced, its ACL trusting the creating binary's
`kludge-codesign` signature; reads look in the same two places; inside
a cargo test binary - `is_cargo_test_exe`: an exe under
`target/*/deps/`, or since Rust 1.100's build-dir layout under
`target/*/build/<pkg>/<hash>/out/` - every call is
refused before any Security call), `FixedKey` (the test key,
`TEST_DB_KEY_HEX`, or `KLUDGE_TEST_DB_KEY`'s), `Unavailable(why)`, and
(8.10.0, Linux) `SecretService`: `keyring` 3 over D-Bus
(`sync-secret-service`, no crypto feature - the plain session, as Ply
and Yoink), service `dev.dhishumb.kludge`, the same account, the value
64 hex digits in the default collection; every call through the
process's `secret_gate::Gate` (`secret_gate.rs`): the default
collection's `Locked` property is read first over D-Bus (`dbus` 0.9,
already linked by keyring; never prompts; `probe` -> `classify` ->
`State::{Unlocked, Locked, NoKeyring, NoService, NoAnswer}`), a locked
or missing keyring is refused with no request (`KEYRING_LOCKED_WHY` /
`NO_KEYRING_WHY` / `NO_ANSWER_WHY`, `blocked_reason`) - only `kludge db
unlock` at a terminal (`set_unlock_prompt`) may ask one, since gnome-keyring's
unlock dialog grabs the whole keyboard and pointer - and after one
request that failed or ran out the gate refuses every later one with
that request's reason (one dialog, one parked thread at most per
process). The request runs on a
`kludge-keyring` thread bounded by `HEADLESS_BOUND` (prompts off: no
answer is `NEEDS_PROMPT`) or `INTERACTIVE_BOUND`
(120 s, a terminal caller may answer the unlock prompt); refused inside
a test binary like the Keychain; `keyring`'s D-Bus text goes through
`secret_service_reason` (pure, tested everywhere): nothing answering
(no bus, no `org.freedesktop.secrets`) is `NO_SECRET_SERVICE_WHY`,
whose line is `NO_SECRET_SERVICE`. The
process's provider (`key::provider()`): what `install_provider`
installed - kludge-core's `main` installs `platform_provider()` (debug:
`KLUDGE_TEST_DB_KEY` first; macOS: the Keychain; Linux: the Secret
Service; else `Unavailable("no Keychain on this platform")`) - else, in
a process that installed none
(every test binary), the fixed test key in debug builds and a refusal
in release builds. `install_older_server_check` / `install_fatal` are
the binary's hooks (the older server's version; print a pinned line and
exit 1).

**Pinned lines** (pub consts, tested verbatim; Pluck matches them; on
Linux `KEYCHAIN_UNAVAILABLE`, `KEY_MISSING` and `KEY_WRONG` name the
Secret Service and `this machine's Secret Service` - `KEY_STORE_HERE`,
which `db recover`'s lines use too - and `NO_SECRET_SERVICE` is `kludge:
no Secret Service (start gnome-keyring); the store stays closed`):
`KEYCHAIN_UNAVAILABLE` (`kludge: the store key is in the macOS
Keychain, which is unavailable here (<why>); the store stays closed`,
`<why>` = `no Keychain on this platform` / `keychain locked` / `access
denied` / `OSStatus <n>`), `OLDER_SERVER_RUNNING` (`kludge: the store
needs a one-time encryption, but kludge server <old version> is still
running; run: kludge server restart`), `KEY_MISSING` (an encrypted store,
no item for its account) and `KEY_WRONG` (an item that does not open
it) - both end `restore it with: kludge db recover, or kludge db import
<export>` (`db recover` is 7.1) and the item is never written.
`TEST_KEY_REAL_STORE`: the test key never opens a store of the
`db-key` account, nor (8.8.0) one in the real data dir, old or new, that
an override gives a hashed account (`key::is_users_real_dir`;
`encrypt_migration::test_key_refusal(provider, account, db)`; tests, and
a debug run with `KLUDGE_TEST_DB_KEY` but no `KLUDGE_DB_PATH`).

**Opening** (`opening::resolve_key(db)`, under `SqliteStore::open` /
`open_read_only` / `open_at`; `open_keyed` / `open_read_only_keyed` /
`open_at_with_key` take a `DbKey`): `encrypt_migration::prepare(db,
provider, older_server)` by `file_state` (the 16-byte header): a
missing / empty file mints; an encrypted one is `existing` (the item,
proved to open it with `key_opens` - never minted, never written); a
plaintext one is `migrate`d: an exclusive `flock` on `kludge.db.lock`
(header re-read under it), refused while an older server answers
(`OLDER_SERVER_RUNNING`), `wal_checkpoint(TRUNCATE)` (busy: refused),
per-table row counts (`table_counts`: every `rootpage > 0` table,
FTS5 / vec0 shadow tables included, `sqlite_*` left out), the key minted
(a failed write or read-back: the plaintext untouched), a leftover
`kludge.db.enc-tmp` removed, `ATTACH ?1 AS enc KEY ?2` (bound),
`auto_vacuum` and `user_version` copied, `sqlcipher_export('enc')`; the
temp file reopened with the read-back key: `integrity_check` = ok,
`cipher_integrity_check` empty, the counts equal, a KNN over the first
vec0 table with rows and FTS5 queries built from one row's words
answering as on the plaintext; fsync, `-wal` / `-shm` removed, rename,
every `lance.bak-*` dir in the store's directory removed; `store
encrypted: N tables, M rows` on stderr (the server's log). The lock, the
sweep and the account all follow the store's own directory
(`KLUDGE_DB_PATH`'s parent when set). A crash at any step leaves the
plaintext; the next open retries. Tests (`encrypt_migration_tests.rs`,
`FakeKeys` recording every `set`; never the Keychain):
`a_store_opened_with_one_key_does_not_open_with_another_or_none`,
`the_file_never_starts_with_the_plaintext_header_nor_holds_the_text`,
`vacuum_and_compact_keep_the_file_encrypted`,
`a_plaintext_store_migrates_with_equal_counts_and_working_search`,
`an_interrupted_migration_leaves_the_plaintext_and_retries`,
`a_failing_key_provider_leaves_the_plaintext_untouched`,
`an_older_server_holding_the_store_refuses_the_migration`,
`an_encrypted_store_without_its_key_is_refused_and_no_key_is_written`,
`a_missing_store_mints_one_key`, `the_path_openers_migrate_a_plaintext_store`,
`the_lock_sweep_and_account_follow_the_stores_own_dir`,
`the_test_key_never_opens_the_real_store`; `key::tests` (the account
rule, mint, the pinned lines, `a_test_binary_never_reaches_the_keychain`).
Measurement `measure_encryption_cost` (`#[ignore]`, release; numbers in
the CHANGELOG's 7.0.0). `write_plaintext_fixture` (`#[ignore]`,
`KLUDGE_FIXTURE_DB=<path>`) writes a fake 6.15-shaped plaintext store for
the end-to-end proofs (`scripts/keychain-proof.sh`).

**Moving to a new Mac** (`transfer.rs`, kludge-core `db_transfer.rs`):
`export(db, key, dest, &Passphrase)` - `dest` refused when it exists
(`EXPORT_EXISTS`), `ATTACH ?1 AS exp KEY ?2` with the passphrase bound
(SQLCipher passphrase mode, its default PBKDF2-HMAC-SHA512 KDF), one
`BEGIN` snapshot for the counts and `sqlcipher_export('exp')`, the temp
file (`.<name>.tmp-<pid>`, `0600`) reattached with the passphrase alone
and checked, fsynced, hard-linked into place (never replaces).
`import(file, &Passphrase, db, provider, replace, stamp)`: the export
attached in memory (wrong: `IMPORT_WRONG_PASSPHRASE`, nothing touched),
`integrity_check`, its counts; the store here - plaintext converted
first; encrypted and this Mac can open it: `has_user_data` (rows of
`http/collections`, `http/history`, `config/docs`, `cloud/valkey`,
`kg/repos`, `notes/items`, and profiles that are not the seeded five or
hold a value / cookie - never what a start writes) needs `replace`
(`IMPORT_STORE_HAS_DATA`); encrypted and unreadable here (no item, a
wrong one): kept aside whatever `replace` says - put aside as
`backup_path(db, stamp)` (`kludge.db.before-import-<stamp>`, `-wal` /
`-shm` too, `0600`, under its old key); then the key (the existing
item's, or minted once the path is clear), `sqlcipher_export('main',
'imp')` into `kludge.db.import-tmp`, counts equal the export's, rename.
`Passphrase` (zeroed on drop, `Debug` redacted, `long_enough`: 12
characters). Every message a pub const (`PASSPHRASE_TOO_SHORT`,
`PASSPHRASE_MISMATCH`, `IMPORT_NEEDS_SERVER_STOPPED`, ...). Tests:
`transfer_tests.rs` (export / import across two fake Macs, a wrong
passphrase byte-identical, `--replace` and its backup under the old
key, an unreadable store kept aside, seeded rows not user data, the
passphrase never shown).

**Prompts (7.1, `key.rs`).** A self-signed binary has no team ID, so
macOS puts the Keychain item's partition list on the cdhash: every
rebuild is a new app (a read with the UI off is errSecAuthFailed, one
with the UI on prompts once; "Always Allow" asks for the login
password). The process's policy (`set_interaction` /
`interaction_allowed`, off until set; `interaction_policy(daemon,
stdin_tty, stderr_tty)` = not the daemon and stdin or stderr a
terminal - kludge-core's `store_key::install` sets it): with prompts
off, every `Keychain` call runs on a `kludge-keychain` thread with
`SecKeychain::disable_user_interaction()` (process-wide, never turned
back on), at most `HEADLESS_BOUND` (5 s); errSecAuthFailed (-25293),
errSecInteractionNotAllowed (-25308) or no answer is `KeyError(NEEDS_PROMPT)`
(`keychain::reason`), which `refusal_line(e, account)` turns into the
pinned `KEY_NEEDS_PROMPT` (`kludge: this build cannot read the store key
without a prompt (account <account>); run in a terminal: kludge db
unlock`). `mint` reads first, so a refused read never mints. Every
refusal goes through `refusal_line` (`encrypt_migration`, `transfer`,
`recovery`). `HandedKey::new(account, key, inner)`: the daemon's
provider when its parent passed the key over `--key-fd` (that account
from the handed key, the rest from `inner`). Tests: `key::tests::
{a_locked_item_is_its_own_pinned_line, prompts_only_for_a_caller_at_a_terminal,
a_handed_key_answers_its_account_only, a_key_needing_a_prompt_never_mints,
with_the_ui_off_a_locked_item_needs_a_prompt, a_refused_keyring_request_names_the_fix}`,
`secret_gate::tests` (never asked while locked, only the unlock command
asks, nothing more after a failed or unanswered request); Linux end to
end: `scripts/keyring-locked.sh`.

**The recovery blob (7.1, `recovery.rs`, Pluck section 2c).** The
store's 32 raw key bytes, `age::encrypt`ed to an X25519 recipient
(`age` 0.11.5, no default features): `recipient_path()` =
`$DHISHUMB_RECOVERY_PUB` when set (empty: none), else (8.8.0,
`klug_paths::recovery_pub`) `~/.klugutils/recovery.pub` when it exists,
else `$HOME/.config/dhishumb/recovery.pub` - none of them in a test
process (`cfg!(test)` or `is_cargo_test_exe`); `read_recipient` takes
the first line that is not blank or `#`, checked as a recipient. Files
beside the store (`blob_path` / `sidecar_path`): `db-key.age` and
`db-key.age.recipient` (`<recipient>\n`), `0600`, each a temp file
(`.<name>.tmp-<pid>`) fsynced and renamed in, blob first. `state(db,
pub)` -> `SealState { status: Sealed|Stale|None, recipient, sealed_to,
blob }` (`line()`, `json()` - `db seal`'s text and JSON); `None` = no
recipient configured. `ensure_sealed` seals when `Stale`;
`auto_seal(db, key)` (from `opening::resolve_key`, so every path opener:
the server, every CLI verb) prints `kludge: recovery: key sealed to
<recipient>` or a warning, never fails the open;
`resolve_key_unsealed` is `resolve_key` without it (`db seal`). A
Missing store's `prepare`, a migration and an import `forget` the blob
(their key may be new; the next opener reseals). `recover(db,
&RecoverySecret, provider)`: no blob -> `NO_SEALED_KEY`; not an
`AGE-SECRET-KEY-1...` -> `NOT_AN_AGE_SECRET` (`usage: true`, exit 2);
`NoMatchingKeys` and friends -> `WRONG_SECRET`; the key must open the
encrypted store (`key_opens`, `cipher_integrity_check` empty, one read)
else `SEALED_KEY_WRONG`; then an item that opens it is kept (`changed:
false`), else `set` + read back. `RecoverySecret` is zeroed on drop,
`Debug` redacted. Every line is a pub const (`SEAL_NO_RECOVERY_KEY`,
`RECOVER_NEEDS_SERVER_STOPPED`, ...). Tests: `recovery_tests.rs` (a
scratch age pair per test, `FakeKeys`: seal modes / content, the three
statuses and their lines, a rotated recipient resealed, recovery into a
second data dir with equal rows, a wrong item replaced and a good one
kept, wrong / malformed secrets with the store byte-identical, no blob /
another store's blob, a new store dropping a stale blob, the secret's
`Debug`); `write_age_pair_fixture` (`#[ignore]`,
`KLUDGE_AGE_FIXTURE_DIR`) for `scripts/recovery-proof.sh`.

**The safe upgrade's store steps (7.1, `upgrade.rs`).** `backup(db,
provider, tag, keep)` -> `kludge.db.pre-<tag>` (`tag_ok`: letters, digits,
`. _ -`): a plaintext store's key is `mint`ed (written, read back), an
encrypted one's proved (`existing`); `ATTACH ?1 AS bk KEY ?2` (bound),
one `BEGIN` snapshot for the counts and `sqlcipher_export('bk')`, the
temp file (`0600`) reopened with the key (`integrity_check`, counts
equal), fsynced, renamed; the newest `keep` `kludge.db.pre-*` (by mtime)
stay (`Backup::line`: `backup: <path> (<N> tables, <M> rows)`).
`dry_run(db)`: no provider at all - a plaintext store copied with
rusqlite's backup API (feature `backup`, no new package) into
`<data dir>/.kludge-dry-run-<pid>/` (`0700`, removed after) and that copy
`migrate_inner`ed under a `FixedKey` of fresh random bytes (every check of
the real migration); `DryRun::line()` (`will encrypt ...` / `nothing to
migrate`). `encrypt_migration::migrate_keeping_rollback` (=
`migrate_inner(.., keep_rollback: true)`): after the checkpoint the
plaintext is renamed to `rollback_path(db)` (`kludge.db.rollback-6x`,
`0600`) instead of replaced, `-wal` / `-shm` removed, the `lance.bak-*`
dirs left; refused while a rollback copy exists. `drop_rollback(db)`
removes it and the lance dirs (`ROLLBACK_REMOVED`);
`rollback_leftover_line(db)` is what `db list` and the server's start
print while one is left over. Tests: `upgrade_tests.rs` (a plaintext
backup minting one key and leaving the store byte-identical, an
encrypted one under its key with an old backup pruned, the refusals, the
dry run touching nothing, keep / drop rollback, and the installer's
failure path: `a_failed_first_upgrade_restores_the_plaintext_byte_for_byte`).

## Schema (version 1, `meta.schema_version`)

```sql
meta(key TEXT PRIMARY KEY, value TEXT)            -- schema version, fts_version (and a 4.0..6.0.1 migration's record)
kv(tbl TEXT, key BLOB, value BLOB,
   PRIMARY KEY(tbl, key)) WITHOUT ROWID          -- every KV table is a `tbl` value
kv_tables(tbl TEXT PRIMARY KEY)                  -- KV tables that exist (an emptied one too)
vec_dims(tbl TEXT PRIMARY KEY, dim INTEGER,      -- per vector table: its dimension
         vt TEXT UNIQUE)                         --   and its vec0 table
vec_meta(rid INTEGER PRIMARY KEY, tbl TEXT,      -- a vector row's id and payload text;
         id TEXT, payload TEXT, UNIQUE(tbl, id)) --   `rid` is its rowid in `vt`
vec_<name> USING vec0(embedding float[DIM] distance_metric=cosine)
fts_rows(rid INTEGER PRIMARY KEY, fts TEXT, id TEXT, UNIQUE(fts, id))
fts_notes USING fts5(id UNINDEXED, title, body, tags, category, tokenize='porter unicode61')
fts_http_history USING fts5(id UNINDEXED, method, url, status, body, tokenize='porter unicode61')
fts_kg_symbols USING fts5(id UNINDEXED, name, qualname, signature, kind, repo, tokenize='porter unicode61')
fts_kg_chunks USING fts5(id UNINDEXED, path, symbol, content, tokenize='porter unicode61')
```

- **KV.** `iter` / `iter_keys` are in key order (`ORDER BY key`: BLOB
  memcmp, so big-endian time keys iterate oldest first). `put` is an
  upsert and registers the table; `clear` keeps the table, `drop_table`
  forgets it (`no table `t`` when there is none).
- **Vectors.** The vec0 table is created on the first upsert (or
  `ensure_vector_table`) with that batch's dimension, recorded in
  `vec_dims`; another dimension is refused. Vectors are stored as given
  (little-endian `f32`) and read back bit for bit (`vector_rows_raw`);
  vec0's cosine metric normalizes for the search. `search` = a KNN CTE
  (`embedding MATCH ? AND k = ?`, `k` capped at vec0's 4096; callers
  widen to 4000 at most) joined to `vec_meta`. The KV surface sees a
  vector table's rows as `(id, payload text)`: `len`, `iter`,
  `get(id)`, `delete_row(id)`, `delete_where_prefix`, `clear`,
  `drop_table` all work on one (`kludge db clear-index` relies on it);
  a KV `put` into one is refused.
- **Full text** (`fts.rs`). The store keeps the indexes in step by
  itself, inside the same transaction as the write: a `notes/items`
  upsert indexes the payload's `title`, `body_md`, `tags` (joined) and
  `category`, a delete / clear / drop unindexes; a `http/history` put
  indexes `method` / `url` / `status` from the entry's JSON (the URL
  through `mask_query`, so a secret query value is never indexed;
  6.12.1) and a `http/history_body` put its `body` (the id is the 8-byte
  key as hex:
  `fts::key_id` / `id_key`). So every writer - the tab, the CLI, the
  vault sync, the DB browser - stays indexed. `fts_rows`
  maps `(fts, id)` to the FTS rowid, so a write touches one row by key.
  `fts::fts_query` quotes each typed word as `"word"*` (punctuation is
  never syntax; nothing searchable left = no results). BM25 weights:
  notes title 10, tags 4, category 2, body 1; history URL 4, method /
  status 2, body 1. A store whose `meta.fts_version` differs from
  `FTS_VERSION` (`3` since 6.12.1) rebuilds the *derived* indexes from
  their tables on open (`fts::upgrade`); from `2` only `fts_http_history`
  is re-derived (then `optimize`d), since only the masked URL changed.
  Test: `sqlite_store::tests::http_history_urls_are_indexed_masked`.
- **The code index's two (5.0).** `fts_kg_symbols` is derived like the
  others: a `kg/symbols` put indexes the symbol JSON's `name`,
  `qualname`, `signature`, `kind`, `repo` (weights 10 / 6 / 2 / 1 / 1;
  the id is the key as hex), a delete / clear / drop unindexes.
  `fts_kg_chunks` is **fed**: chunks live in the vector table
  `coder/index/chunks`, whose payload the store does not pick apart, so
  the index run calls `TextSearch::index("kg/chunks", chunk id, [path,
  symbol, content])` (weights path 2, symbol 8, content 1; `kg/chunks` is
  `KG_CHUNKS_TEXT`, a name only - no table holds rows under it), and the
  store drops a chunk's text row in the transaction that deletes, clears
  or drops its vector row (`fts::on_vec_delete` / `on_clear`), so no
  writer leaves one behind. A rebuild (`derived: false`) leaves it
  alone.

## Which model wrote a vector table (`vec_meta.rs`, 6.7)

KV table `vec/meta` (`VEC_META_TABLE`): vector table name ->
`VecIdentity { backend, model, dim }` JSON. Every writer records the
embedder it used (`vec_meta::record`, a write only when it differs);
a table with rows and no record is a legacy one (`identity: None`, its
dimension the vec0 table's). Clearing or dropping a vector table deletes
its record in the same transaction (`table_clear`). `vector_tables(kv,
vec) -> Vec<VecTableInfo { table, rows, dim, identity }>`;
`verdict(info, &ActiveIdentity)` -> `Empty | Ok | AssumedMatch |
Mismatch(why) | Unknown | Reembedding { done, total }`; `table_line` is
the status line (`-` for the dimension of a dropped table).

A table rebuilt from scratch (the code index's re-embed) keeps a
`Reembed { total, old, backend, model, roots }` record in the KV table
`vec/reembed` (`REEMBED_TABLE`; `record_reembed` / `reembed_of` /
`clear_reembed`) until its rebuild ends: `VecTableInfo.reembed`,
`reembed_progress() -> (rows, total)`, and `verdict` answers
`Reembedding` for the active model (never `Ok`; a rebuild for another
model is judged like any table). `vector_tables` lists a table the
rebuild dropped and has not recreated yet (0 rows, dim 0, the record's
model). `table_clear` (a clear or drop of the vector table) deletes the
record with the identity. Test:
`sqlite_store::tests::a_rebuild_record_lists_the_table_until_it_ends`.

`VectorStore` gained (defaults for fakes): `vector_tables()`,
`dim(table)`, `replace_vectors(table, &VecIdentity, rows) -> Replaced`
(one transaction: the vec0 table recreated at `identity.dim` under the
same rowids, every row's new vector, the identity recorded - or nothing
and `Replaced::Stale(ids)` when a row is missing from `rows` or its
payload changed since it was read; payloads, ids and the full text are
never touched), `set_busy(table, Some(why))` / `busy(table)` (a search
over a busy table answers `Err(why)`: a conversion in progress; per
store). Tests: `sqlite_store::tests::{replace_vectors_swaps_the_dimension_and_keeps_every_row,
a_busy_table_says_why_and_the_rest_search,
vector_tables_report_and_drop_forgets}`, `vec_meta::tests`.

## Masking a value for showing (`mask.rs`)

`mask_value(table, bytes) -> Masked { shown: Shown, masked }` is the one
rule for a stored value shown to a person - `kludge db rows` / `get`
and the DB view's Detail both call it. `Shown` is `Json(Value)` / `Text`
/ `Binary(len)` (`shown_value` decodes with nothing hidden: `get
--reveal`, the view's `r`); `pretty()` / `one_line()` render it. Hidden
as `MASK`: every string of a `MASKED_TABLES` value (a non-JSON one is
`MASK` whole); in any JSON every var-shaped object (string `key` +
`value`, optional `secret`: profile vars, HTTP headers / params) by
`kludge_profiles::is_masked_var` - the one rule `EnvVar::is_masked`
calls too - and a non-empty string under an `is_secret_key` key (or in
an array there); in `env/profiles` every non-empty `cookies[*].value`
(a session cookie is a credential; name / domain / path show).
`is_secret_key("Authorization")` is false, so the credential headers
(`CREDENTIAL_HEADERS`: `Authorization`, `Proxy-Authorization`, `Cookie`,
`Set-Cookie`, any case) are masked as flagged vars; `is_secret_header(name,
value)` is that rule for one header (the HTTP tab's `show` / `history
show` and `kludge ask` call it). `masked` = something was replaced. The
file is encrypted at rest (7.0, above), which does not change what is
shown: masking is about the screen, not the disk. `SqliteStore::rows_page(table,
prefix, after, limit)` is `kludge db rows`' page: key order (memcmp) on
the `(tbl, key)` index, a vector table's `(id, payload)` in id order, the
embedding never read; `fts::is_text_index(name)` tells a full-text index
from a table. `mask_query(url)` masks a URL's secret-named query
values (the HTTP tab's `show` / `history` and the history index's
URL). `mask_text(text) -> (String, bool)` is the free-text
half (`kludge ask` runs every code chunk, note and non-JSON HTTP body
through it before a model sees it): the value of `key = value`, `key:
value`, `"key": "value"`, `KEY=value` whose key `is_secret_key` (quotes
kept; an unquoted value ends at whitespace `, ; & = ?`, a quote or a
bracket, so a URL's query is read pair by pair), everything after a
credential header (`Authorization: Bearer ********`, the scheme kept),
a `Bearer <token>` with a digit or 20+ characters (`bearer header.` is
prose), a URL's `user:password@`; regexes compiled once (`regex`, a
direct dependency for it - already in the tree through
kludge-profiles). Since 7.0 also: a URL query's credential parameters
(`SECRET_PARAMS`: `sig`, `signature`, `key`, `code`, `X-Amz-Signature`,
`X-Amz-Credential`, ...; `mask_query` too), the fields `SECRET_FIELDS`
(`private_key`, `aws_access_key_id`, `jwt`, `credentials` - an object
under `credentials` masked whole; `mask_value` too), a bare JWT and a
PEM private-key block (to its `END`, or the end of the text) -
`is_secret_key`, the profile-var rule, is unchanged. `is_secret_path(path)`
is the one secret-file rule (the last component: `*password*`
`*secret*` `*credential*`, `.env*`, `*.pem` `*.key` `*.p12` `*.pfx`
`*.tfvars[.json]`, `id_rsa*` / `id_ed25519*` / `id_ecdsa*` / `id_dsa*`,
`.npmrc` `.netrc` `.pgpass` `kubeconfig`; or `.kube/config`), with
`SECRET_FILE_WITHHELD` the line that stands in for one's content: the
code index's walk, the chat's context and RAG, `!file`, `kludge ask` and
the commit / PR drafts use it. Tests: `mask::tests` (incl.
`signatures_jwts_pem_keys_and_aws_fields_are_masked`,
`secret_paths_are_named_by_their_last_component`),
`sqlite_store::tests::rows_page_orders_by_key_with_prefix_and_after`.

## Connections and durability

WAL journal, `synchronous=NORMAL`, `busy_timeout` 5 s, `foreign_keys`
off, `secure_delete` on (a deleted secret is overwritten, not left in a
free page), `auto_vacuum=INCREMENTAL` and (7.0) a 64 MiB page cache per
connection (`CACHE_KIB`; SQLite's 2 MiB default made every KNN re-decrypt
the vector table: +681% over plaintext; at 64 MiB within noise of it. A
write still resets every WAL reader's cache, so a KNN right after one
reads the table afresh: ~23 ms for 10,000 384-dim rows vs 3.6 ms
plaintext). Writes go through one writer
connection, each an `IMMEDIATE` transaction (`SqliteStore::write`);
reads take one of three `query_only` reader connections (try-lock round
robin). WAL readers never block the writer or each other. A second
process (a CLI command while the server runs) opens the same file and
the busy timeout orders the writers. Locks are taken with
`unwrap_or_else(|e| e.into_inner())`. The trait surface is sync and no
runtime is involved: a row-at-a-time call is microseconds (measured in
`probe_latency`).

## Maintenance (`kludge db`, the DB view)

`tables_with_stats()` -> `TableStats { name, rows, bytes_on_disk }` (the
bytes the rows hold: key + value, or payload + `dim * 4` per vector);
`text_index_stats()` (the FTS tables' rows and text bytes) and
`size_on_disk()` (file + WAL) for `kludge db list`. `compact(table)`
hands the free pages back (`PRAGMA incremental_vacuum`, stepped to the
end - it frees one page per step - then a `TRUNCATE` checkpoint); the
report is the whole file's, `versions_removed` = pages released.
`compact_all()` is `VACUUM` + checkpoint (one report, `(database)`).
Under SQLCipher `VACUUM` rewrites the file encrypted with the same key
(nothing here uses `VACUUM INTO` or the backup API; `kludge db export`
is the only copy, and it is encrypted under a passphrase) - test
`vacuum_and_compact_keep_the_file_encrypted`.
`orphans()` / `vacuum_orphans()`: vec0 tables no `vec_dims` row owns
and `vec_meta` rows of a vector table that is gone. Callers guard the
protected tables (`config/docs`, `env/profiles`); the store doesn't.

## Config store (`config_store.rs`)

`ConfigStore` over any `KvHandle`: the user config documents as TOML
text, one row each in `config/docs` (key = `config` / `keymaps` /
`debug` / `rules` / `profile:<name>`; `doc::*` consts, `is_valid_doc`
refuses anything else). `save` pushes the *replaced* text to
`config/history` as `<doc>/<unix_ms>` (keys strictly increasing, even
within one millisecond) and trims to the newest 20 per document;
`restore(doc, id)` is a save, so it makes a history entry too;
`config/meta` holds each document's last-saved ms for `docs()` /
`kludge config list`. `load_all` reads every document in one scan —
startup uses it so a warm start is one query, not five.

`import_legacy_files(data_dir)` (8.8.0: the data dir itself, was the
home) is the one-time move of pre-v3.8 files: only while there is no
`config` row, it saves `<data dir>/{config,keymaps,debug,rules}.toml`
and `profiles/*.toml` and renames each into `<data dir>/imported/` (never deletes, never overwrites an earlier
import: `name.1`, ...). `config` is saved last — it is the "done"
marker. Parsing is not this crate's job; callers (`kludge-core`'s
`config_hub`) validate.

## Env store (`env_store.rs`)

`EnvStore` over any `KvHandle`: the profiles, one JSON row per profile
in `env/profiles` (key = name). The model is the pure `kludge-profiles`
crate, re-exported here (so `kludge_storage::{EnvProfile, Section,
parse_dotenv, ...}` still resolve): `EnvProfile { name, http:
Vec<EnvVar>, env: Vec<EnvVar>, cookies: Vec<serde_json::Value> }` with
`EnvVar { key, value, secret }`, vars in order, cookies opaque (the
HTTP tab's `StoredCookie`s). The `http` part is stored under the JSON
key `vars` (its name before the split; `http` is accepted as an alias),
so rows written by v3.10 load with an empty `env` - no data migration.
Names are `is_valid_profile_name` (`[A-Za-z0-9._-]`, 1..=64) and
**case-insensitive**: every name the store takes goes through
`normalize_profile_name` (trim + lowercase) - `load`, `save` (a `QA`
profile is written as `qa`), `remove`, `history`, `restore`,
`saved_ms`, `set_cookies` - so `QA` and `qa` are one row. `save`
pushes the replaced profile to `env/history` as `<name>/<unix_ms>` only
when **either part's** vars changed (`same_vars`; a cookie-only change
is not a version; `set_cookies` writes just the jar), 20 kept, keys
strictly increasing; `restore(name, id)` puts that version's two parts
back (keeping the jar) and is itself a save. `save_edit(p) ->
Vec<String>` (8.2) is the save for a person's edit (the profile grid's
`w` in Settings and HTTP, raw mode, `kludge profile set` / `import`, the
server's `EnvEdit` / `EnvPut`): `save`, then each key `p.created_since`
its stored version is added, empty and as a placeholder with its secret
flag, to the same part of every other profile lacking it
(`add_placeholder`, a `save` each); `shared` neither gives nor receives,
a profile with no stored version creates nothing; returns the profiles
touched (`copied_note(names)` is the tabs' status tail). Migrations,
the seed, imports of collections, bundles and script updates keep
`save`. Test: `save_edit_copies_a_new_key_to_every_other_profile_but_shared`. `env/meta` holds
`saved/<name>` (unix ms) and the `http_migrated` marker. `load_all` /
`list` order: `DEFAULT_PROFILES` (`local dev qa prod sandbox`) first,
then by name. `SHARED_PROFILE` (`shared`) is the `{{KEY}}` fallback the
HTTP tab reads.

Every write bumps a process-wide `env_generation()` counter. What
caches profiles (the HTTP and Settings tabs, every session's child env
in `kludge-core`) compares it on `poll` and re-reads, so a write from
another session, tab, or a CLI import through the server reaches them
without a message.

`prepare()` = `merge_case_duplicates()` (rows whose key isn't
lowercase - written before v3.18 - merge into the lowercase profile,
created from the first copy when missing: the other copies' keys fill
gaps and never overwrite, cookies merge without duplicates, their
`env/history` rows move to `<lower>/<ms>`, their row and `saved/` meta
go; one `profiles: merged `QA` into `qa` (N key(s) filled in)` line
each; nothing on an all-lowercase store) + `seed_defaults()` (the five
profiles, `EnvProfile::new_seeded`: the empty `CLOUD_SEED_KEYS` in
`env`, only while the table is empty; it also sets the `cloud_keys_v1`
marker) + `fold_example_profiles()` (once, `env/meta`
`example_profiles_folded_v1`: every profile whose name has a
`template_base` - `sandbox.example` / `-example` / `_example`, any case,
the rows a v3.18.0 Bruno import made - folds into its base: the base
(created `new_seeded` when missing) gets each `http` key it lacks, empty
values included, secrets as stored, nothing overwritten, saved as a
real history version, then the template profile is `remove`d; logs
`profiles: folded sandbox.example into sandbox (+N http keys), removed`;
a base that is not a valid profile name leaves the row and logs `left
<name> alone: ...`) + `seed_cloud_keys()` (once, `env/meta` `cloud_keys_v1`: every
profile gets the seeded keys it lacks, empty, values never touched, not
a history version; a key deleted later stays deleted; a store that ran
v1 gets only the keys added since - `CLOUD_LOGIN_URL` - once, marked
`cloud_keys_v2`, so a v1 key the user deleted is not brought back) +
`unseed_adapt_keys()` (once, `env/meta` `cloud_keys_v5`: the seven
`ADAPT_*` keys the v3.29 seed (`cloud_keys_v4`, no longer adding them -
the marker is still set) put in profiles' `env` part are removed where
empty, a set value never touched, not a history version; logs
`profiles: removed the empty ADAPT_* keys from N profile(s)`; test
`the_adapt_keys_are_unseeded_once_and_a_set_one_kept`) +
`unseed_valkey_url()` (once, `env/meta` `valkey_url_unseeded_v1`: an
`env`-part `VALKEY_URL` whose value is empty - the v3.18 seed - is
removed, not a history version; a set one is never touched; one added
empty later stays; logs `profiles: removed the empty VALKEY_URL from N
profile(s)`) +
`migrate_http_envs()` (once, marked in `env/meta`): each `http/envs` row (`vars` as `[{key, value, enabled}]`
or the oldest `{key: value}` map) merges into the same-named profile's
`http` part — the HTTP value wins a conflict, reported in
`MigrationReport::conflicts` — or becomes a new profile; disabled vars
are skipped and reported. Then `remove_legacy_http_envs()` deletes every
`http/envs` row, but only once the marker is set (so a v3.10 store that
already migrated loses its leftovers on the next start), logging
`removed N legacy http env rows`; nothing is deleted when the migration
itself failed. A second `prepare()` is a no-op (no writes, no log).
`server::startup_services` runs it and logs the lines; the CLI runs it
when no server is up.

The pure helpers (in `kludge-profiles`): `parse_dotenv` (`KEY=value`,
`export KEY=value`, `"double"` with `\n \t \r \" \\ \$`, `'single'`
literal, whole-line and after-whitespace `#` comments, blank lines; bad
lines as `DotenvError { line, message }`; a repeated key keeps its first
position and last value), `parse_sections(text, default)` (the same,
with `# [http]` / `# [env]` marker lines switching the part; lines
before any marker go to `default`) and `to_dotenv` / `dotenv_line` /
`to_sectioned_dotenv` (double-quote only when needed; they round-trip).
`is_secret_key` is the plan's regex
`(?i)(secret|password|passwd|token|api[_-]?key|conn(ection)?[_-]?str|dsn)`,
applied to keys that arrive without a flag (`EnvVar::new`, `set` on a
new key, merges, migration). `EnvProfile::masked_dotenv(revealed)` /
`replace_from_sections(parsed, masked)` are the raw-mode pair (both
parts under markers; revealed / masked keys are `(Section, key)`): a
value still exactly `MASK` (`********`) on a masked key keeps the stored
value. `lookup(key)` (http, then env), `vars_map()` (env overridden by
http) and `child_env()` (the env part, in order) are what the HTTP tab
and the sessions' child env read. Secrets are plain rows inside the
store, which is encrypted at rest as a whole (SQLCipher, 7.0).

## Persistence-table namespacing

Tables are owned by the tab that uses them:
- `config/docs`, `config/history`, `config/meta` (the server's
  `ConfigHub`; the Settings tab and the CLI write through
  `ConfigStore` too)
- `env/profiles`, `env/history`, `env/meta` (`EnvStore`: the HTTP and
  Settings tabs, `kludge profile`, the server's `EnvPut`, the sessions'
  child-env reads)
- `http/collections`, `http/history`, `http/meta`; `http/envs` is the
  pre-env-store table, read once by `migrate_http_envs` and then
  emptied by `remove_legacy_http_envs`
- `chat/transcripts`
- `editor/workspaces`, `editor/breakpoints`
- `coder/index/chunks` (vector), `coder/index/meta`, and since 5.0
  `kg/symbols` (one row per declaration, full-text indexed), `kg/names`
  (exact name / qualname lookup rows), `kg/edges` (`uses` edges, both
  directions; since 5.1 also `dep` / `depends`), `kg/meta` (the index
  version) and, since 5.1, `kg/repos` (one `RepoHub` per root) - all
  owned by `kludge-kg`'s `Index`, listed in its `INDEX_TABLES`; `kludge
  db clear-index` empties them all
- `vec/meta` (6.7, `VEC_META_TABLE`): per vector table, the embedder
  that wrote it (`VecIdentity` JSON; see `vec_meta.rs` above) - written
  by the Notes tab's store, the importer and the index run, read by the
  server's re-embed pass, `kludge server status`, `kludge embeddings
  check` and `kludge db list`
- `notes/code_links` (5.1): the Notes tab's code links, `repo \0 path
  \0 symbol` -> `[{id, title, line}]`, rebuilt whole by the tab; read
  by the editor and `kludge kg links`. The notes' table, not the
  index's: `clear-index` leaves it
- `notes/items` (vector, full-text indexed; the name is `NOTES_TABLE`
  here so the DB view can refuse to edit its rows without depending on
  the Notes crate)
- `notes/trash` (`NOTES_TRASH_TABLE`; KV, note id -> `{note, trashed_at}`:
  the Notes tab's trash) and `notes/vault` (`NOTES_VAULT_TABLE`; KV,
  `<vault root>\n<note id>` -> the vault sync's record: path, file hash,
  the note's `updated_at`, title, category)
- `cloud/valkey` (the Cloud tab's Valkey connections,
  `kludge_tab_cloud::connections::ConnStore`): one JSON row per
  connection, key = the lowercase name, value `{v: 2, name, auth:
  "aws" | "manual", host, port, user?, password?, tls, iam (aws),
  timeout_ms, db?}` (v1 `{name, url, auth}` rows are migrated on read).
  A connection may hold a password, so the table is in `MASKED_TABLES`
  (the DB view's `e` still shows the real row: it is the editor); this
  crate owns only the name (`CLOUD_VALKEY_TABLE`). Since v3.32 it holds
  `[manual]` rows only (AWS caches come from the profile key
  `ELASTICACHE_CACHES`) plus the one-time conversion
  marker row `valkey_aws_converted_v1` (`{"marker": 1}`; not a
  connection, skipped by `ConnStore::list`).
- `cloud/valkey_aws` (obsolete: the removed ElastiCache discovery's
  cache - names, endpoints, flags, no secret). Nothing writes it; the
  Cloud tab clears its rows once per process on its first connection
  read (`ConnStore::clear_obsolete_aws_lists`). This crate owns only the
  name (`CLOUD_VALKEY_AWS_TABLE`).
- `cloud/creds` (the Cloud tab's `CredStore`, `kludge_tab_cloud::auth::store`):
  one JSON row per profile, key = the profile name, value `{v, profile,
  kind: "token", access_key_id, secret_access_key, session_token,
  region, expires_at, obtained_at (unix s), fingerprint: {salt, rounds,
  hash}}` (PBKDF2-HMAC-SHA256 of the in-memory source fingerprint).
  Temporary credentials only, until they expire; `kludge cloud logout`
  removes rows, startup prunes expired ones. This crate owns only the
  name (`CLOUD_CREDS_TABLE`), `MASKED_TABLES` (the DB browser shows
  their values as `********`) and `cloud_creds_generation()` /
  `bump_cloud_creds_generation()` (`cloud_creds.rs`; bumped after every
  removal so sessions drop their in-memory copies).
- `http/oauth_tokens` (the HTTP tab's OAuth token cache,
  `kludge_tab_http::oauth`): one JSON row per configuration, key =
  `preset:<name>:<sha256>` (a token preset's `PresetConfig::cache_key`)
  or `manual:<sha256>` (a manual OAuth config), value `{access_token,
  refresh_token, expires_at, fetched_at}`. Secrets, so in
  `MASKED_TABLES` and refused by the DB view's `e`; this crate owns only
  the name (`HTTP_OAUTH_TOKENS_TABLE`).

- `notes/items` and `http/history` (+ `http/history_body`) are also
  full-text indexed (`fts_notes`, `fts_http_history`; the names are
  `NOTES_TABLE`, `HTTP_HISTORY_TABLE`, `HTTP_HISTORY_BODY_TABLE`), as are
  `kg/symbols` (`fts_kg_symbols`, `KG_SYMBOLS_TABLE`) and the chunks of
  `coder/index/chunks` (`fts_kg_chunks`, fed; `KG_CHUNKS_TEXT`,
  `CODER_CHUNKS_TABLE`).

The DB tab discovers these via `KvStore::tables()` so anything new
shows up automatically.

## Adding dependencies

This crate needs no tokio. Removing the LanceDB stack (4.0) exposed
crates that had leaned on its feature unification (kludge-tab-http used `tokio::fs`
without asking for `fs`); every crate must declare the features it uses -
`cargo check -p <crate> --tests` on its own catches it.
