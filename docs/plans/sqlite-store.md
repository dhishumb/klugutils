# 4.0.0: SQLite (+ sqlite-vec + FTS5) replaces LanceDB

## Goal

kludge's store is a few dozen small KV tables and two vector tables
read and written a row at a time. LanceDB is built for columnar bulk
scans and costs the tree its longest builds, its biggest dependency
set, an async-first API behind a sync trait, and a compaction story.
Replace it with one SQLite file: `rusqlite` (bundled), `sqlite-vec` for
vectors, FTS5 for full-text search. On first start the data migrates
from Lance to SQLite, Lance is backed up, and from then on nothing in
the tree speaks Lance except the migrator.

## Design

### The store (`kludge-storage`)
- `SqliteStore` implements the existing `KvStore` and `VectorStore`
  traits (the surface every crate already uses) plus a new `TextSearch`
  trait. One file `~/.kludge/kludge.db` (`$KLUDGE_DB_PATH` overrides;
  tests use a temp file), WAL mode, `synchronous=NORMAL`, one
  connection pool (`r2d2`-free: a small mutex-guarded pool of N
  connections, writes serialized through one, reads on the others),
  foreign keys off, `busy_timeout` 5 s.
- Schema:
  - `kv(tbl TEXT NOT NULL, key BLOB NOT NULL, value BLOB NOT NULL,
    PRIMARY KEY(tbl, key)) WITHOUT ROWID` - every KV table (`env/
    profiles`, `config/docs`, `http/collections`, ...) is a `tbl` value.
    `iter(tbl)`, `get`, `put`, `delete`, `drop(tbl)`, `len`, `compact`
    (a no-op that returns 0; `vacuum` runs `VACUUM`).
  - Vector tables: `vec_meta(tbl TEXT, id TEXT, rowid INTEGER, payload
    TEXT, PRIMARY KEY(tbl, id))` plus one `vec0` virtual table per
    vector table (`vec_<sanitized tbl>(embedding float[DIM])`, DIM from
    the first insert and stored in `vec_dims(tbl, dim)`). `search`
    = `SELECT rowid, distance FROM vec_<tbl> WHERE embedding MATCH ?
    ORDER BY distance LIMIT k` joined to `vec_meta`; the cosine score
    the callers expect is derived (store normalized vectors, use the
    `cosine` distance metric of vec0). `search_where` applies the
    caller's filter on the joined rows after a `k * 4` candidate fetch,
    widening as the Lance path did.
  - FTS5: `fts_notes(id UNINDEXED, title, body, tags, category,
    tokenize='porter unicode61')` kept in sync by the notes store
    (`TextSearch::index(tbl, id, fields)` / `search(tbl, query, limit)
    -> (id, rank, snippet)`), and `fts_http_history(id UNINDEXED,
    method, url, status, body)`. The Notes `/` search becomes full-text
    over titles + bodies (ranked, snippet shown); HTTP history `/`
    searches bodies too; the DB view's `/` on the `notes/items` table
    uses it.
  - `meta(key TEXT PRIMARY KEY, value TEXT)`: schema version (`1`),
    migration record.
- The `LanceStore` moves behind a cargo feature `lance-migrate`
  (default ON in 4.0.x so every upgrade can migrate; to be turned off
  in 4.1) and is only reachable from the migrator. `lancedb` / `arrow`
  disappear from every other build path; `--no-default-features`
  builds without them.
- Generations (`env_generation`, `cloud_creds_generation`, the config
  hub, `connections::generation`) are unchanged: they are process
  counters, not storage.

### Migration (first start) and backup
- `startup_services` (server and standalone) and every CLI command
  that opens the store call `kludge_storage::open()`:
  1. If `kludge.db` exists and `meta.migrated_from_lance` is set (or no
     `lance/` dir exists): open it, done.
  2. Else if `~/.kludge/lance/` exists: open the Lance store read-only,
     copy every KV table (all rows, bytes verbatim) and every vector
     table (id, embedding, payload) into a fresh `kludge.db` inside one
     transaction, building the FTS tables from the payloads; then
     **verify**: per table the row count matches and every row's bytes
     read back equal (a full comparison - the stores are small); vector
     searches for 20 sampled ids return the same top-1 from both; a
     failure aborts (the transaction rolls back, `kludge.db.partial` is
     removed, Lance stays, the error names the table and key) and the
     server refuses to start on the old store? no - it starts on Lance
     via the feature and shows a system line `migration failed: <why>;
     still on Lance, run kludge migrate-lance` so the user is never
     locked out.
  3. On success: `lance/` is renamed to `lance.bak-<YYYYMMDD-HHMMSS>/`
     (the backup the user asked for), `meta.migrated_from_lance` records
     the time, counts and the backup path, the server log and a chat
     system line say `migrated N tables (R rows), V vectors from Lance;
     backup at ~/.kludge/lance.bak-...`.
- `kludge migrate-lance [--from <dir>] [--to <file>] [--verify-only]
  [--force]` runs the same migrator by hand; `kludge db restore-lance
  <backup dir>` moves a backup back into place and removes `kludge.db`
  (typed confirm) for "something happened".
- `kludge db` keeps every subcommand over SQLite (`compact` ->
  `VACUUM`, `vacuum` likewise; `list` shows `kv` tables grouped by
  `tbl` and the vector / FTS tables with counts and bytes); the DB view
  browses the same way. `KLUDGE_LANCE_PATH` is accepted as an alias of
  `KLUDGE_DB_PATH` for one release (its parent dir) with a deprecation
  line.

### Removal
- Every `lancedb` / `arrow` / `block_on` mention outside the migrator
  goes: `Cargo.toml`s, the `Scannable` blanket impls, the storage
  CLAUDE.md, the root CLAUDE.md Tech stack table (new rows: `rusqlite`
  bundled, `sqlite-vec`, FTS5), `docs/ARCHITECTURE.md`, guides,
  README, `install.sh` text, `kludge server status` (prints the db path
  and size). `grep -rn "lance" crates docs README.md` after the change
  shows only the migrator, the feature flag and the CHANGELOG / history.

## Files

`crates/kludge-storage/src/{sqlite_store.rs (new), fts.rs (new),
migrate.rs (new), lance_store.rs (feature-gated), lib.rs, traits.rs,
...every table-name constant}`, `crates/kludge-storage/Cargo.toml`
(rusqlite bundled, sqlite-vec; lancedb/arrow optional behind
`lance-migrate`), every crate that constructs or `block_on`s the store
(`kludge-core` startup / CLI / db_cmd / notes search / http history,
`kludge-agents` index, `kludge-tab-db`, `kludge-tab-notes`,
`kludge-tab-http`), root `Cargo.toml` features, `CLAUDE.md`,
`docs/ARCHITECTURE.md`, `docs/guides/{config,db,notes,http}.md`,
`README.md`, `CHANGELOG.md` (4.0.0 with an Upgrading section
describing the migration and the backup).

## Tests that must pass

1. Every existing storage, index, notes, http, config, profile and
   cloud-creds test runs unchanged against `SqliteStore` (the test
   services use a temp db).
2. Migration: a Lance store built by the old backend in the test
   (feature on) with every table kind, binary values, 2,000 KV rows,
   500 vectors and a payload with every JSON type migrates; counts and
   bytes equal; vector top-1 equal for sampled ids; FTS finds a note by
   a body word; the backup dir exists and Lance is gone; a second start
   does nothing; an injected failure (a corrupted row) rolls back,
   leaves Lance, and the server starts with the system line.
3. `migrate-lance --verify-only` reports without writing; `db
   restore-lance` round-trips.
4. FTS: ranked results and snippets for notes and HTTP history; the
   Notes `/` and DB view `/` use it.
5. `--no-default-features` and `--no-default-features --features
   tab-http` build without lancedb in the dependency graph (`cargo
   tree -i lancedb` empty); the default build has it only under the
   migrator; the thread audit (no tokio needed for storage) and the
   memory probe improve or hold.
6. `grep -rn lance` in `crates/*/src` outside `migrate.rs` /
  `lance_store.rs` is empty (a test); glyph guards; `cargo test
  --workspace`.

## Measurement

Cold `cargo build` of the default binary: time and `target/` size
before vs after (expect the lance/arrow stack gone: minutes and GB);
binary size; `kludge server status` memory at idle; `env_store` /
`config` read latency (expect sub-ms); the coder index search on
10k chunks (vec0 cosine) vs the HNSW path; migration time for the
user's real store size (report the test fixture's).

## Builder brief

Implement in the main tree alone (no other builder runs); do not
commit. Read `CLAUDE.md`, `crates/kludge-storage/CLAUDE.md`,
`docs/ARCHITECTURE.md`, `crates/kludge-agents/CLAUDE.md` (the index),
`crates/kludge-tab-db/CLAUDE.md`, this plan. No `cargo fmt --all`, no
`git stash` / `git checkout --` / `git restore` / `git reset`; no live
binary; no network. New dependencies: `rusqlite` (bundled feature) and
`sqlite-vec` (the crate that links the C extension statically; if its
build is a problem on macOS, vendor the amalgamation under
`vendor/sqlite-vec/` with its license and a `build.rs`) - flag both and
anything else. Never touch the user's real `~/.kludge` (tests use temp
dirs; `KLUDGE_DB_PATH`). Gates: `cargo test --workspace --no-fail-fast`
exits 0, `cargo check --no-default-features -p kludge-core --tests`,
`cargo tree -i lancedb` empty outside the feature. Report: the schema,
the migration log line, the verification method, the before / after
measurements, every file that still mentions Lance and why, test
counts, deviations, unverified.
