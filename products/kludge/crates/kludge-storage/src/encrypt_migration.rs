//! Before any connection opens the store (7.0): find its key, and turn a
//! plaintext `kludge.db` (6.x) into a SQLCipher one first.
//!
//! [`prepare`] is what every opener runs - the server, the CLI's writers
//! and its read-only peeks (`db rows`, `__complete`, `ask`, `kg
//! search`...) alike: a one-time conversion, and the alternative would
//! be refusing every Pluck call until the server restarts.
//!
//! - **Missing** file: a new store - the key is minted (written to the
//!   provider, read back).
//! - **Plaintext** (the 16-byte header `SQLite format 3\0`):
//!   [`migrate`] - under an exclusive `flock` on `kludge.db.lock`, refused
//!   while an older server holds the store; WAL checkpointed; the key
//!   minted *before* anything is written; `sqlcipher_export` into
//!   `kludge.db.enc-tmp`; that file reopened with the read-back key and
//!   checked (`integrity_check` ok, `cipher_integrity_check` empty, every
//!   table's row count - shadow tables included - equal, one vec0 KNN and
//!   one FTS5 query answering as on the plaintext); fsync; rename over
//!   `kludge.db`; the plaintext's `-wal` / `-shm` and every `lance.bak-*`
//!   directory beside it removed; one count-only line. A crash at any
//!   step leaves the plaintext and the next start retries (a leftover
//!   `enc-tmp` is removed first); a key that cannot be written or read
//!   back leaves the plaintext untouched.
//! - **Encrypted**: the provider's key for the account, proved to open
//!   the file - no item is [`KEY_MISSING`](crate::key::KEY_MISSING), a
//!   key that does not open it [`KEY_WRONG`](crate::key::KEY_WRONG); the
//!   item is never written.

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, OptionalExtension, params};

use crate::key::{
    self, DbKey, KeyProvider, Secret, account_for, data_dir_of, key_missing_line, key_wrong_line,
    mint, older_server_line,
};

/// The first 16 bytes of a plaintext SQLite file.
pub const PLAINTEXT_HEADER: &[u8; 16] = b"SQLite format 3\0";

/// What is at the store's path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileState {
    /// No file, or an empty one.
    Missing,
    /// A plaintext SQLite file (6.x).
    Plaintext,
    /// Anything else: a SQLCipher file.
    Encrypted,
}

/// Read the header of `db`.
pub fn file_state(db: &Path) -> std::io::Result<FileState> {
    let mut f = match File::open(db) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(FileState::Missing),
        Err(e) => return Err(e),
    };
    let mut head = [0u8; 16];
    let mut n = 0;
    while n < head.len() {
        match f.read(&mut head[n..])? {
            0 => break,
            k => n += k,
        }
    }
    Ok(match n {
        0 => FileState::Missing,
        16 if &head == PLAINTEXT_HEADER => FileState::Plaintext,
        _ => FileState::Encrypted,
    })
}

/// A finished migration: the converted file's tables and rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationReport {
    pub tables: usize,
    pub rows: u64,
}

impl MigrationReport {
    /// The one log line (counts only).
    pub fn line(&self) -> String {
        format!(
            "store encrypted: {} tables, {} rows",
            self.tables, self.rows
        )
    }
}

/// Why the store stays closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenRefusal {
    /// One of the pinned lines (`key::KEYCHAIN_UNAVAILABLE`, ...): printed
    /// as is, exit 1.
    Pinned(String),
    /// Anything else (I/O, SQL).
    Failed(String),
}

impl OpenRefusal {
    /// The text.
    pub fn text(&self) -> &str {
        match self {
            Self::Pinned(s) | Self::Failed(s) => s,
        }
    }
}

fn failed(what: &str) -> impl Fn(rusqlite::Error) -> OpenRefusal + '_ {
    move |e| OpenRefusal::Failed(format!("sqlite {what}: {e}"))
}

fn io_failed(what: &str) -> impl Fn(std::io::Error) -> OpenRefusal + '_ {
    move |e| OpenRefusal::Failed(format!("{what}: {e}"))
}

fn unavailable(account: &str) -> impl Fn(key::KeyError) -> OpenRefusal + '_ {
    move |e| OpenRefusal::Pinned(key::refusal_line(&e, account))
}

/// The key to open `db` with, converting a plaintext file first (see the
/// module docs). `older_server` answers the version of an older server
/// that still holds the store, if one runs.
pub fn prepare(
    db: &Path,
    provider: &dyn KeyProvider,
    older_server: &dyn Fn() -> Option<String>,
) -> Result<(DbKey, Option<MigrationReport>), OpenRefusal> {
    let account = account_for(db);
    if let Some(r) = test_key_refusal(provider, &account, db) {
        return Err(r);
    }
    match file_state(db).map_err(io_failed("read the store's header"))? {
        FileState::Missing => {
            let k = mint(provider, &account).map_err(unavailable(&account))?;
            // A blob left beside a store that is gone sealed that store's
            // key: the next opener seals this one.
            crate::recovery::forget(db);
            Ok((k, None))
        }
        FileState::Plaintext => match migrate(db, provider, older_server)? {
            Some((k, r)) => Ok((k, Some(r))),
            // Another process converted it while this one waited.
            None => Ok((existing(db, provider, &account)?, None)),
        },
        FileState::Encrypted => Ok((existing(db, provider, &account)?, None)),
    }
}

/// The public test key never touches the real store (a test, or a debug
/// run with `KLUDGE_TEST_DB_KEY` and no `KLUDGE_DB_PATH`): nothing is
/// read, minted or migrated for [`DEFAULT_ACCOUNT`](crate::key::DEFAULT_ACCOUNT),
/// nor (8.8.0) for a store in the user's real data dir, old or new, that
/// an override (`$KLUDGE_DB_PATH`, `$KLUG_HOME`) gives a hashed account
/// ([`crate::key::is_users_real_dir`]).
pub(crate) fn test_key_refusal(
    provider: &dyn KeyProvider,
    account: &str,
    db: &Path,
) -> Option<OpenRefusal> {
    (provider.is_test_key()
        && (account == crate::key::DEFAULT_ACCOUNT || crate::key::is_users_real_dir(db)))
    .then(|| OpenRefusal::Failed(crate::key::TEST_KEY_REAL_STORE.into()))
}

/// The provider's key for an encrypted store, proved to open it. Never
/// mints, never writes the item.
pub fn existing(
    db: &Path,
    provider: &dyn KeyProvider,
    account: &str,
) -> Result<DbKey, OpenRefusal> {
    let Some(k) = provider.get(account).map_err(unavailable(account))? else {
        return Err(OpenRefusal::Pinned(key_missing_line(account)));
    };
    if !key_opens(db, &k)? {
        return Err(OpenRefusal::Pinned(key_wrong_line(account)));
    }
    Ok(k)
}

/// Make `c` a connection to an encrypted file: its first statement.
pub(crate) fn apply_key(c: &Connection, key: &DbKey) -> rusqlite::Result<()> {
    let stmt = Secret::new(format!("PRAGMA key = \"{}\";", key.raw_literal().as_str()));
    c.execute_batch(stmt.as_str())
}

fn is_not_a_database(e: &rusqlite::Error) -> bool {
    matches!(
        e,
        rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::NotADatabase
    )
}

/// Whether `key` opens the existing file `db`.
pub fn key_opens(db: &Path, key: &DbKey) -> Result<bool, OpenRefusal> {
    crate::sqlite_store::register_vec();
    let c = Connection::open_with_flags(
        db,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(failed("open"))?;
    c.busy_timeout(Duration::from_secs(5))
        .map_err(failed("busy_timeout"))?;
    apply_key(&c, key).map_err(failed("key"))?;
    match c.query_row("SELECT count(*) FROM sqlite_master", [], |r| {
        r.get::<_, i64>(0)
    }) {
        Ok(_) => Ok(true),
        Err(e) if is_not_a_database(&e) => Ok(false),
        Err(e) => Err(OpenRefusal::Failed(format!("sqlite open: {e}"))),
    }
}

/// `db` with `suffix` appended to its file name.
pub fn sibling(db: &Path, suffix: &str) -> PathBuf {
    let mut s = db.as_os_str().to_os_string();
    s.push(suffix);
    PathBuf::from(s)
}

/// Every real table of `schema` (shadow tables included, SQLite's own
/// left out) and its row count.
pub fn table_counts(c: &Connection, schema: &str) -> rusqlite::Result<BTreeMap<String, u64>> {
    let names: Vec<String> = {
        let mut st = c.prepare(&format!(
            "SELECT name FROM \"{schema}\".sqlite_master
             WHERE type = 'table' AND rootpage > 0 AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\'
             ORDER BY name"
        ))?;
        st.query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?
    };
    let mut out = BTreeMap::new();
    for n in names {
        let q = format!(
            "SELECT count(*) FROM \"{schema}\".\"{}\"",
            n.replace('"', "\"\"")
        );
        let rows: i64 = c.query_row(&q, [], |r| r.get(0))?;
        out.insert(n, rows as u64);
    }
    Ok(out)
}

/// `(tables, rows)` of a count map.
pub fn totals(counts: &BTreeMap<String, u64>) -> (usize, u64) {
    (counts.len(), counts.values().sum())
}

/// Create `path` empty and owner-only (`0600`), replacing nothing.
pub(crate) fn create_private(path: &Path) -> std::io::Result<()> {
    let mut o = OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(path).map(|_| ())
}

/// Remove a database file and its journals, if present.
pub(crate) fn remove_db_files(path: &Path) {
    for s in ["", "-wal", "-shm", "-journal"] {
        let _ = std::fs::remove_file(sibling(path, s));
    }
}

/// fsync a file, then its directory.
pub(crate) fn sync_file_and_dir(path: &Path) -> std::io::Result<()> {
    File::open(path)?.sync_all()?;
    if let Some(dir) = path.parent()
        && let Ok(d) = File::open(if dir.as_os_str().is_empty() {
            Path::new(".")
        } else {
            dir
        })
    {
        let _ = d.sync_all();
    }
    Ok(())
}

/// An exclusive `flock` on `<db>.lock`, held while the guard lives.
fn take_lock(db: &Path) -> Result<File, OpenRefusal> {
    let path = sibling(db, ".lock");
    let mut o = OpenOptions::new();
    o.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let f = o
        .open(&path)
        .map_err(io_failed("open the migration lock"))?;
    f.lock().map_err(io_failed("take the migration lock"))?;
    Ok(f)
}

/// Encrypt the plaintext store at `db` in place (module docs, steps
/// 1-9). `None` when it was not plaintext once the lock was held.
pub fn migrate(
    db: &Path,
    provider: &dyn KeyProvider,
    older_server: &dyn Fn() -> Option<String>,
) -> Result<Option<(DbKey, MigrationReport)>, OpenRefusal> {
    migrate_inner(db, provider, older_server, false, false)
}

/// The plaintext copy [`migrate_keeping_rollback`] leaves beside the
/// store (`kludge.db.rollback-6x`).
pub fn rollback_path(db: &Path) -> PathBuf {
    sibling(db, ".rollback-6x")
}

/// [`migrate`], but the plaintext store is renamed aside as
/// [`rollback_path`] (`0600`, complete: checkpointed, its `-wal` /
/// `-shm` removed) instead of deleted, and the `lance.bak-*` dirs stay -
/// so a failed first upgrade can put it back byte for byte (7.1,
/// `kludge db unlock --keep-rollback`). Refused when a rollback copy is
/// there already.
pub fn migrate_keeping_rollback(
    db: &Path,
    provider: &dyn KeyProvider,
    older_server: &dyn Fn() -> Option<String>,
) -> Result<Option<(DbKey, MigrationReport)>, OpenRefusal> {
    let rb = rollback_path(db);
    if std::fs::symlink_metadata(&rb).is_ok() {
        return Err(OpenRefusal::Failed(format!(
            "a rollback copy is there already: {} (kludge db unlock --drop-rollback removes it)",
            rb.display()
        )));
    }
    migrate_inner(db, provider, older_server, false, true)
}

pub(crate) fn migrate_inner(
    db: &Path,
    provider: &dyn KeyProvider,
    older_server: &dyn Fn() -> Option<String>,
    stop_before_rename: bool,
    keep_rollback: bool,
) -> Result<Option<(DbKey, MigrationReport)>, OpenRefusal> {
    // 1-2. Plaintext, under the lock, with no older server holding it.
    let _lock = take_lock(db)?;
    if file_state(db).map_err(io_failed("read the store's header"))? != FileState::Plaintext {
        return Ok(None);
    }
    if let Some(v) = older_server() {
        return Err(OpenRefusal::Pinned(older_server_line(&v)));
    }
    crate::sqlite_store::register_vec();
    let tmp = sibling(db, ".enc-tmp");
    remove_db_files(&tmp);

    // 3. Checkpoint the plaintext; count what it holds.
    let plain = Connection::open_with_flags(
        db,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(failed("open the plaintext store"))?;
    plain
        .busy_timeout(Duration::from_secs(5))
        .map_err(failed("busy_timeout"))?;
    let busy: i64 = plain
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))
        .map_err(failed("checkpoint"))?;
    if busy != 0 {
        return Err(OpenRefusal::Failed(
            "the plaintext store is busy (another process holds it); try again".into(),
        ));
    }
    let before = table_counts(&plain, "main").map_err(failed("count rows"))?;

    // 4. The key, written and read back, before anything is written.
    let account = account_for(db);
    let key = mint(provider, &account).map_err(unavailable(&account))?;

    // 5. Export into the temp file.
    let result = export_and_verify(&plain, &tmp, &key, &before);
    drop(plain);
    if let Err(e) = result {
        remove_db_files(&tmp);
        return Err(e);
    }

    // 7. fsync, rename.
    sync_file_and_dir(&tmp).map_err(io_failed("fsync the encrypted store"))?;
    if stop_before_rename {
        return Err(OpenRefusal::Failed("stopped before the rename".into()));
    }
    for s in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(sibling(db, s));
    }
    if keep_rollback {
        // The plaintext, complete after its checkpoint, kept aside.
        let rb = rollback_path(db);
        std::fs::rename(db, &rb).map_err(io_failed("keep the plaintext store aside"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&rb, std::fs::Permissions::from_mode(0o600));
        }
        if let Err(e) = std::fs::rename(&tmp, db) {
            let _ = std::fs::rename(&rb, db);
            return Err(OpenRefusal::Failed(format!(
                "rename the encrypted store: {e}"
            )));
        }
    } else {
        std::fs::rename(&tmp, db).map_err(io_failed("rename the encrypted store"))?;
    }
    let _ = sync_file_and_dir(db);

    // 8. What the plaintext left behind.
    for s in ["-wal", "-shm", "-journal"] {
        let _ = std::fs::remove_file(sibling(db, s));
        let _ = std::fs::remove_file(sibling(&tmp, s));
    }
    if !keep_rollback {
        remove_lance_backups(&data_dir_of(db));
    }
    // A recovery blob (7.1) never sealed this key: the next opener seals it.
    crate::recovery::forget(db);

    // 9. Counts only.
    let (tables, rows) = totals(&before);
    Ok(Some((key, MigrationReport { tables, rows })))
}

/// Steps 5-6: `sqlcipher_export` into `tmp`, then reopen and check it.
fn export_and_verify(
    plain: &Connection,
    tmp: &Path,
    key: &DbKey,
    before: &BTreeMap<String, u64>,
) -> Result<(), OpenRefusal> {
    create_private(tmp).map_err(io_failed("create the encrypted store"))?;
    let tmp_s = tmp.to_string_lossy().into_owned();
    plain
        .execute(
            "ATTACH DATABASE ?1 AS enc KEY ?2",
            params![tmp_s, key.raw_literal().as_str()],
        )
        .map_err(failed("attach"))?;
    let av: i64 = plain
        .query_row("PRAGMA main.auto_vacuum", [], |r| r.get(0))
        .map_err(failed("auto_vacuum"))?;
    plain
        .execute_batch(&format!("PRAGMA enc.auto_vacuum = {av};"))
        .map_err(failed("auto_vacuum"))?;
    plain
        .query_row("SELECT sqlcipher_export('enc')", [], |_| Ok(()))
        .map_err(failed("sqlcipher_export"))?;
    let uv: i64 = plain
        .query_row("PRAGMA main.user_version", [], |r| r.get(0))
        .map_err(failed("user_version"))?;
    plain
        .execute_batch(&format!("PRAGMA enc.user_version = {uv};"))
        .map_err(failed("user_version"))?;
    plain
        .execute_batch("DETACH DATABASE enc;")
        .map_err(failed("detach"))?;

    // 6. A fresh connection with the read-back key.
    let enc = Connection::open_with_flags(
        tmp,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(failed("reopen the encrypted store"))?;
    apply_key(&enc, key).map_err(failed("key"))?;
    check_integrity(&enc, "main")?;
    let cipher: Vec<String> = {
        let mut st = enc
            .prepare("PRAGMA cipher_integrity_check")
            .map_err(failed("cipher_integrity_check"))?;
        st.query_map([], |r| r.get::<_, String>(0))
            .map_err(failed("cipher_integrity_check"))?
            .collect::<rusqlite::Result<_>>()
            .map_err(failed("cipher_integrity_check"))?
    };
    if !cipher.is_empty() {
        return Err(OpenRefusal::Failed(format!(
            "the encrypted copy fails cipher_integrity_check ({} problem(s))",
            cipher.len()
        )));
    }
    let after = table_counts(&enc, "main").map_err(failed("count rows"))?;
    if &after != before {
        return Err(OpenRefusal::Failed(
            "the encrypted copy's row counts differ from the plaintext's".into(),
        ));
    }
    same_knn(plain, &enc)?;
    same_fts(plain, &enc)?;
    Ok(())
}

/// `PRAGMA <schema>.integrity_check` answers exactly `ok`.
pub(crate) fn check_integrity(c: &Connection, schema: &str) -> Result<(), OpenRefusal> {
    let rows: Vec<String> = {
        let mut st = c
            .prepare(&format!("PRAGMA \"{schema}\".integrity_check"))
            .map_err(failed("integrity_check"))?;
        st.query_map([], |r| r.get::<_, String>(0))
            .map_err(failed("integrity_check"))?
            .collect::<rusqlite::Result<_>>()
            .map_err(failed("integrity_check"))?
    };
    if rows != ["ok"] {
        return Err(OpenRefusal::Failed(format!(
            "integrity_check failed ({} problem(s))",
            rows.len()
        )));
    }
    Ok(())
}

fn has_table(c: &Connection, name: &str) -> rusqlite::Result<bool> {
    c.query_row(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
        [name],
        |_| Ok(()),
    )
    .optional()
    .map(|o| o.is_some())
}

/// One vec0 KNN query answers the same rows on both.
fn same_knn(plain: &Connection, enc: &Connection) -> Result<(), OpenRefusal> {
    if !has_table(plain, "vec_dims").map_err(failed("vec_dims"))? {
        return Ok(());
    }
    let vts: Vec<String> = {
        let mut st = plain
            .prepare("SELECT vt FROM vec_dims ORDER BY tbl")
            .map_err(failed("vec_dims"))?;
        st.query_map([], |r| r.get(0))
            .map_err(failed("vec_dims"))?
            .collect::<rusqlite::Result<_>>()
            .map_err(failed("vec_dims"))?
    };
    for vt in vts {
        let probe: Option<Vec<u8>> = plain
            .query_row(
                &format!("SELECT embedding FROM \"{vt}\" LIMIT 1"),
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(failed("vec0 probe"))?;
        let Some(probe) = probe else { continue };
        let q = format!(
            "SELECT rowid FROM \"{vt}\" WHERE embedding MATCH ?1 AND k = 3 ORDER BY distance"
        );
        let run = |c: &Connection| -> rusqlite::Result<Vec<i64>> {
            let mut st = c.prepare(&q)?;
            st.query_map([&probe], |r| r.get(0))?.collect()
        };
        let a = run(plain).map_err(failed("vec0 knn"))?;
        let b = run(enc).map_err(failed("vec0 knn (encrypted)"))?;
        if b.is_empty() || a != b {
            return Err(OpenRefusal::Failed(
                "a vector search on the encrypted copy does not answer as the plaintext".into(),
            ));
        }
        return Ok(());
    }
    Ok(())
}

/// The FTS5 queries built from one row's words answer the same counts on
/// both (the first full-text table with rows).
fn same_fts(plain: &Connection, enc: &Connection) -> Result<(), OpenRefusal> {
    let tables: Vec<String> = {
        let mut st = plain
            .prepare(
                "SELECT name FROM sqlite_master
                 WHERE type = 'table' AND sql LIKE 'CREATE VIRTUAL TABLE%USING fts5%'
                 ORDER BY name",
            )
            .map_err(failed("fts tables"))?;
        st.query_map([], |r| r.get(0))
            .map_err(failed("fts tables"))?
            .collect::<rusqlite::Result<_>>()
            .map_err(failed("fts tables"))?
    };
    for t in tables {
        let mut words: Vec<String> = Vec::new();
        {
            let mut st = plain
                .prepare(&format!("SELECT * FROM \"{t}\" LIMIT 1"))
                .map_err(failed("fts probe"))?;
            let n = st.column_count();
            let mut rows = st.query([]).map_err(failed("fts probe"))?;
            let Some(row) = rows.next().map_err(failed("fts probe"))? else {
                continue;
            };
            for i in 0..n {
                if let Ok(Some(text)) = row.get::<_, Option<String>>(i) {
                    for w in text.split(|ch: char| !ch.is_alphanumeric()) {
                        if w.chars().count() >= 3
                            && words.len() < 12
                            && !words.iter().any(|x| x == w)
                        {
                            words.push(w.to_string());
                        }
                    }
                }
            }
        }
        let q = format!("SELECT count(*) FROM \"{t}\" WHERE \"{t}\" MATCH ?1");
        for w in &words {
            let m = format!("\"{}\"", w.replace('"', ""));
            let a: i64 = plain
                .query_row(&q, [&m], |r| r.get(0))
                .map_err(failed("fts query"))?;
            let b: i64 = enc
                .query_row(&q, [&m], |r| r.get(0))
                .map_err(failed("fts query (encrypted)"))?;
            if a != b {
                return Err(OpenRefusal::Failed(
                    "a full-text search on the encrypted copy does not answer as the plaintext"
                        .into(),
                ));
            }
        }
        return Ok(());
    }
    Ok(())
}

/// Remove the 3.x LanceDB backups (`lance.bak-*`) a 4.0..=6.0.1 start
/// left in the data dir: plaintext copies nothing reads since 6.1.
pub(crate) fn remove_lance_backups(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        if e.file_name().to_string_lossy().starts_with("lance.bak-")
            && e.file_type().map(|t| t.is_dir()).unwrap_or(false)
        {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

#[cfg(test)]
#[path = "encrypt_migration_tests.rs"]
mod tests;
