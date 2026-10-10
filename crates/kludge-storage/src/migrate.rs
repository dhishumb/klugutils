//! The 4.0 store migration: from the 3.x LanceDB directory
//! (`~/.kludge/lance/`) into `~/.kludge/kludge.db`, once, verified, with
//! the old directory kept as a backup.
//!
//! This file and `migrate/lance_store.rs` are the only Rust sources in
//! the tree that speak Lance (a test below enforces it). The reader is
//! behind the cargo feature `lance-migrate` (on by default in kludge-core
//! for 4.0.x); without it the store still opens - it just says it cannot
//! read the old one.
//!
//! [`open`] (the server, standalone, every CLI command that opens the
//! store):
//!
//! 1. no `lance/` directory, or `kludge.db` already records
//!    `meta.migrated_from_lance`: open `kludge.db`, done;
//! 2. else copy every KV table (all rows, bytes verbatim) and every
//!    vector table (id, embedding, payload text) into `kludge.db.partial`
//!    in one transaction - the full-text indexes fill from the same
//!    writes - then **verify**: per table the row count matches and
//!    every row reads back byte for byte (keys, values, ids, payload text,
//!    the embedding's bits); 20 sampled vector searches (each row's own
//!    embedding) return the same top-1 from both stores. Any failure
//!    removes the partial file, leaves Lance as it was and keeps running
//!    on it, with `migration failed: <why>; still on Lance, run kludge
//!    migrate-lance`. The failure is sticky (`kludge.db.migration-failed`
//!    holds the reason): later opens stay on Lance without retrying - so
//!    a CLI command never migrates under a server running on the old
//!    store - until `kludge migrate-lance` (refused while a server runs)
//!    succeeds;
//! 3. on success the partial file becomes `kludge.db`, `lance/` is
//!    renamed `lance.bak-<YYYYMMDD-HHMMSS>` (UTC), `meta` records the
//!    time, counts and backup, and the log and the chat pane say
//!    `migrated N tables (R rows), V vectors from Lance; backup at ...`.
//!
//! `kludge migrate-lance` runs [`migrate`] by hand (`--verify-only`
//! copies into memory and reports); `kludge db restore-lance <backup>`
//! is [`restore_backup`].

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::SystemTime;
#[cfg(feature = "lance-migrate")]
use std::time::{Duration, Instant};

#[cfg(feature = "lance-migrate")]
mod lance_store;
#[cfg(feature = "lance-migrate")]
pub use lance_store::LanceStore;

use crate::sqlite_store::SqliteStore;
use crate::traits::{KvHandle, StorageResult, VectorHandle};

/// Whether this build can read (and so migrate) a 3.x store.
pub const CAN_MIGRATE: bool = cfg!(feature = "lance-migrate");

/// The 3.x store's directory name next to the database file.
pub const LEGACY_DIR: &str = "lance";

/// The prefix of a backup directory (`lance.bak-<YYYYMMDD-HHMMSS>`).
pub const BACKUP_PREFIX: &str = "lance.bak-";

/// `meta` key recording a finished migration (JSON).
pub const MIGRATED_KEY: &str = "migrated_from_lance";

/// The subcommand that runs the migrator by hand.
pub const MIGRATE_CMD: &str = "migrate-lance";

/// The `kludge db` subcommand that puts a backup back.
pub const RESTORE_SUBCMD: &str = "restore-lance";

/// `<db>.migration-failed`: the last automatic migration's reason.
fn failed_marker(db: &Path) -> PathBuf {
    with_suffix(db, ".migration-failed")
}

/// The last failed migration's reason, while it stands (`kludge
/// migrate-lance` clears it on success).
pub fn last_failure(paths: &StorePaths) -> Option<String> {
    std::fs::read_to_string(failed_marker(&paths.db)).ok()
}

/// Vector searches compared per vector table.
#[cfg(feature = "lance-migrate")]
const SAMPLED_SEARCHES: usize = 20;

/// The 3.x store-location variable (`KLUDGE_LANCE_PATH=<dir>`), when it
/// names the old directory explicitly.
static OLD_ENV_DIR: OnceLock<Option<PathBuf>> = OnceLock::new();

fn old_env_dir() -> Option<PathBuf> {
    OLD_ENV_DIR
        .get_or_init(|| {
            let p = std::env::var("KLUDGE_LANCE_PATH").ok()?;
            if p.is_empty() {
                return None;
            }
            let p = PathBuf::from(p);
            eprintln!(
                "kludge: KLUDGE_LANCE_PATH is deprecated since 4.0 (one more release): \
                 set KLUDGE_DB_PATH=<dir>/kludge.db instead; using {}",
                p.parent()
                    .unwrap_or(Path::new("."))
                    .join("kludge.db")
                    .display()
            );
            Some(p)
        })
        .clone()
}

/// The database file the deprecated `KLUDGE_LANCE_PATH` implies: its
/// parent directory's `kludge.db` (one release of grace; warns once).
pub(crate) fn db_path_from_old_env() -> Option<PathBuf> {
    let dir = old_env_dir()?;
    Some(dir.parent().unwrap_or(Path::new(".")).join("kludge.db"))
}

/// Where the store lives and where the 3.x store would be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorePaths {
    /// The database file.
    pub db: PathBuf,
    /// The 3.x store directory to migrate from.
    pub legacy: PathBuf,
}

impl StorePaths {
    /// [`crate::default_db_path`] and the old directory beside it.
    pub fn default_paths() -> Self {
        Self::at(crate::sqlite_store::default_db_path())
    }

    /// The database at `db`; the old directory is `lance/` beside it
    /// (or what the deprecated variable named, when `db` is its file).
    pub fn at(db: impl Into<PathBuf>) -> Self {
        let db = db.into();
        let dir = db.parent().unwrap_or(Path::new(".")).to_path_buf();
        let legacy = old_env_dir()
            .filter(|p| p.parent() == Some(dir.as_path()))
            .unwrap_or_else(|| dir.join(LEGACY_DIR));
        Self { db, legacy }
    }
}

/// The opened store: the handles every layer takes, and what to tell the
/// user about how it was opened.
pub struct OpenedStore {
    pub kv: KvHandle,
    pub vec: VectorHandle,
    /// The SQLite store; `None` while still on the 3.x store after a
    /// failed migration.
    pub sqlite: Option<Arc<SqliteStore>>,
    pub paths: StorePaths,
    /// Lines for the log *and* the chat pane (a migration's summary, a
    /// failure, a store this build cannot read).
    pub notes: Vec<String>,
    /// Lines for the log only (the migration's timing and checks).
    pub log: Vec<String>,
}

impl OpenedStore {
    /// `<path> (<size>)` of the database, for `kludge server status`.
    pub fn describe(&self) -> String {
        match &self.sqlite {
            Some(s) => format!("{} ({} bytes)", self.paths.db.display(), s.size_on_disk()),
            None => format!("{} (not migrated yet)", self.paths.legacy.display()),
        }
    }
}

/// Knobs for [`migrate`] / [`open_with`].
#[derive(Clone, Default)]
pub struct MigrateOptions {
    /// Copy into memory and verify; write nothing, move nothing.
    pub verify_only: bool,
    /// Replace a `kludge.db` that already holds data (it is kept as
    /// `kludge.db.bak-<ts>`).
    pub force: bool,
    /// Test hook: runs on the copy before it is verified (to corrupt a
    /// row).
    #[doc(hidden)]
    pub tamper: Option<fn(&SqliteStore)>,
}

/// What a migration copied and checked.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MigrationReport {
    pub kv_tables: usize,
    pub kv_rows: usize,
    pub vec_tables: usize,
    pub vectors: usize,
    /// Rows the full-text indexes hold after the copy.
    pub text_rows: usize,
    /// Rows the old store held twice under one key (the last kept).
    pub duplicates: usize,
    /// Vector searches compared.
    pub searches: usize,
    pub elapsed_ms: u128,
    /// The backup directory (`None` for `--verify-only`).
    pub backup: Option<PathBuf>,
    pub verify_only: bool,
}

impl MigrationReport {
    /// The one line the log and the chat pane show.
    pub fn summary(&self) -> String {
        let what = format!(
            "{} tables ({} rows), {} vectors from Lance",
            self.kv_tables + self.vec_tables,
            self.kv_rows,
            self.vectors
        );
        match &self.backup {
            Some(b) => format!("migrated {what}; backup at {}", tilde(b)),
            None => format!("verified {what}: a migration would copy them unchanged"),
        }
    }

    /// The checks, for the log.
    pub fn detail(&self) -> String {
        format!(
            "migration: {} ms; verified row counts and the bytes of every row, the top-1 of {} \
             sampled vector searches; {} full-text rows built{}",
            self.elapsed_ms,
            self.searches,
            self.text_rows,
            if self.duplicates > 0 {
                format!(
                    "; {} duplicate key(s) in the old store (the last kept)",
                    self.duplicates
                )
            } else {
                String::new()
            }
        )
    }
}

/// `~/...` for a path under the home directory.
pub fn tilde(p: &Path) -> String {
    match dirs::home_dir().and_then(|h| p.strip_prefix(&h).ok().map(Path::to_path_buf)) {
        Some(rest) => format!("~/{}", rest.display()),
        None => p.display().to_string(),
    }
}

/// `YYYYMMDD-HHMMSS` (UTC) of `t`.
pub fn stamp(t: SystemTime) -> String {
    let secs = t
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Howard Hinnant's civil-from-days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}{m:02}{d:02}-{:02}{:02}{:02}",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

fn with_suffix(p: &Path, suffix: &str) -> PathBuf {
    let mut s = p.as_os_str().to_os_string();
    s.push(suffix);
    PathBuf::from(s)
}

/// `base` or, when taken, `base-2`, `base-3`, ...
fn unused(base: PathBuf) -> PathBuf {
    if !base.exists() {
        return base;
    }
    (2..)
        .map(|n| with_suffix(&base, &format!("-{n}")))
        .find(|p| !p.exists())
        .expect("a free name")
}

#[cfg(feature = "lance-migrate")]
/// Remove a database file and its journal files.
fn remove_db_files(db: &Path) {
    for sfx in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(with_suffix(db, sfx));
    }
}

/// Move a database file and its journal files to `to`.
fn move_db_files(from: &Path, to: &Path) -> StorageResult<()> {
    for sfx in ["", "-wal", "-shm"] {
        let (a, b) = (with_suffix(from, sfx), with_suffix(to, sfx));
        if a.exists() {
            std::fs::rename(&a, &b)
                .map_err(|e| format!("move {} -> {}: {e}", a.display(), b.display()))?;
        }
    }
    Ok(())
}

/// Whether a store holds any row.
fn has_data(s: &SqliteStore) -> StorageResult<bool> {
    use crate::traits::KvStore;
    for t in s.tables()? {
        if s.len(&t)? > 0 {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether a migration into `paths.db` is running (its lock file is
/// there and fresh) - the client waits longer for a server doing one.
pub fn in_progress(paths: &StorePaths) -> bool {
    std::fs::metadata(with_suffix(&paths.db, ".migrating"))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age < std::time::Duration::from_secs(600))
}

/// Open the store at the default paths, migrating a 3.x store first
/// (see the module docs).
pub fn open() -> StorageResult<OpenedStore> {
    open_with(&StorePaths::default_paths(), &MigrateOptions::default())
}

fn wrap(s: SqliteStore, paths: &StorePaths, notes: Vec<String>, log: Vec<String>) -> OpenedStore {
    let s = Arc::new(s);
    OpenedStore {
        kv: s.clone(),
        vec: s.clone(),
        sqlite: Some(s),
        paths: paths.clone(),
        notes,
        log,
    }
}

/// [`open`] at `paths`.
pub fn open_with(paths: &StorePaths, opts: &MigrateOptions) -> StorageResult<OpenedStore> {
    if !paths.legacy.is_dir() {
        return Ok(wrap(
            SqliteStore::open(&paths.db)?,
            paths,
            Vec::new(),
            Vec::new(),
        ));
    }
    if paths.db.exists() {
        let s = SqliteStore::open(&paths.db)?;
        if s.meta_get(MIGRATED_KEY)?.is_some() {
            return Ok(wrap(s, paths, Vec::new(), Vec::new()));
        }
        if has_data(&s)? && !opts.force {
            let note = format!(
                "an old (3.x) store is still at {} but {} already holds data: \
                 `kludge {MIGRATE_CMD} --force` replaces it with the old store's data",
                tilde(&paths.legacy),
                tilde(&paths.db)
            );
            return Ok(wrap(s, paths, vec![note], Vec::new()));
        }
    }
    open_migrating(paths, opts)
}

#[cfg(not(feature = "lance-migrate"))]
fn open_migrating(paths: &StorePaths, _opts: &MigrateOptions) -> StorageResult<OpenedStore> {
    let note = format!(
        "this build cannot read the old (3.x) store at {} (built without the \
         `lance-migrate` feature): build with it and run `kludge {MIGRATE_CMD}`",
        tilde(&paths.legacy)
    );
    Ok(wrap(
        SqliteStore::open(&paths.db)?,
        paths,
        vec![note],
        Vec::new(),
    ))
}

#[cfg(feature = "lance-migrate")]
fn open_migrating(paths: &StorePaths, opts: &MigrateOptions) -> StorageResult<OpenedStore> {
    let _lock = MigrationLock::acquire(&paths.db)?;
    // Another process may have migrated while we waited for the lock.
    if !paths.legacy.is_dir() {
        return Ok(wrap(
            SqliteStore::open(&paths.db)?,
            paths,
            Vec::new(),
            Vec::new(),
        ));
    }
    if paths.db.exists() {
        let s = SqliteStore::open(&paths.db)?;
        if s.meta_get(MIGRATED_KEY)?.is_some() {
            return Ok(wrap(s, paths, Vec::new(), Vec::new()));
        }
    }
    // A failure stands until `kludge migrate-lance` runs by hand: no
    // retry here, so a CLI command never migrates under a server that is
    // running on the old store.
    if let Some(why) = last_failure(paths) {
        let old = Arc::new(LanceStore::open_owned(paths.legacy.clone())?);
        return Ok(OpenedStore {
            kv: old.clone(),
            vec: old,
            sqlite: None,
            paths: paths.clone(),
            notes: vec![format!(
                "the last migration failed: {}; still on Lance, run kludge {MIGRATE_CMD}",
                why.trim()
            )],
            log: Vec::new(),
        });
    }
    let force = MigrateOptions {
        force: true,
        ..opts.clone()
    };
    match migrate(&paths.legacy, &paths.db, &force) {
        Ok(r) => Ok(wrap(
            SqliteStore::open(&paths.db)?,
            paths,
            vec![r.summary()],
            vec![r.detail()],
        )),
        Err(e) => {
            let old = Arc::new(LanceStore::open_owned(paths.legacy.clone())?);
            Ok(OpenedStore {
                kv: old.clone(),
                vec: old,
                sqlite: None,
                paths: paths.clone(),
                notes: vec![format!(
                    "migration failed: {e}; still on Lance, run kludge {MIGRATE_CMD}"
                )],
                log: Vec::new(),
            })
        }
    }
}

#[cfg(feature = "lance-migrate")]
/// `<db>.migrating`: one process migrates at a time.
struct MigrationLock(PathBuf);

#[cfg(feature = "lance-migrate")]
impl MigrationLock {
    fn acquire(db: &Path) -> StorageResult<Self> {
        let path = with_suffix(db, ".migrating");
        if let Some(dir) = db.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(_) => return Ok(Self(path)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    // A lock older than ten minutes is a crashed migration's.
                    let stale = std::fs::metadata(&path)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| t.elapsed().ok())
                        .is_some_and(|age| age > Duration::from_secs(600));
                    if stale {
                        let _ = std::fs::remove_file(&path);
                        continue;
                    }
                    if Instant::now() > deadline {
                        return Err(format!(
                            "another kludge is migrating the store (lock {})",
                            path.display()
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(200));
                }
                Err(e) => return Err(format!("lock {}: {e}", path.display())),
            }
        }
    }
}

#[cfg(feature = "lance-migrate")]
impl Drop for MigrationLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Copy the 3.x store at `from` into a new database at `to`, verify it,
/// then (unless `verify_only`) put it in place and rename `from` to its
/// backup. A failure removes the partial file and leaves `from` alone.
#[cfg(feature = "lance-migrate")]
pub fn migrate(from: &Path, to: &Path, opts: &MigrateOptions) -> StorageResult<MigrationReport> {
    let t0 = Instant::now();
    if !from.is_dir() {
        return Err(format!("no old store at {}", from.display()));
    }
    let to_has_data = if to.exists() && !opts.verify_only {
        let existing = SqliteStore::open(to)?;
        has_data(&existing)?
    } else {
        false
    };
    if to_has_data && !opts.force {
        return Err(format!(
            "{} already holds data: --force replaces it (kept as {}.bak-<time>)",
            to.display(),
            to.display()
        ));
    }
    let old = LanceStore::open_owned(from.to_path_buf())?;
    let partial = with_suffix(to, ".partial");
    let store = if opts.verify_only {
        SqliteStore::open_in_memory()?
    } else {
        remove_db_files(&partial);
        SqliteStore::open(&partial)?
    };
    let mut report = match copy_and_verify(&old, &store, opts) {
        Ok(r) => r,
        Err(e) => {
            drop(store);
            if !opts.verify_only {
                remove_db_files(&partial);
                let _ = std::fs::write(failed_marker(to), &e);
            }
            return Err(e);
        }
    };
    if opts.verify_only {
        report.verify_only = true;
        report.elapsed_ms = t0.elapsed().as_millis();
        return Ok(report);
    }
    let now = SystemTime::now();
    let backup = unused(
        from.parent()
            .unwrap_or(Path::new("."))
            .join(format!("{BACKUP_PREFIX}{}", stamp(now))),
    );
    report.elapsed_ms = t0.elapsed().as_millis();
    report.backup = Some(backup.clone());
    let record = serde_json::json!({
        "at": now.duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0),
        "from": from.display().to_string(),
        "backup": backup.display().to_string(),
        "kv_tables": report.kv_tables,
        "kv_rows": report.kv_rows,
        "vec_tables": report.vec_tables,
        "vectors": report.vectors,
        "text_rows": report.text_rows,
        "duplicates": report.duplicates,
        "elapsed_ms": report.elapsed_ms as u64,
    });
    let fail = |e: String| {
        remove_db_files(&partial);
        e
    };
    store
        .meta_set(MIGRATED_KEY, &record.to_string())
        .map_err(fail)?;
    store.checkpoint().map_err(fail)?;
    drop(store);
    if to_has_data {
        // Only reached with `force`: keep it.
        move_db_files(
            to,
            &unused(with_suffix(to, &format!(".bak-{}", stamp(now)))),
        )
        .map_err(fail)?;
    } else {
        remove_db_files(to);
    }
    move_db_files(&partial, to).map_err(fail)?;
    let _ = std::fs::remove_file(failed_marker(to));
    drop(old);
    std::fs::rename(from, &backup).map_err(|e| {
        format!(
            "migrated, but renaming {} to {} failed: {e} (kludge.db is in use; the old \
             directory can be removed by hand)",
            from.display(),
            backup.display()
        )
    })?;
    Ok(report)
}

#[cfg(feature = "lance-migrate")]
fn copy_and_verify(
    old: &LanceStore,
    store: &SqliteStore,
    opts: &MigrateOptions,
) -> StorageResult<MigrationReport> {
    use crate::traits::{KvStore, VectorStore};
    use std::collections::BTreeMap;

    type VecRows = BTreeMap<String, (Vec<f32>, String)>;
    /// A KV table's rows by key.
    type KvRows = BTreeMap<Vec<u8>, Vec<u8>>;
    /// A vector table: name, dimension, ids in the old order, rows by id.
    type VecTable = (String, usize, Vec<String>, VecRows);
    let mut names = <LanceStore as KvStore>::tables(old)?;
    names.sort();
    let mut report = MigrationReport::default();
    let mut kv_data: Vec<(String, KvRows)> = Vec::new();
    let mut vec_data: Vec<VecTable> = Vec::new();
    // The old store's own row count (its manifest) must match what the
    // scan returned: a scan that silently dropped a batch would otherwise
    // verify fine against itself.
    let counted = |t: &str, read: usize| -> StorageResult<()> {
        let n = <LanceStore as KvStore>::len(old, t)?;
        if n != read {
            return Err(format!(
                "read `{t}`: the old store counts {n} rows but the scan returned {read}"
            ));
        }
        Ok(())
    };
    for t in &names {
        if old.is_vector_table(t)? {
            let dim = old.vector_dim(t)?;
            let mut order = Vec::new();
            let mut by_id: VecRows = BTreeMap::new();
            let raw = old.raw_vector_rows(t)?;
            counted(t, raw.len())?;
            for (id, emb, payload) in raw {
                if by_id.insert(id.clone(), (emb, payload)).is_some() {
                    report.duplicates += 1;
                } else {
                    order.push(id);
                }
            }
            vec_data.push((t.clone(), dim, order, by_id));
        } else {
            let rows = <LanceStore as KvStore>::iter(old, t, 0, usize::MAX)?;
            let n = rows.len();
            counted(t, n)?;
            let map: BTreeMap<Vec<u8>, Vec<u8>> = rows.into_iter().collect();
            report.duplicates += n - map.len();
            kv_data.push((t.clone(), map));
        }
    }
    store.write(|c| {
        for (t, map) in &kv_data {
            c.execute("INSERT OR IGNORE INTO kv_tables(tbl) VALUES (?1)", [t])
                .map_err(|e| format!("copy `{t}`: {e}"))?;
            for (k, v) in map {
                crate::sqlite_store::kv_put(c, t, k, v).map_err(|e| format!("copy `{t}`: {e}"))?;
            }
        }
        for (t, dim, order, by_id) in &vec_data {
            if order.is_empty() {
                // Keep the empty table (its dimension) as the old store had it.
                crate::sqlite_store::ensure_vec(c, t, *dim)
                    .map_err(|e| format!("copy `{t}`: {e}"))?;
                continue;
            }
            let rows: Vec<(&str, &[f32], &str)> = order
                .iter()
                .map(|id| {
                    let (e, p) = &by_id[id];
                    (id.as_str(), e.as_slice(), p.as_str())
                })
                .collect();
            crate::sqlite_store::vec_upsert_raw(c, t, &rows)
                .map_err(|e| format!("copy `{t}`: {e}"))?;
        }
        Ok(())
    })?;
    if let Some(f) = opts.tamper {
        f(store);
    }

    // Verify: every KV table row for row, in key order.
    for (t, map) in &kv_data {
        let got = store.iter(t, 0, usize::MAX)?;
        if got.len() != map.len() {
            return Err(format!(
                "verify `{t}`: {} rows in the old store, {} in the new",
                map.len(),
                got.len()
            ));
        }
        for ((gk, gv), (k, v)) in got.iter().zip(map) {
            if gk != k {
                return Err(format!("verify `{t}`: key {} is missing", show_key(k)));
            }
            if gv != v {
                return Err(format!(
                    "verify `{t}`: key {}: the value differs",
                    show_key(k)
                ));
            }
        }
        report.kv_tables += 1;
        report.kv_rows += map.len();
    }
    // Every vector table: ids, payload text, embedding bits; then searches.
    for (t, _, order, by_id) in &vec_data {
        let got = store.vector_rows_raw(t)?;
        if got.len() != by_id.len() {
            return Err(format!(
                "verify `{t}`: {} vectors in the old store, {} in the new",
                by_id.len(),
                got.len()
            ));
        }
        for (id, emb, payload) in &got {
            let Some((e, p)) = by_id.get(id) else {
                return Err(format!("verify `{t}`: id `{id}` is not in the old store"));
            };
            if p != payload {
                return Err(format!("verify `{t}`: id `{id}`: the payload differs"));
            }
            let same =
                e.len() == emb.len() && e.iter().zip(emb).all(|(a, b)| a.to_bits() == b.to_bits());
            if !same {
                return Err(format!("verify `{t}`: id `{id}`: the embedding differs"));
            }
        }
        let step = (order.len() / SAMPLED_SEARCHES).max(1);
        for id in order.iter().step_by(step).take(SAMPLED_SEARCHES) {
            let (e, _) = &by_id[id];
            if e.iter().all(|x| *x == 0.0) {
                continue;
            }
            let a = <LanceStore as VectorStore>::search(old, t, e, 1)?;
            let b = <SqliteStore as VectorStore>::search(store, t, e, 1)?;
            let ok = match (a.first(), b.first()) {
                (Some(x), Some(y)) => x.id == y.id || (x.distance - y.distance).abs() < 1e-4,
                (None, None) => true,
                _ => false,
            };
            if !ok {
                return Err(format!(
                    "verify `{t}`: a search for `{id}` finds `{}` in the old store, `{}` in the new",
                    a.first().map(|h| h.id.as_str()).unwrap_or("nothing"),
                    b.first().map(|h| h.id.as_str()).unwrap_or("nothing")
                ));
            }
            report.searches += 1;
        }
        report.vec_tables += 1;
        report.vectors += by_id.len();
    }
    report.text_rows = store.text_index_stats()?.iter().map(|(_, n, _)| n).sum();
    Ok(report)
}

#[cfg(feature = "lance-migrate")]
/// A key for a message: the text when printable, else hex.
fn show_key(k: &[u8]) -> String {
    match std::str::from_utf8(k) {
        Ok(s) if s.chars().all(|c| !c.is_control()) => format!("`{s}`"),
        _ => format!("0x{}", crate::fts::key_id(k)),
    }
}

/// Backup directories beside the database, oldest first.
pub fn backups(paths: &StorePaths) -> Vec<PathBuf> {
    let dir = paths.db.parent().unwrap_or(Path::new("."));
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.is_dir()
                        && p.file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|n| n.starts_with(BACKUP_PREFIX))
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

/// Put a backup back: `backup` becomes the old store's directory again
/// and the database files move aside to `kludge.db.bak-<time>` (kept,
/// not deleted), so the next start migrates from it afresh. Refused
/// while an old store directory is in the way.
pub fn restore_backup(backup: &Path, paths: &StorePaths) -> StorageResult<Vec<String>> {
    if !backup.is_dir() {
        return Err(format!("no backup directory at {}", backup.display()));
    }
    if paths.legacy.exists() {
        return Err(format!(
            "{} exists: move it away first",
            paths.legacy.display()
        ));
    }
    let mut out = Vec::new();
    if paths.db.exists() {
        let aside = unused(with_suffix(
            &paths.db,
            &format!(".bak-{}", stamp(SystemTime::now())),
        ));
        move_db_files(&paths.db, &aside)?;
        out.push(format!("moved {} to {}", tilde(&paths.db), tilde(&aside)));
    }
    let _ = std::fs::remove_file(failed_marker(&paths.db));
    std::fs::rename(backup, &paths.legacy).map_err(|e| {
        format!(
            "rename {} -> {}: {e}",
            backup.display(),
            paths.legacy.display()
        )
    })?;
    out.push(format!(
        "restored {} to {}",
        tilde(backup),
        tilde(&paths.legacy)
    ));
    out.push(if CAN_MIGRATE {
        "the next start (or `kludge migrate-lance`) migrates it again".to_string()
    } else {
        "this build cannot migrate it: build with the `lance-migrate` feature".to_string()
    });
    Ok(out)
}

#[cfg(test)]
mod tests;
