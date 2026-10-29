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
file), `rusqlite` with the bundled SQLite, `sqlite-vec` (vendored under
`vendor/sqlite-vec`: the crates.io 0.1.10-alpha.4 package misses two of
its C files; built with DiskANN / rescore off) and FTS5. Created `0600`
(an older looser file is tightened on open): it holds profile secrets
and stored cloud credentials. The legacy `SledStore` is kept purely so
`kludge migrate-sled` can read a pre-v2 `~/.kludge/db/`.

## Opening: `kludge_storage::open()`

Every path that opens the store goes through `open()` /
`open_with(&StorePaths, &MigrateOptions)` (`migrate.rs`): the server
and standalone (`server::startup_services`), and every CLI command
(`config_cmd::open_db`). It returns an `OpenedStore { kv, vec, sqlite,
paths, notes, log }` - `notes` are lines for the log *and* the chat
pane (`store: ...` system lines), `log` for the log only. On the first
4.0 start it migrates the 3.x store (below).

The one exception is `SqliteStore::open_read_only(path)`: an
existing file only (a missing one is an error, never created), one
`query_only` connection, no schema work, no migration - every write
fails. Shell completion (`kludge __complete`, kludge-core
`completions.rs`) reads through it. Test:
`sqlite_store::tests::a_read_only_open_reads_and_refuses_writes`.

## Schema (version 1, `meta.schema_version`)

```sql
meta(key TEXT PRIMARY KEY, value TEXT)            -- schema version, fts_version, the migration record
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
  indexes `method` / `url` / `status` from the entry's JSON and a
  `http/history_body` put its `body` (the id is the 8-byte key as hex:
  `fts::key_id` / `id_key`). So every writer - the tab, the CLI, the
  vault sync, the DB browser, the migrator - stays indexed. `fts_rows`
  maps `(fts, id)` to the FTS rowid, so a write touches one row by key.
  `fts::fts_query` quotes each typed word as `"word"*` (punctuation is
  never syntax; nothing searchable left = no results). BM25 weights:
  notes title 10, tags 4, category 2, body 1; history URL 4, method /
  status 2, body 1. A store whose `meta.fts_version` differs from
  `FTS_VERSION` (`2` since 5.0) rebuilds the *derived* indexes from
  their tables on open.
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

## Connections and durability

WAL journal, `synchronous=NORMAL`, `busy_timeout` 5 s, `foreign_keys`
off, `secure_delete` on (a deleted secret is overwritten, not left in a
free page) and `auto_vacuum=INCREMENTAL`. Writes go through one writer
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
`orphans()` / `vacuum_orphans()`: vec0 tables no `vec_dims` row owns
and `vec_meta` rows of a vector table that is gone. Callers guard the
protected tables (`config/docs`, `env/profiles`); the store doesn't.

## The 3.x store and the migration (`migrate.rs`)

The only Rust sources that speak Lance are `migrate.rs` and
`migrate/lance_store.rs` (the old `LanceStore`, behind the cargo feature
`lance-migrate`, which kludge-core turns on by default for 4.0.x and
4.1 drops) - `migrate::tests::nothing_outside_the_migrator_names_the_old_store`
fails on a mention anywhere else in `crates/*/src` (kludge-core's
`migrate.rs` is the CLI side). `open_with`:

1. no `<db dir>/lance/`, or `kludge.db` records `meta.migrated_from_lance`:
   open, done;
2. a `kludge.db` that already holds data and no marker: open it, with a
   note to run `kludge migrate-lance --force`;
3. else (one process at a time: `<db>.migrating` lock, stale after 10
   min; the client waits for it, `migrate::in_progress`) `migrate`:
   every KV table (all rows, bytes verbatim; an empty table kept) and
   every vector table (id, embedding, payload text) into
   `kludge.db.partial` in one transaction, the full-text indexes filling
   from the same writes; then **verified** - per table the row count,
   then every row read back and compared (keys and values; ids, payload
   text and the embedding's bits), and per vector table 20 sampled
   searches with the row's own embedding must find the same top-1 in
   both (or a tie); and before any of that, each table's scan must
   return as many rows as the old store's own count (`len`), so a scan
   that dropped a batch cannot verify against itself. A failure removes the partial file, leaves Lance as
   it was and keeps running on it (`LanceStore::open_owned`: its own
   2-thread runtime) with `migration failed: <why>; still on Lance, run
   kludge migrate-lance`. The failure is **sticky**: `kludge.db.migration-failed`
   holds the reason (`migrate::last_failure`) and later opens stay on
   Lance without retrying (`the last migration failed: ...`), so a CLI
   command never migrates under a server running on the old store; only
   `kludge migrate-lance` (refused while a server runs) retries, and its
   success - or `restore_backup` - removes the marker. Without the
   feature: open (a fresh) kludge.db and say the old store cannot be read.
4. success: `meta.migrated_from_lance` = `{at, from, backup, kv_tables,
   kv_rows, vec_tables, vectors, text_rows, duplicates, elapsed_ms}`, a
   checkpoint, the partial file becomes `kludge.db` (an existing one is
   moved to `kludge.db.bak-<time>` when it held data), then `lance/` is
   renamed `lance.bak-<YYYYMMDD-HHMMSS>` (UTC); the note is `migrated N
   tables (R rows), V vectors from Lance; backup at ~/.kludge/lance.bak-...`
   and the log line adds the checks and the time.

`restore_backup(backup, paths)` (`kludge db restore-lance`) moves the
database files aside to `kludge.db.bak-<time>` (kept, not deleted) and
the backup back to `lance/`, so the next start migrates again;
`backups(paths)` lists them. `$KLUDGE_LANCE_PATH=<dir>` is honoured for
one release as the location of the old directory, the database being
`<its parent>/kludge.db` (a deprecation line, once). Tests (feature
on): `migrate::tests::with_the_old_store::*` - a fixture with every
table kind (text and binary values, 2,000 rows, an empty table, 500
vectors whose payload holds every JSON type, notes, HTTP history)
migrates with counts, bytes, top-1 and FTS checked, the backup there
and Lance gone, a second start doing nothing; a corrupted copy
(`MigrateOptions::tamper`) rolls back onto Lance and stays there until a
by-hand `migrate`; `--verify-only` writes
nothing; a restored backup migrates again; `--force`. Out of process:
`migrate::tests::stress::build_stress_fixture` (ignored,
`KLUDGE_STRESS_DIR=<dir>`) writes a work-scale 3.x store with history
(20k HTTP entries and bodies up to 6 MB, 30k 384-d vectors re-indexed
and partly deleted, 2k notes, overwritten / cleared / dropped tables,
binary and NUL keys) and a manifest of what it should hold; migrate it
with the binary (`kludge migrate-lance --from <dir>/lance --to
<dir>/kludge.db`) and run `scripts/compare-lance-sqlite.py` (pylance +
sqlite3 + sqlite-vec through `uv run`; the header has the line) on the
backup, the database and the manifest. The same script checks a real
upgrade: `lance.bak-<stamp>` against `kludge.db`.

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

`import_legacy_files(home)` is the one-time move of pre-v3.8 files:
only while there is no `config` row, it saves `~/.kludge/{config,
keymaps,debug,rules}.toml` and `profiles/*.toml` and renames each into
`~/.kludge/imported/` (never deletes, never overwrites an earlier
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
back (keeping the jar) and is itself a save. `env/meta` holds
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
and the sessions' child env read. Secrets are plain rows — no
encryption at rest.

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

This crate no longer needs tokio (only the migrator's reader does,
behind `lance-migrate`). Removing the LanceDB stack exposed crates that
had leaned on its feature unification (kludge-tab-http used `tokio::fs`
without asking for `fs`); every crate must declare the features it uses -
`cargo check -p <crate> --tests` on its own catches it.
