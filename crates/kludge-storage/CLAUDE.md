# kludge-storage — KV + vector traits, LanceDB backend

All persistence flows through two traits:

- **`KvStore`** — byte-level KV API with a `tables()` discovery
  method. Tables are namespaced (`http/collections`,
  `chat/transcripts`, `editor/workspaces`, `editor/breakpoints`,
  `coder/index/meta`).
- **`VectorStore`** — `ensure_vector_table(name, dim)` + `upsert` /
  `delete` / `search(embedding, k)` / `list` / `count` / `clear`.
  One schema: `(id Utf8, embedding FixedSizeList<Float32, dim>,
  payload_json Utf8)`. v1 keeps the payload as opaque JSON — typed
  columns are a v2 concern.

The live backend is `LanceStore` at `~/.kludge/lance/` (override via
`KLUDGE_LANCE_PATH`). `LanceStore::open` keeps the directory `0700`
(created so, and an older group/world-readable one tightened): it holds
profile secrets and stored cloud credentials. The legacy `SledStore`
is kept around purely so `kludge migrate-sled` can read existing `~/.kludge/db/` and copy
each tree's rows into Lance. No live TUI code touches sled — drop
the crate from `kludge-storage`'s deps once you're confident no
users need the migrator any more.

## Storage trait surface is sync

…even though LanceDB is async-first. The Lance backend holds a
tokio `Handle` and `block_on`s internally on every call — keeps the
editor / HTTP / DB call sites untouched at the sync/async boundary.

## LanceDB table name sanitization

LanceDB table names use `/` for hierarchy (e.g. `coder/index/chunks`)
but Lance only allows `[A-Za-z0-9_\-\.]` in identifiers. The
`LanceStore` impl sanitizes `/ → __sep__` on every name boundary and
reverses it in `tables()`, so consumers see the original names. If
you ever browse the on-disk `~/.kludge/lance/` directly, that's why
the `.lance` dirs are spelled `coder__sep__index__sep__chunks.lance`.

## Maintenance (`kludge db`, the DB tab)

`KvStore` has default-implemented maintenance methods (so the legacy
sled store and test fakes get sane behaviour) that `LanceStore`
overrides: `tables_with_stats()` -> `TableStats { name, rows,
bytes_on_disk }` (every file under `<root>/<sanitized>.lance`, old
versions included), `delete_row(table, key)` (a KV table's `key` as a
blob literal, a vector table's `id` as a string - picked from the
schema; returns rows deleted), `delete_where_prefix(table, prefix)`
(scans the key column, deletes in `IN (...)` chunks of 500 - one
version per chunk), `drop_table` (`Connection::drop_table`: the
directory goes), `compact(table)` -> `CompactReport` and
`compact_all()`, `orphans()` / `vacuum_orphans()` (`*.lance` dirs whose
`_versions/` has no `.manifest`; LanceDB's listing database *is* the
directory listing, so a dir without a manifest is the only kind of
orphan there is).

**Why compaction matters.** A Lance write never rewrites a file: every
`put` (a merge-insert) and `delete` is a new version, and the old
versions keep their files. `compact` runs `Table::optimize(Compact {
CompactionOptions::default() })` (merges small fragments, materialises
deletions) then `optimize(Prune { older_than: Duration::zero(),
delete_unverified: false })` (drops every version but the latest;
unreferenced files younger than 7 days are kept in case a write is in
flight). Measured in `lance_store::tests`: 40 x 4 KiB puts then all
deleted: 277 594 -> 1 332 bytes, 42 versions pruned; 20 of 40 deleted:
278 537 -> 86 593, 20 fragments -> 1. Deletes alone free nothing
(asserted). Callers guard the protected tables (`config/docs`,
`env/profiles`); the store doesn't.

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
- `coder/index/chunks` (vector), `coder/index/meta`
- `notes/items` (vector; the name is `NOTES_TABLE` here so the DB view
  can refuse to edit its rows without depending on the Notes crate)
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
  `[manual]` rows only (AWS caches come from ElastiCache discovery and
  the profile key `ELASTICACHE_CACHES`) plus the one-time conversion
  marker row `valkey_aws_converted_v1` (`{"marker": 1}`; not a
  connection, skipped by `ConnStore::list`).
- `cloud/valkey_aws` (the Cloud tab's ElastiCache discovery cache,
  `kludge_tab_cloud::hub::AwsLists`): one JSON row per `list|<profile>|
  <credential-inputs hash>|<region>`, value `{v: 1, at (unix s), caches:
  [{name, host, port, serverless, engine, status, user_groups,
  cluster_mode, auth_token, transit_encryption}], users: [{id, name,
  auth, status, groups}]}` - what `DescribeServerlessCaches` /
  `DescribeReplicationGroups` / `DescribeUsers` listed, reused for 24 h
  and shown (with its age) when a refresh fails. No secret, so not
  masked; dropping it only costs one discovery. This crate owns only the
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

The DB tab discovers these via `KvStore::tables()` so anything new
shows up automatically.

## Adding dependencies

When adding a dep that the LanceDB-via-arrow stack already pulls in
(anything in the `arrow-*` / `tokio` / `serde` families), check the
version actually used by lancedb first — mismatched arrow versions
silently break `Scannable` blanket impls.
