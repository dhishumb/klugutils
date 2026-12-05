//! The store: one SQLite file (`~/.kludge/kludge.db`) behind
//! [`KvStore`], [`VectorStore`] and [`TextSearch`].
//!
//! Schema (version 1, in `meta.schema_version`):
//!
//! ```sql
//! meta(key TEXT PRIMARY KEY, value TEXT)            -- schema version, migration record
//! kv(tbl TEXT, key BLOB, value BLOB,
//!    PRIMARY KEY(tbl, key)) WITHOUT ROWID          -- every KV table is a `tbl` value
//! kv_tables(tbl TEXT PRIMARY KEY)                  -- KV tables that exist (empty ones too)
//! vec_dims(tbl TEXT PRIMARY KEY, dim INTEGER,      -- one row per vector table: its
//!          vt TEXT UNIQUE)                         --   dimension and its vec0 table
//! vec_meta(rid INTEGER PRIMARY KEY, tbl TEXT,      -- a vector row's id and payload;
//!          id TEXT, payload TEXT, UNIQUE(tbl, id)) --   `rid` is its rowid in `vt`
//! vec_<name> USING vec0(embedding float[DIM] distance_metric=cosine)
//! fts_rows / fts_notes / fts_http_history           -- see `fts.rs`
//! ```
//!
//! WAL journal, `synchronous=NORMAL`, `busy_timeout` 5 s, `secure_delete`
//! on (a deleted secret is overwritten, not left in a free page) and
//! `auto_vacuum=INCREMENTAL` (so `compact` can hand free pages back
//! without rewriting the file). Writes are serialized through one
//! connection, each in an `IMMEDIATE` transaction; reads go to a small
//! pool of others (WAL readers never block the writer or each other).
//! Another process (a CLI command while the server runs) opens the same
//! file and the busy timeout orders the two.
//!
//! Since 7.0 the file is SQLCipher 4: every connection's first statement
//! is `PRAGMA key = "x'<64 hex>'"` (the key from `crate::key`; a
//! plaintext 6.x file is converted first, `encrypt_migration`). WAL
//! frames are encrypted too. `open_in_memory` takes no key.
//!
//! Vectors are stored as given (little-endian `f32`); vec0's cosine
//! metric normalizes for the search, so [`SearchHit::distance`] is the
//! cosine distance (`1 - cos`), as the callers expect, and a stored row
//! reads back bit for bit.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, Once};
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

use crate::encrypt_migration::apply_key;
use crate::fts;
use crate::key::DbKey;
use crate::traits::{
    CompactReport, KvStore, Replaced, SearchHit, StorageResult, TableStats, TextHit, TextSearch,
    VectorRow, VectorStore,
};
use crate::vec_meta::{REEMBED_TABLE, VEC_META_TABLE, VecIdentity};

/// `meta.schema_version` this build writes.
pub const SCHEMA_VERSION: &str = "1";

/// Reader connections in the pool (the writer is one more).
const READERS: usize = 3;

/// The most rows vec0 returns from one KNN query.
const KNN_MAX: usize = 4096;

/// The database file: `$KLUDGE_DB_PATH`, else `kludge.db` in
/// [`default_data_dir`].
pub fn default_db_path() -> PathBuf {
    if let Ok(p) = std::env::var("KLUDGE_DB_PATH")
        && !p.is_empty()
    {
        return PathBuf::from(p);
    }
    default_data_dir().join("kludge.db")
}

/// Kludge's data dir (klug-paths): `~/.klugutils/data/kludge`
/// (`$KLUG_HOME/data/kludge`), whether or not it exists yet (`~` = `$HOME`
/// when not empty, else the password database's home); `./.kludge` with
/// no home at all. Never the old `~/.kludge`. `$KLUDGE_DB_PATH` moves only
/// the store, not this.
pub fn default_data_dir() -> PathBuf {
    klug_paths::data_dir(klug_paths::Product::Kludge).unwrap_or_else(|| PathBuf::from(".kludge"))
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// `PRAGMA cipher_memory_security` (SQLCipher zeroes and locks the
/// memory it frees). Decided by `measure_encryption_cost`; see the
/// CHANGELOG's 7.0.0 numbers. In SQLCipher 4.6 it is process-wide and
/// can only be switched on, so OFF means the pragma is never sent.
pub(crate) const CIPHER_MEMORY_SECURITY: bool = false;

/// Make vec0 available to every connection this process opens.
pub(crate) fn register_vec() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // SAFETY: `sqlite3_vec_init` is the extension's entry point with
        // the signature `sqlite3_auto_extension` expects; it is linked
        // statically (sqlite-vec builds it with SQLITE_CORE).
        unsafe {
            rusqlite::ffi::sqlite3_auto_extension(Some(std::mem::transmute::<
                *const (),
                unsafe extern "C" fn(
                    *mut rusqlite::ffi::sqlite3,
                    *mut *mut std::os::raw::c_char,
                    *const rusqlite::ffi::sqlite3_api_routines,
                ) -> std::os::raw::c_int,
            >(
                sqlite_vec::sqlite3_vec_init as *const (),
            )));
        }
    });
}

fn sql_err(what: &str) -> impl Fn(rusqlite::Error) -> String + '_ {
    move |e| format!("sqlite {what}: {e}")
}

/// The file holds profiles' secrets and the Cloud tab's temporary
/// credentials: owner-only. Created `0600`, an existing looser file
/// tightened (best effort).
#[cfg(unix)]
fn restrict_file(path: &Path) {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    if !path.exists() {
        let _ = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path);
    }
    if let Ok(m) = std::fs::metadata(path)
        && m.permissions().mode() & 0o077 != 0
    {
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
}

#[cfg(not(unix))]
fn restrict_file(_path: &Path) {}

/// Each connection's page cache, KiB (`PRAGMA cache_size = -N`). SQLite's
/// default is 2 MiB; under SQLCipher a page read from outside the cache
/// is decrypted and HMAC-checked again, and a vec0 KNN reads the whole
/// vector table (10,000 384-dim rows: ~15 MB), so a cache smaller than
/// the working set re-decrypts it on every query (measured in
/// `measure_encryption_cost`: KNN ~8x slower than plaintext at 2 MiB).
/// The cache holds only pages read, so a small store costs little.
pub(crate) static CACHE_KIB: std::sync::atomic::AtomicI64 =
    std::sync::atomic::AtomicI64::new(65_536);

fn configure(conn: &Connection) -> rusqlite::Result<()> {
    conn.busy_timeout(Duration::from_secs(5))?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "foreign_keys", "OFF")?;
    conn.pragma_update(None, "secure_delete", "ON")?;
    conn.pragma_update(None, "cache_size", -CACHE_KIB.load(Ordering::Relaxed))?;
    Ok(())
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS kv(
    tbl TEXT NOT NULL,
    key BLOB NOT NULL,
    value BLOB NOT NULL,
    PRIMARY KEY(tbl, key)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS kv_tables(tbl TEXT PRIMARY KEY) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS vec_dims(
    tbl TEXT PRIMARY KEY,
    dim INTEGER NOT NULL,
    vt TEXT NOT NULL UNIQUE
);
CREATE TABLE IF NOT EXISTS vec_meta(
    rid INTEGER PRIMARY KEY,
    tbl TEXT NOT NULL,
    id TEXT NOT NULL,
    payload TEXT NOT NULL,
    UNIQUE(tbl, id)
);
";

/// SQLite-backed [`KvStore`] + [`VectorStore`] + [`TextSearch`].
pub struct SqliteStore {
    /// `None` for an in-memory store.
    path: Option<PathBuf>,
    writer: Mutex<Connection>,
    readers: Vec<Mutex<Connection>>,
    next_reader: AtomicUsize,
    /// Vector tables a conversion holds: table -> what a search answers
    /// meanwhile ([`VectorStore::set_busy`]). Per store, never global.
    busy: Mutex<HashMap<String, String>>,
}

/// A connection to `path`, keyed first when `key` is given.
fn connect(
    path: &Path,
    flags: Option<rusqlite::OpenFlags>,
    key: Option<&DbKey>,
    memory_security: bool,
) -> StorageResult<Connection> {
    let c = match flags {
        Some(f) => Connection::open_with_flags(path, f),
        None => Connection::open(path),
    }
    .map_err(|e| format!("sqlite: open {}: {e}", path.display()))?;
    if let Some(k) = key {
        apply_key(&c, k).map_err(sql_err("key"))?;
        if memory_security {
            c.execute_batch("PRAGMA cipher_memory_security = ON;")
                .map_err(sql_err("cipher_memory_security"))?;
        }
    }
    Ok(c)
}

fn create_parent(path: &Path) -> StorageResult<()> {
    if let Some(dir) = path.parent()
        && !dir.as_os_str().is_empty()
    {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("sqlite: create {}: {e}", dir.display()))?;
    }
    Ok(())
}

impl SqliteStore {
    /// Open (or create) the store at `path`, its directory included: the
    /// key from this process's provider (`crate::key::provider`), a
    /// plaintext file encrypted first (`encrypt_migration::prepare`).
    pub fn open(path: impl Into<PathBuf>) -> StorageResult<Self> {
        let path = path.into();
        create_parent(&path)?;
        let key = crate::opening::resolve_key(&path)?;
        Self::open_keyed(path, &key)
    }

    /// Open (or create) the encrypted store at `path` with `key`.
    pub fn open_keyed(path: impl Into<PathBuf>, key: &DbKey) -> StorageResult<Self> {
        Self::open_with(path.into(), Some(key), CIPHER_MEMORY_SECURITY)
    }

    /// The opener under both: `key: None` is a plaintext SQLite file
    /// (tests' 6.x fixtures, the bench's baseline).
    pub(crate) fn open_with(
        path: PathBuf,
        key: Option<&DbKey>,
        memory_security: bool,
    ) -> StorageResult<Self> {
        register_vec();
        create_parent(&path)?;
        restrict_file(&path);
        let writer = connect(&path, None, key, memory_security)?;
        // Only takes effect on a database with no tables yet.
        writer
            .pragma_update(None, "auto_vacuum", "INCREMENTAL")
            .map_err(sql_err("auto_vacuum"))?;
        writer
            .pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get::<_, String>(0))
            .map_err(sql_err("journal_mode"))?;
        configure(&writer).map_err(sql_err("configure"))?;
        init_schema(&writer)?;
        let mut readers = Vec::with_capacity(READERS);
        for _ in 0..READERS {
            let c = connect(&path, None, key, memory_security)?;
            configure(&c).map_err(sql_err("configure reader"))?;
            c.pragma_update(None, "query_only", "ON")
                .map_err(sql_err("query_only"))?;
            readers.push(Mutex::new(c));
        }
        Ok(Self {
            path: Some(path),
            writer: Mutex::new(writer),
            readers,
            next_reader: AtomicUsize::new(0),
            busy: Mutex::new(HashMap::new()),
        })
    }

    /// Open an existing database file for reading only: one `query_only`
    /// connection, no schema work, nothing created (a missing file is an
    /// error, not a new store). Every write fails. Shell completion
    /// (`kludge __complete`) reads through it.
    ///
    /// The key comes as for [`open`](Self::open), and a plaintext file is
    /// encrypted first: a one-time conversion, not a write to the data.
    pub fn open_read_only(path: impl Into<PathBuf>) -> StorageResult<Self> {
        let path = path.into();
        if !path.is_file() {
            return Err(format!(
                "sqlite: open {}: unable to open database file",
                path.display()
            ));
        }
        let key = crate::opening::resolve_key(&path)?;
        Self::open_read_only_keyed(path, &key)
    }

    /// [`open_read_only`](Self::open_read_only) with `key`.
    pub fn open_read_only_keyed(path: impl Into<PathBuf>, key: &DbKey) -> StorageResult<Self> {
        use rusqlite::OpenFlags;
        register_vec();
        let path = path.into();
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_URI;
        let conn = connect(&path, Some(flags), Some(key), CIPHER_MEMORY_SECURITY)?;
        conn.busy_timeout(Duration::from_secs(5))
            .map_err(sql_err("busy_timeout"))?;
        conn.pragma_update(None, "query_only", "ON")
            .map_err(sql_err("query_only"))?;
        Ok(Self {
            path: Some(path),
            writer: Mutex::new(conn),
            readers: Vec::new(),
            next_reader: AtomicUsize::new(0),
            busy: Mutex::new(HashMap::new()),
        })
    }

    /// A private in-memory store (one connection): tests, and the
    /// migrator's `--verify-only`.
    pub fn open_in_memory() -> StorageResult<Self> {
        register_vec();
        let writer = Connection::open_in_memory().map_err(sql_err("open memory"))?;
        configure(&writer).map_err(sql_err("configure"))?;
        init_schema(&writer)?;
        Ok(Self {
            path: None,
            writer: Mutex::new(writer),
            readers: Vec::new(),
            next_reader: AtomicUsize::new(0),
            busy: Mutex::new(HashMap::new()),
        })
    }

    /// Open [`default_db_path`]. Prefer `kludge_storage::open()`, which
    /// hands out the trait handles too.
    pub fn open_default() -> StorageResult<Self> {
        Self::open(default_db_path())
    }

    /// The database file (`None` in memory).
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// `PRAGMA cipher_version` (`4.19.0 community`); `None` for a
    /// connection SQLCipher does not answer.
    pub fn cipher_version(&self) -> Option<String> {
        self.read(|c| {
            c.query_row("PRAGMA cipher_version", [], |r| r.get::<_, String>(0))
                .optional()
                .map_err(sql_err("cipher_version"))
        })
        .ok()
        .flatten()
    }

    /// `kludge db list`'s line: `store: encrypted (SQLCipher <ver>, key:
    /// Keychain dev.dhishumb.kludge/<account>)` (`key: test key` under a
    /// debug test key).
    pub fn encryption_line(&self) -> String {
        let ver = self.cipher_version().unwrap_or_else(|| "?".into());
        let key = match &self.path {
            Some(p) => crate::key::provider().describe(&crate::key::account_for(p)),
            None => "none (in memory)".into(),
        };
        format!("store: encrypted (SQLCipher {ver}, key: {key})")
    }

    /// Bytes of the database file and its write-ahead log.
    pub fn size_on_disk(&self) -> u64 {
        let Some(p) = &self.path else { return 0 };
        let len = |p: &Path| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
        let mut wal = p.clone().into_os_string();
        wal.push("-wal");
        len(p) + len(Path::new(&wal))
    }

    fn reader(&self) -> MutexGuard<'_, Connection> {
        if self.readers.is_empty() {
            return lock(&self.writer);
        }
        let n = self.readers.len();
        let start = self.next_reader.fetch_add(1, Ordering::Relaxed);
        for i in 0..n {
            if let Ok(g) = self.readers[(start + i) % n].try_lock() {
                return g;
            }
        }
        lock(&self.readers[start % n])
    }

    /// Run `f` in one `IMMEDIATE` transaction on the writer; commit on
    /// `Ok`, roll back on `Err`.
    pub(crate) fn write<T>(
        &self,
        f: impl FnOnce(&Connection) -> StorageResult<T>,
    ) -> StorageResult<T> {
        let mut g = lock(&self.writer);
        let tx = g
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_err("begin"))?;
        let out = f(&tx)?;
        tx.commit().map_err(sql_err("commit"))?;
        Ok(out)
    }

    fn read<T>(&self, f: impl FnOnce(&Connection) -> StorageResult<T>) -> StorageResult<T> {
        let g = self.reader();
        f(&g)
    }

    /// A `meta` value.
    pub fn meta_get(&self, key: &str) -> StorageResult<Option<String>> {
        self.read(|c| {
            c.query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
                .optional()
                .map_err(sql_err("meta"))
        })
    }

    /// Set a `meta` value.
    pub fn meta_set(&self, key: &str, value: &str) -> StorageResult<()> {
        self.write(|c| meta_put(c, key, value))
    }

    /// Fold the write-ahead log into the file and truncate it.
    pub fn checkpoint(&self) -> StorageResult<()> {
        lock(&self.writer)
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
            .map_err(sql_err("checkpoint"))
    }

    /// Rewrite the whole file without its free pages (`VACUUM`), then
    /// checkpoint. Returns the size before and after.
    pub fn vacuum(&self) -> StorageResult<(u64, u64)> {
        let before = self.size_on_disk();
        {
            let g = lock(&self.writer);
            g.execute_batch("VACUUM;").map_err(sql_err("vacuum"))?;
            g.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
                .map_err(sql_err("checkpoint"))?;
        }
        Ok((before, self.size_on_disk()))
    }

    /// Whether `table` is a vector table.
    pub fn is_vector_table(&self, table: &str) -> StorageResult<bool> {
        self.read(|c| Ok(vec_info(c, table)?.is_some()))
    }

    /// Every row of vector table `table` as stored: `(id, embedding,
    /// payload text)`, in insertion order. The migrator's read-back.
    pub fn vector_rows_raw(&self, table: &str) -> StorageResult<Vec<(String, Vec<f32>, String)>> {
        self.read(|c| {
            let Some((_, vt)) = vec_info(c, table)? else {
                return Ok(Vec::new());
            };
            let sql = format!(
                "SELECT m.id, v.embedding, m.payload FROM vec_meta m JOIN {vt} v ON v.rowid = m.rid
                 WHERE m.tbl = ?1 ORDER BY m.rid"
            );
            let mut stmt = c.prepare(&sql).map_err(sql_err("vector rows"))?;
            let rows = stmt
                .query_map([table], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Vec<u8>>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                })
                .map_err(sql_err("vector rows"))?;
            let mut out = Vec::new();
            for row in rows {
                let (id, blob, payload) = row.map_err(sql_err("vector rows"))?;
                out.push((id, blob_f32(&blob), payload));
            }
            Ok(out)
        })
    }

    /// Write many KV rows of `table` in one transaction.
    pub fn put_many(&self, table: &str, rows: &[(Vec<u8>, Vec<u8>)]) -> StorageResult<()> {
        self.write(|c| {
            for (k, v) in rows {
                kv_put(c, table, k, v)?;
            }
            Ok(())
        })
    }

    /// Re-derive the full-text indexes from their tables.
    pub fn rebuild_text_indexes(&self) -> StorageResult<()> {
        self.write(|c| {
            fts::rebuild(c)?;
            meta_put(c, "fts_version", fts::FTS_VERSION)
        })
    }
}

fn init_schema(c: &Connection) -> StorageResult<()> {
    c.execute_batch(SCHEMA).map_err(sql_err("schema"))?;
    c.execute_batch(&fts::schema_sql())
        .map_err(sql_err("fts schema"))?;
    c.execute(
        "INSERT OR IGNORE INTO meta(key, value) VALUES ('schema_version', ?1)",
        [SCHEMA_VERSION],
    )
    .map_err(sql_err("meta"))?;
    let fts_v: Option<String> = c
        .query_row(
            "SELECT value FROM meta WHERE key = 'fts_version'",
            [],
            |r| r.get(0),
        )
        .optional()
        .map_err(sql_err("meta"))?;
    if fts_v.as_deref() != Some(fts::FTS_VERSION) {
        c.execute_batch("BEGIN IMMEDIATE;")
            .map_err(sql_err("begin"))?;
        let r = fts::upgrade(c, fts_v.as_deref())
            .and_then(|_| meta_put(c, "fts_version", fts::FTS_VERSION));
        match r {
            Ok(()) => c.execute_batch("COMMIT;").map_err(sql_err("commit"))?,
            Err(e) => {
                let _ = c.execute_batch("ROLLBACK;");
                return Err(e);
            }
        }
    }
    Ok(())
}

pub(crate) fn meta_put(c: &Connection, key: &str, value: &str) -> StorageResult<()> {
    c.execute(
        "INSERT INTO meta(key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )
    .map(|_| ())
    .map_err(sql_err("meta"))
}

fn f32_blob(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|f| f.to_le_bytes()).collect()
}

fn blob_f32(b: &[u8]) -> Vec<f32> {
    b.as_chunks::<4>()
        .0
        .iter()
        .map(|c| f32::from_le_bytes(*c))
        .collect()
}

/// A vector table's `(dim, vec0 table)`.
fn vec_info(c: &Connection, table: &str) -> StorageResult<Option<(usize, String)>> {
    c.prepare_cached("SELECT dim, vt FROM vec_dims WHERE tbl = ?1")
        .and_then(|mut s| {
            s.query_row([table], |r| Ok((r.get::<_, i64>(0)? as usize, r.get(1)?)))
                .optional()
        })
        .map_err(sql_err("vec_dims"))
}

fn kv_exists(c: &Connection, table: &str) -> StorageResult<bool> {
    c.prepare_cached("SELECT 1 FROM kv_tables WHERE tbl = ?1")
        .and_then(|mut s| s.exists([table]))
        .map_err(sql_err("kv_tables"))
}

/// Create vector table `table` of `dim` (no-op when it exists with that
/// dim; an error with another).
pub(crate) fn ensure_vec(c: &Connection, table: &str, dim: usize) -> StorageResult<String> {
    if let Some((d, vt)) = vec_info(c, table)? {
        if d != dim {
            return Err(format!(
                "sqlite: vector table `{table}` holds {d}-dim embeddings, not {dim}"
            ));
        }
        return Ok(vt);
    }
    if dim == 0 {
        return Err(format!("sqlite: vector table `{table}`: empty embedding"));
    }
    if kv_exists(c, table)? {
        return Err(format!("sqlite: `{table}` is a KV table"));
    }
    let base: String = format!(
        "vec_{}",
        table
            .chars()
            .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' })
            .collect::<String>()
    );
    let taken = |name: &str| -> StorageResult<bool> {
        c.query_row(
            "SELECT 1 FROM sqlite_master WHERE name = ?1 UNION SELECT 1 FROM vec_dims WHERE vt = ?1",
            [name],
            |_| Ok(()),
        )
        .optional()
        .map(|o| o.is_some())
        .map_err(sql_err("vec name"))
    };
    let mut vt = base.clone();
    let mut n = 2;
    while taken(&vt)? {
        vt = format!("{base}_{n}");
        n += 1;
    }
    c.execute_batch(&format!(
        "CREATE VIRTUAL TABLE {vt} USING vec0(embedding float[{dim}] distance_metric=cosine);"
    ))
    .map_err(sql_err("create vec0"))?;
    c.execute(
        "INSERT INTO vec_dims(tbl, dim, vt) VALUES (?1, ?2, ?3)",
        params![table, dim as i64, vt],
    )
    .map_err(sql_err("vec_dims"))?;
    Ok(vt)
}

/// Write one KV row (and keep a full-text index that follows `table`
/// in step).
pub(crate) fn kv_put(c: &Connection, table: &str, key: &[u8], value: &[u8]) -> StorageResult<()> {
    if vec_info(c, table)?.is_some() {
        return Err(format!("sqlite put: `{table}` is a vector table"));
    }
    c.prepare_cached("INSERT OR IGNORE INTO kv_tables(tbl) VALUES (?1)")
        .and_then(|mut s| s.execute([table]))
        .map_err(sql_err("kv_tables"))?;
    c.prepare_cached(
        "INSERT INTO kv(tbl, key, value) VALUES (?1, ?2, ?3)
         ON CONFLICT(tbl, key) DO UPDATE SET value = excluded.value",
    )
    .and_then(|mut s| s.execute(params![table, key, value]))
    .map_err(sql_err("put"))?;
    fts::on_kv_put(c, table, key, value)
}

fn kv_delete(c: &Connection, table: &str, key: &[u8]) -> StorageResult<usize> {
    let n = c
        .prepare_cached("DELETE FROM kv WHERE tbl = ?1 AND key = ?2")
        .and_then(|mut s| s.execute(params![table, key]))
        .map_err(sql_err("delete"))?;
    if n > 0 {
        fts::on_kv_delete(c, table, key)?;
    }
    Ok(n)
}

/// Upsert vector rows given as `(id, embedding, payload text)`.
pub(crate) fn vec_upsert_raw(
    c: &Connection,
    table: &str,
    rows: &[(&str, &[f32], &str)],
) -> StorageResult<()> {
    let Some((_, emb, _)) = rows.first() else {
        return Ok(());
    };
    let dim = emb.len();
    for (_, e, _) in rows {
        if e.len() != dim {
            return Err(format!(
                "sqlite upsert: dim mismatch in batch (expected {dim}, got {})",
                e.len()
            ));
        }
    }
    let vt = ensure_vec(c, table, dim)?;
    let ins_vec = format!("INSERT INTO {vt}(rowid, embedding) VALUES (?1, ?2)");
    let del_vec = format!("DELETE FROM {vt} WHERE rowid = ?1");
    for (id, e, payload) in rows {
        let rid: Option<i64> = c
            .prepare_cached("SELECT rid FROM vec_meta WHERE tbl = ?1 AND id = ?2")
            .and_then(|mut s| s.query_row(params![table, id], |r| r.get(0)).optional())
            .map_err(sql_err("vec_meta"))?;
        let rid = match rid {
            Some(rid) => {
                c.prepare_cached("UPDATE vec_meta SET payload = ?2 WHERE rid = ?1")
                    .and_then(|mut s| s.execute(params![rid, payload]))
                    .map_err(sql_err("vec_meta"))?;
                c.prepare_cached(&del_vec)
                    .and_then(|mut s| s.execute([rid]))
                    .map_err(sql_err("vec0 delete"))?;
                rid
            }
            None => {
                c.prepare_cached("INSERT INTO vec_meta(tbl, id, payload) VALUES (?1, ?2, ?3)")
                    .and_then(|mut s| s.execute(params![table, id, payload]))
                    .map_err(sql_err("vec_meta"))?;
                c.last_insert_rowid()
            }
        };
        c.prepare_cached(&ins_vec)
            .and_then(|mut s| s.execute(params![rid, f32_blob(e)]))
            .map_err(sql_err("vec0 insert"))?;
        fts::on_vec_upsert(c, table, id, payload)?;
    }
    Ok(())
}

fn vec_delete(c: &Connection, table: &str, ids: &[String]) -> StorageResult<usize> {
    let Some((_, vt)) = vec_info(c, table)? else {
        return Ok(0);
    };
    let del_vec = format!("DELETE FROM {vt} WHERE rowid = ?1");
    let mut n = 0;
    for id in ids {
        let rid: Option<i64> = c
            .prepare_cached("SELECT rid FROM vec_meta WHERE tbl = ?1 AND id = ?2")
            .and_then(|mut s| s.query_row(params![table, id], |r| r.get(0)).optional())
            .map_err(sql_err("vec_meta"))?;
        let Some(rid) = rid else { continue };
        c.prepare_cached(&del_vec)
            .and_then(|mut s| s.execute([rid]))
            .map_err(sql_err("vec0 delete"))?;
        c.prepare_cached("DELETE FROM vec_meta WHERE rid = ?1")
            .and_then(|mut s| s.execute([rid]))
            .map_err(sql_err("vec_meta"))?;
        fts::on_vec_delete(c, table, id)?;
        n += 1;
    }
    Ok(n)
}

fn table_clear(c: &Connection, table: &str) -> StorageResult<()> {
    if let Some((_, vt)) = vec_info(c, table)? {
        c.execute_batch(&format!("DELETE FROM {vt};"))
            .map_err(sql_err("vec0 clear"))?;
        c.execute("DELETE FROM vec_meta WHERE tbl = ?1", [table])
            .map_err(sql_err("vec_meta"))?;
        // No vectors, no embedder: the next writer records its own (and
        // no rebuild is in progress any more).
        kv_delete(c, VEC_META_TABLE, table.as_bytes())?;
        kv_delete(c, REEMBED_TABLE, table.as_bytes())?;
    } else {
        c.execute("DELETE FROM kv WHERE tbl = ?1", [table])
            .map_err(sql_err("clear"))?;
    }
    fts::on_clear(c, table)
}

fn table_drop(c: &Connection, table: &str) -> StorageResult<()> {
    if let Some((_, vt)) = vec_info(c, table)? {
        table_clear(c, table)?;
        c.execute_batch(&format!("DROP TABLE {vt};"))
            .map_err(sql_err("drop vec0"))?;
        c.execute("DELETE FROM vec_dims WHERE tbl = ?1", [table])
            .map_err(sql_err("vec_dims"))?;
        return Ok(());
    }
    if !kv_exists(c, table)? {
        return Err(format!("no table `{table}`"));
    }
    table_clear(c, table)?;
    c.execute("DELETE FROM kv_tables WHERE tbl = ?1", [table])
        .map_err(sql_err("kv_tables"))?;
    Ok(())
}

/// The smallest byte string greater than every string starting with
/// `prefix` (`None` when there is none: empty, or all `0xff`).
fn prefix_successor(prefix: &[u8]) -> Option<Vec<u8>> {
    let mut u = prefix.to_vec();
    while let Some(last) = u.pop() {
        if last < 0xff {
            u.push(last + 1);
            return Some(u);
        }
    }
    None
}

fn clamp(n: usize) -> i64 {
    n.min(i64::MAX as usize) as i64
}

fn freelist(c: &Connection) -> (i64, i64) {
    let q = |p: &str| c.query_row(p, [], |r| r.get::<_, i64>(0)).unwrap_or(0);
    (q("PRAGMA freelist_count"), q("PRAGMA page_size"))
}

// -----------------------------------------------------------------
// KvStore
// -----------------------------------------------------------------

impl KvStore for SqliteStore {
    fn get(&self, table: &str, key: &[u8]) -> StorageResult<Option<Vec<u8>>> {
        self.read(|c| {
            if vec_info(c, table)?.is_some() {
                let Ok(id) = std::str::from_utf8(key) else {
                    return Ok(None);
                };
                return c
                    .prepare_cached("SELECT payload FROM vec_meta WHERE tbl = ?1 AND id = ?2")
                    .and_then(|mut s| {
                        s.query_row(params![table, id], |r| r.get::<_, String>(0))
                            .optional()
                    })
                    .map(|o| o.map(String::into_bytes))
                    .map_err(sql_err("get"));
            }
            c.prepare_cached("SELECT value FROM kv WHERE tbl = ?1 AND key = ?2")
                .and_then(|mut s| s.query_row(params![table, key], |r| r.get(0)).optional())
                .map_err(sql_err("get"))
        })
    }

    fn put(&self, table: &str, key: &[u8], value: &[u8]) -> StorageResult<()> {
        self.write(|c| kv_put(c, table, key, value))
    }

    fn delete(&self, table: &str, key: &[u8]) -> StorageResult<()> {
        self.delete_row(table, key).map(|_| ())
    }

    fn iter(
        &self,
        table: &str,
        skip: usize,
        limit: usize,
    ) -> StorageResult<Vec<(Vec<u8>, Vec<u8>)>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        self.read(|c| {
            let sql = if vec_info(c, table)?.is_some() {
                "SELECT CAST(id AS BLOB), CAST(payload AS BLOB) FROM vec_meta WHERE tbl = ?1
                 ORDER BY rid LIMIT ?2 OFFSET ?3"
            } else {
                "SELECT key, value FROM kv WHERE tbl = ?1 ORDER BY key LIMIT ?2 OFFSET ?3"
            };
            let mut stmt = c.prepare_cached(sql).map_err(sql_err("iter"))?;
            let rows = stmt
                .query_map(params![table, clamp(limit), clamp(skip)], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .map_err(sql_err("iter"))?;
            rows.collect::<Result<Vec<_>, _>>().map_err(sql_err("iter"))
        })
    }

    fn iter_keys(&self, table: &str, skip: usize, limit: usize) -> StorageResult<Vec<Vec<u8>>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        self.read(|c| {
            let sql = if vec_info(c, table)?.is_some() {
                "SELECT CAST(id AS BLOB) FROM vec_meta WHERE tbl = ?1 ORDER BY rid LIMIT ?2 OFFSET ?3"
            } else {
                "SELECT key FROM kv WHERE tbl = ?1 ORDER BY key LIMIT ?2 OFFSET ?3"
            };
            let mut stmt = c.prepare_cached(sql).map_err(sql_err("iter_keys"))?;
            let rows = stmt
                .query_map(params![table, clamp(limit), clamp(skip)], |r| r.get(0))
                .map_err(sql_err("iter_keys"))?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(sql_err("iter_keys"))
        })
    }

    fn len(&self, table: &str) -> StorageResult<usize> {
        self.read(|c| {
            let sql = if vec_info(c, table)?.is_some() {
                "SELECT count(*) FROM vec_meta WHERE tbl = ?1"
            } else {
                "SELECT count(*) FROM kv WHERE tbl = ?1"
            };
            c.prepare_cached(sql)
                .and_then(|mut s| s.query_row([table], |r| r.get::<_, i64>(0)))
                .map(|n| n as usize)
                .map_err(sql_err("len"))
        })
    }

    fn clear(&self, table: &str) -> StorageResult<()> {
        self.write(|c| table_clear(c, table))
    }

    fn tables(&self) -> StorageResult<Vec<String>> {
        self.read(|c| {
            let mut stmt = c
                .prepare_cached(
                    "SELECT tbl FROM kv_tables UNION SELECT tbl FROM vec_dims ORDER BY 1",
                )
                .map_err(sql_err("tables"))?;
            let rows = stmt
                .query_map([], |r| r.get(0))
                .map_err(sql_err("tables"))?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(sql_err("tables"))
        })
    }

    fn flush(&self) -> StorageResult<()> {
        // Every write is a committed transaction.
        Ok(())
    }

    fn tables_with_stats(&self) -> StorageResult<Vec<TableStats>> {
        self.read(|c| {
            let mut out = Vec::new();
            {
                let mut stmt = c
                    .prepare(
                        "SELECT t.tbl, count(k.key), coalesce(sum(length(k.key) + length(k.value)), 0)
                         FROM kv_tables t LEFT JOIN kv k ON k.tbl = t.tbl GROUP BY t.tbl",
                    )
                    .map_err(sql_err("stats"))?;
                let rows = stmt
                    .query_map([], |r| {
                        Ok(TableStats {
                            name: r.get(0)?,
                            rows: r.get::<_, i64>(1)? as usize,
                            bytes_on_disk: Some(r.get::<_, i64>(2)? as u64),
                        })
                    })
                    .map_err(sql_err("stats"))?;
                for r in rows {
                    out.push(r.map_err(sql_err("stats"))?);
                }
            }
            let mut stmt = c
                .prepare(
                    "SELECT d.tbl, d.dim, count(m.rid), coalesce(sum(length(m.payload)), 0)
                     FROM vec_dims d LEFT JOIN vec_meta m ON m.tbl = d.tbl GROUP BY d.tbl",
                )
                .map_err(sql_err("stats"))?;
            let rows = stmt
                .query_map([], |r| {
                    let dim = r.get::<_, i64>(1)? as u64;
                    let n = r.get::<_, i64>(2)? as u64;
                    Ok(TableStats {
                        name: r.get(0)?,
                        rows: n as usize,
                        bytes_on_disk: Some(r.get::<_, i64>(3)? as u64 + n * dim * 4),
                    })
                })
                .map_err(sql_err("stats"))?;
            for r in rows {
                out.push(r.map_err(sql_err("stats"))?);
            }
            out.sort_by(|a, b| a.name.cmp(&b.name));
            Ok(out)
        })
    }

    fn delete_row(&self, table: &str, key: &[u8]) -> StorageResult<usize> {
        self.write(|c| {
            if vec_info(c, table)?.is_some() {
                let id = std::str::from_utf8(key)
                    .map_err(|_| format!("sqlite delete_row: {table}: ids are UTF-8"))?;
                return vec_delete(c, table, &[id.to_string()]);
            }
            kv_delete(c, table, key)
        })
    }

    fn delete_where_prefix(&self, table: &str, prefix: &[u8]) -> StorageResult<usize> {
        self.write(|c| {
            if vec_info(c, table)?.is_some() {
                let mut stmt = c
                    .prepare("SELECT id FROM vec_meta WHERE tbl = ?1")
                    .map_err(sql_err("prefix"))?;
                let ids: Vec<String> = stmt
                    .query_map([table], |r| r.get::<_, String>(0))
                    .map_err(sql_err("prefix"))?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(sql_err("prefix"))?;
                let ids: Vec<String> = ids
                    .into_iter()
                    .filter(|id| id.as_bytes().starts_with(prefix))
                    .collect();
                return vec_delete(c, table, &ids);
            }
            let mut stmt = c
                .prepare("SELECT key FROM kv WHERE tbl = ?1 AND substr(key, 1, ?2) = ?3")
                .map_err(sql_err("prefix"))?;
            let keys: Vec<Vec<u8>> = stmt
                .query_map(params![table, prefix.len() as i64, prefix], |r| r.get(0))
                .map_err(sql_err("prefix"))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(sql_err("prefix"))?;
            let mut n = 0;
            for k in keys {
                n += kv_delete(c, table, &k)?;
            }
            Ok(n)
        })
    }

    fn drop_table(&self, table: &str) -> StorageResult<()> {
        self.write(|c| table_drop(c, table))
    }

    fn iter_prefix(&self, table: &str, prefix: &[u8]) -> StorageResult<Vec<(Vec<u8>, Vec<u8>)>> {
        self.read(|c| {
            if vec_info(c, table)?.is_some() {
                let mut stmt = c
                    .prepare_cached(
                        "SELECT CAST(id AS BLOB), CAST(payload AS BLOB) FROM vec_meta
                         WHERE tbl = ?1 ORDER BY rid",
                    )
                    .map_err(sql_err("iter_prefix"))?;
                let rows = stmt
                    .query_map([table], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get(1)?)))
                    .map_err(sql_err("iter_prefix"))?;
                let mut out = Vec::new();
                for r in rows {
                    let (k, v) = r.map_err(sql_err("iter_prefix"))?;
                    if k.starts_with(prefix) {
                        out.push((k, v));
                    }
                }
                return Ok(out);
            }
            // A key range, so the primary key answers it: every key
            // starting with `prefix` is >= it and < its successor.
            let row = |r: &rusqlite::Row| Ok((r.get(0)?, r.get(1)?));
            let rows: rusqlite::Result<Vec<(Vec<u8>, Vec<u8>)>> = match prefix_successor(prefix) {
                Some(upper) => c
                    .prepare_cached(
                        "SELECT key, value FROM kv WHERE tbl = ?1 AND key >= ?2 AND key < ?3
                         ORDER BY key",
                    )
                    .and_then(|mut s| s.query_map(params![table, prefix, upper], row)?.collect()),
                None => c
                    .prepare_cached(
                        "SELECT key, value FROM kv WHERE tbl = ?1 AND key >= ?2 ORDER BY key",
                    )
                    .and_then(|mut s| s.query_map(params![table, prefix], row)?.collect()),
            };
            rows.map_err(sql_err("iter_prefix"))
        })
    }

    fn put_many(&self, table: &str, rows: &[(Vec<u8>, Vec<u8>)]) -> StorageResult<()> {
        SqliteStore::put_many(self, table, rows)
    }

    fn delete_many(&self, table: &str, keys: &[Vec<u8>]) -> StorageResult<usize> {
        if keys.is_empty() {
            return Ok(0);
        }
        self.write(|c| {
            let mut n = 0;
            for k in keys {
                n += kv_delete(c, table, k)?;
            }
            Ok(n)
        })
    }

    /// Hand the free pages back to the file system
    /// (`PRAGMA incremental_vacuum`) - cheap, no rewrite. The report is
    /// the whole file's (one file holds every table).
    fn compact(&self, table: &str) -> StorageResult<CompactReport> {
        let before = self.size_on_disk();
        let (freed, page) = {
            let g = lock(&self.writer);
            let (free0, page) = freelist(&g);
            // One row per page freed: step it to the end.
            {
                let mut stmt = g
                    .prepare("PRAGMA incremental_vacuum")
                    .map_err(sql_err("compact"))?;
                let mut rows = stmt.query([]).map_err(sql_err("compact"))?;
                while rows.next().map_err(sql_err("compact"))?.is_some() {}
            }
            g.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
                .map_err(sql_err("compact"))?;
            let (free1, _) = freelist(&g);
            ((free0 - free1).max(0) as u64, page as u64)
        };
        Ok(CompactReport {
            table: table.to_string(),
            bytes_before: Some(before),
            bytes_after: Some(self.size_on_disk()),
            fragments_removed: 0,
            fragments_added: 0,
            versions_removed: freed,
            bytes_removed: freed * page,
        })
    }

    /// `VACUUM` (the file rewritten without free pages): one report for
    /// the database.
    fn compact_all(&self) -> StorageResult<Vec<CompactReport>> {
        let free_before = freelist(&lock(&self.writer));
        let (before, after) = self.vacuum()?;
        Ok(vec![CompactReport {
            table: "(database)".into(),
            bytes_before: Some(before),
            bytes_after: Some(after),
            fragments_removed: 0,
            fragments_added: 0,
            versions_removed: free_before.0.max(0) as u64,
            bytes_removed: before.saturating_sub(after),
        }])
    }

    /// vec0 tables no vector table owns, and payload rows of a vector
    /// table that is gone.
    fn orphans(&self) -> StorageResult<Vec<String>> {
        self.read(|c| {
            let mut out = Vec::new();
            let mut stmt = c
                .prepare(
                    "SELECT name FROM sqlite_master WHERE type = 'table'
                     AND sql LIKE 'CREATE VIRTUAL TABLE%vec0%'
                     AND name NOT IN (SELECT vt FROM vec_dims) ORDER BY name",
                )
                .map_err(sql_err("orphans"))?;
            for n in stmt
                .query_map([], |r| r.get::<_, String>(0))
                .map_err(sql_err("orphans"))?
            {
                out.push(n.map_err(sql_err("orphans"))?);
            }
            let mut stmt = c
                .prepare(
                    "SELECT DISTINCT tbl FROM vec_meta WHERE tbl NOT IN (SELECT tbl FROM vec_dims)
                     ORDER BY tbl",
                )
                .map_err(sql_err("orphans"))?;
            for n in stmt
                .query_map([], |r| r.get::<_, String>(0))
                .map_err(sql_err("orphans"))?
            {
                out.push(format!("vec_meta:{}", n.map_err(sql_err("orphans"))?));
            }
            Ok(out)
        })
    }

    fn vacuum_orphans(&self) -> StorageResult<Vec<String>> {
        let names = self.orphans()?;
        self.write(|c| {
            for n in &names {
                match n.strip_prefix("vec_meta:") {
                    Some(t) => {
                        c.execute("DELETE FROM vec_meta WHERE tbl = ?1", [t])
                            .map_err(sql_err("vacuum"))?;
                    }
                    None => {
                        c.execute_batch(&format!("DROP TABLE \"{}\";", n.replace('"', "")))
                            .map_err(sql_err("vacuum"))?;
                    }
                }
            }
            Ok(())
        })?;
        Ok(names)
    }

    fn text_search(&self) -> Option<&dyn TextSearch> {
        Some(self)
    }
}

impl SqliteStore {
    /// The full-text indexes' rows and text bytes (`kludge db list`):
    /// `(name, rows, bytes)`.
    pub fn text_index_stats(&self) -> StorageResult<Vec<(String, usize, u64)>> {
        self.read(|c| {
            fts::SPECS
                .iter()
                .map(|s| fts::stats(c, s).map(|(n, b)| (s.fts.to_string(), n, b)))
                .collect()
        })
    }

    /// Up to `limit` rows of `table` in key order (memcmp), each key
    /// starting with `prefix` and, with `after`, strictly after it - one
    /// page of `kludge db rows`. A vector table's rows are `(id, payload)`
    /// in id order; the embedding is never read.
    pub fn rows_page(
        &self,
        table: &str,
        prefix: &[u8],
        after: Option<&[u8]>,
        limit: usize,
    ) -> StorageResult<Vec<(Vec<u8>, Vec<u8>)>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        // The tighter lower bound (so the key index answers a deep page),
        // and the prefix's upper one.
        let (low, op) = match after {
            Some(a) if a >= prefix => (a, ">"),
            _ => (prefix, ">="),
        };
        let upper = prefix_successor(prefix);
        self.read(|c| {
            let (k, v, from) = if vec_info(c, table)?.is_some() {
                ("CAST(id AS BLOB)", "CAST(payload AS BLOB)", "vec_meta")
            } else {
                ("key", "value", "kv")
            };
            let below = if upper.is_some() {
                format!("AND {k} < ?3")
            } else {
                "AND ?3 IS NULL".into()
            };
            let sql = format!(
                "SELECT {k}, {v} FROM {from} WHERE tbl = ?1 AND {k} {op} ?2 {below}
                 ORDER BY {k} LIMIT ?4"
            );
            let mut stmt = c.prepare_cached(&sql).map_err(sql_err("rows_page"))?;
            let rows = stmt
                .query_map(params![table, low, upper, clamp(limit)], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .map_err(sql_err("rows_page"))?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(sql_err("rows_page"))
        })
    }
}

// -----------------------------------------------------------------
// VectorStore
// -----------------------------------------------------------------

impl VectorStore for SqliteStore {
    fn ensure_vector_table(&self, table: &str, dim: usize) -> StorageResult<()> {
        self.write(|c| ensure_vec(c, table, dim).map(|_| ()))
    }

    fn upsert(&self, table: &str, rows: &[VectorRow]) -> StorageResult<()> {
        if rows.is_empty() {
            return Ok(());
        }
        if rows[0].embedding.is_empty() {
            return Err("sqlite upsert: empty embedding".into());
        }
        let payloads: Vec<String> = rows.iter().map(|r| r.payload.to_string()).collect();
        let raw: Vec<(&str, &[f32], &str)> = rows
            .iter()
            .zip(&payloads)
            .map(|(r, p)| (r.id.as_str(), r.embedding.as_slice(), p.as_str()))
            .collect();
        self.write(|c| vec_upsert_raw(c, table, &raw))
    }

    fn delete(&self, table: &str, ids: &[String]) -> StorageResult<()> {
        if ids.is_empty() {
            return Ok(());
        }
        self.write(|c| vec_delete(c, table, ids).map(|_| ()))
    }

    fn search(&self, table: &str, embedding: &[f32], k: usize) -> StorageResult<Vec<SearchHit>> {
        if let Some(why) = self.busy(table) {
            return Err(why);
        }
        if k == 0 {
            return Ok(Vec::new());
        }
        self.read(|c| {
            let Some((dim, vt)) = vec_info(c, table)? else {
                return Ok(Vec::new());
            };
            if embedding.len() != dim {
                return Err(format!(
                    "sqlite search: `{table}` holds {dim}-dim embeddings, the query has {}",
                    embedding.len()
                ));
            }
            let sql = format!(
                "WITH knn AS (SELECT rowid, distance FROM {vt} WHERE embedding MATCH ?1 AND k = ?2)
                 SELECT m.id, knn.distance, m.payload FROM knn JOIN vec_meta m ON m.rid = knn.rowid
                 ORDER BY knn.distance"
            );
            let mut stmt = c.prepare_cached(&sql).map_err(sql_err("search"))?;
            let rows = stmt
                .query_map(params![f32_blob(embedding), k.min(KNN_MAX) as i64], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, f64>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                })
                .map_err(sql_err("search"))?;
            let mut hits = Vec::new();
            for row in rows {
                let (id, distance, payload) = row.map_err(sql_err("search"))?;
                hits.push(SearchHit {
                    id,
                    distance: distance as f32,
                    payload: serde_json::from_str(&payload).unwrap_or(serde_json::Value::Null),
                });
            }
            Ok(hits)
        })
    }

    fn list(&self, table: &str, limit: usize) -> StorageResult<Vec<(String, serde_json::Value)>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        self.read(|c| {
            let mut stmt = c
                .prepare_cached(
                    "SELECT id, payload FROM vec_meta WHERE tbl = ?1 ORDER BY rid LIMIT ?2",
                )
                .map_err(sql_err("list"))?;
            let rows = stmt
                .query_map(params![table, clamp(limit)], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })
                .map_err(sql_err("list"))?;
            let mut out = Vec::new();
            for row in rows {
                let (id, p) = row.map_err(sql_err("list"))?;
                out.push((
                    id,
                    serde_json::from_str(&p).unwrap_or(serde_json::Value::Null),
                ));
            }
            Ok(out)
        })
    }

    fn count(&self, table: &str) -> StorageResult<usize> {
        <Self as KvStore>::len(self, table)
    }

    fn clear(&self, table: &str) -> StorageResult<()> {
        <Self as KvStore>::clear(self, table)
    }

    fn vector_tables(&self) -> StorageResult<Vec<String>> {
        self.read(|c| {
            let mut stmt = c
                .prepare_cached("SELECT tbl FROM vec_dims ORDER BY tbl")
                .map_err(sql_err("vec_dims"))?;
            let rows = stmt
                .query_map([], |r| r.get::<_, String>(0))
                .map_err(sql_err("vec_dims"))?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(sql_err("vec_dims"))
        })
    }

    fn dim(&self, table: &str) -> StorageResult<Option<usize>> {
        self.read(|c| Ok(vec_info(c, table)?.map(|(d, _)| d)))
    }

    fn replace_vectors(
        &self,
        table: &str,
        identity: &VecIdentity,
        rows: &[VectorRow],
    ) -> StorageResult<Replaced> {
        if identity.dim == 0 {
            return Err(format!("replace_vectors `{table}`: empty embedding"));
        }
        if let Some(r) = rows.iter().find(|r| r.embedding.len() != identity.dim) {
            return Err(format!(
                "replace_vectors `{table}`: `{}` is {}-dim, not {}",
                r.id,
                r.embedding.len(),
                identity.dim
            ));
        }
        let given: HashMap<&str, &VectorRow> = rows.iter().map(|r| (r.id.as_str(), r)).collect();
        self.write(|c| {
            let Some((_, vt)) = vec_info(c, table)? else {
                return Err(format!("no vector table `{table}`"));
            };
            let stored: Vec<(i64, String, String)> = {
                let mut stmt = c
                    .prepare_cached("SELECT rid, id, payload FROM vec_meta WHERE tbl = ?1")
                    .map_err(sql_err("vec_meta"))?;
                let it = stmt
                    .query_map([table], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                    .map_err(sql_err("vec_meta"))?;
                it.collect::<Result<Vec<_>, _>>()
                    .map_err(sql_err("vec_meta"))?
            };
            let stale: Vec<String> = stored
                .iter()
                .filter(|(_, id, payload)| {
                    let now: serde_json::Value =
                        serde_json::from_str(payload).unwrap_or(serde_json::Value::Null);
                    given.get(id.as_str()).is_none_or(|r| r.payload != now)
                })
                .map(|(_, id, _)| id.clone())
                .collect();
            if !stale.is_empty() {
                return Ok(Replaced::Stale(stale));
            }
            // One transaction: the old vec0 table goes, the new one is
            // filled under the same rowids, so `vec_meta` (ids, payloads)
            // and the full-text rows are never touched.
            c.execute_batch(&format!(
                "DROP TABLE {vt};
                 CREATE VIRTUAL TABLE {vt} USING vec0(embedding float[{}] distance_metric=cosine);",
                identity.dim
            ))
            .map_err(sql_err("recreate vec0"))?;
            c.execute(
                "UPDATE vec_dims SET dim = ?2 WHERE tbl = ?1",
                params![table, identity.dim as i64],
            )
            .map_err(sql_err("vec_dims"))?;
            let ins = format!("INSERT INTO {vt}(rowid, embedding) VALUES (?1, ?2)");
            for (rid, id, _) in &stored {
                let row = given[id.as_str()];
                c.prepare_cached(&ins)
                    .and_then(|mut s| s.execute(params![rid, f32_blob(&row.embedding)]))
                    .map_err(sql_err("vec0 insert"))?;
            }
            let bytes = serde_json::to_vec(identity).map_err(|e| e.to_string())?;
            kv_put(c, VEC_META_TABLE, table.as_bytes(), &bytes)?;
            Ok(Replaced::Done(stored.len()))
        })
    }

    fn set_busy(&self, table: &str, why: Option<String>) {
        let mut b = lock(&self.busy);
        match why {
            Some(w) => {
                b.insert(table.to_string(), w);
            }
            None => {
                b.remove(table);
            }
        }
    }

    fn busy(&self, table: &str) -> Option<String> {
        lock(&self.busy).get(table).cloned()
    }
}

// -----------------------------------------------------------------
// TextSearch
// -----------------------------------------------------------------

impl TextSearch for SqliteStore {
    fn text_tables(&self) -> Vec<&'static str> {
        fts::SPECS.iter().map(|s| s.table).collect()
    }

    fn index(&self, table: &str, id: &str, fields: &[(&str, &str)]) -> StorageResult<()> {
        let spec = fts::spec_of(table).ok_or_else(|| format!("no text index on `{table}`"))?;
        self.write(|c| fts::index(c, spec, id, fields, true))
    }

    fn unindex(&self, table: &str, id: &str) -> StorageResult<()> {
        let spec = fts::spec_of(table).ok_or_else(|| format!("no text index on `{table}`"))?;
        self.write(|c| fts::unindex(c, spec, id))
    }

    fn search(&self, table: &str, query: &str, limit: usize) -> StorageResult<Vec<TextHit>> {
        let spec = fts::spec_of(table).ok_or_else(|| format!("no text index on `{table}`"))?;
        self.read(|c| fts::search(c, spec, query, limit, false))
    }

    fn search_any(&self, table: &str, query: &str, limit: usize) -> StorageResult<Vec<TextHit>> {
        let spec = fts::spec_of(table).ok_or_else(|| format!("no text index on `{table}`"))?;
        self.read(|c| fts::search(c, spec, query, limit, true))
    }
}

#[cfg(test)]
mod tests;
