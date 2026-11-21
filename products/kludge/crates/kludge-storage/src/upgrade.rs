//! The store's half of the safe upgrade (7.1, Pluck's baseline section
//! 2): `scripts/install.sh --upgrade` runs these through `kludge db
//! backup` and `kludge db unlock --dry-run | --keep-rollback |
//! --drop-rollback` before and after it swaps the binary.
//!
//! - [`backup`]: `<data dir>/kludge.db.pre-<tag>`, `0600`, encrypted under
//!   the store's key (a plaintext store's key is minted first: written,
//!   read back), copied with `sqlcipher_export` through one read snapshot
//!   (an older server may keep running), reopened and checked
//!   (`integrity_check`, every table's rows); the newest `keep` backups
//!   stay.
//! - [`dry_run`]: no Keychain at all - a plaintext store is copied with
//!   SQLite's backup API into a private temp dir, the copy migrated under
//!   a throwaway random key with every check of the real migration
//!   (integrity, counts, KNN, FTS), then deleted; the plan is one line.
//! - [`drop_rollback`]: the plaintext copy a `--keep-rollback` migration
//!   kept (`encrypt_migration::rollback_path`) and the `lance.bak-*` dirs,
//!   removed once the upgrade is proven.
//! - [`rollback_leftover_line`]: a copy an interrupted install left is
//!   never removed silently; `db list` and the server's log name it.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, params};

use crate::encrypt_migration::{
    FileState, OpenRefusal, apply_key, check_integrity, create_private, existing, file_state,
    migrate_inner, remove_db_files, remove_lance_backups, rollback_path, sibling,
    sync_file_and_dir, table_counts, test_key_refusal, totals,
};
use crate::key::{DbKey, FixedKey, KeyProvider, account_for, data_dir_of, mint, refusal_line};

/// What `kludge db unlock --drop-rollback` logs.
pub const ROLLBACK_REMOVED: &str = "rollback copy removed";

/// A finished backup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Backup {
    pub path: PathBuf,
    pub tables: usize,
    pub rows: u64,
    /// Older backups removed by `keep`.
    pub removed: Vec<PathBuf>,
}

impl Backup {
    /// `backup: <path> (<N> tables, <M> rows)`.
    pub fn line(&self) -> String {
        format!(
            "backup: {} ({} tables, {} rows)",
            self.path.display(),
            self.tables,
            self.rows
        )
    }
}

/// `kludge.db.pre-<tag>` beside the store.
pub fn backup_path(db: &Path, tag: &str) -> PathBuf {
    sibling(db, &format!(".pre-{tag}"))
}

/// A tag is a version-like word: letters, digits, `.`, `_`, `-`.
pub fn tag_ok(tag: &str) -> bool {
    !tag.is_empty()
        && tag.len() <= 64
        && tag
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

fn sql(what: &str) -> impl Fn(rusqlite::Error) -> String + '_ {
    move |e| format!("kludge: db backup: sqlite {what}: {e}")
}

fn refused(r: OpenRefusal) -> String {
    r.text().to_string()
}

/// Back the store at `db` up as [`backup_path`] (module docs), keeping the
/// newest `keep` (at least 1) backups.
pub fn backup(
    db: &Path,
    provider: &dyn KeyProvider,
    tag: &str,
    keep: usize,
) -> Result<Backup, String> {
    if !tag_ok(tag) {
        return Err(format!(
            "kludge: db backup: `{tag}` is not a tag (letters, digits, . _ -)"
        ));
    }
    let state = file_state(db).map_err(|e| format!("kludge: db backup: {e}"))?;
    let account = account_for(db);
    if let Some(r) = test_key_refusal(provider, &account, db) {
        return Err(refused(r));
    }
    let key = match state {
        FileState::Missing => {
            return Err(format!("kludge: db backup: no store at {}", db.display()));
        }
        FileState::Plaintext => mint(provider, &account).map_err(|e| refusal_line(&e, &account))?,
        FileState::Encrypted => existing(db, provider, &account).map_err(refused)?,
    };
    crate::sqlite_store::register_vec();
    let dest = backup_path(db, tag);
    let name = dest
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = data_dir_of(db).join(format!(".{name}.tmp-{}", std::process::id()));
    remove_db_files(&tmp);
    let copied = copy_into(db, state, &key, &tmp);
    let out = copied.and_then(|counts| {
        sync_file_and_dir(&tmp).map_err(|e| format!("kludge: db backup: fsync: {e}"))?;
        remove_db_files(&dest);
        std::fs::rename(&tmp, &dest)
            .map_err(|e| format!("kludge: db backup: write {}: {e}", dest.display()))?;
        let _ = sync_file_and_dir(&dest);
        Ok(counts)
    });
    remove_db_files(&tmp);
    let counts = out?;
    let (tables, rows) = totals(&counts);
    let removed = prune(db, keep.max(1));
    Ok(Backup {
        path: dest,
        tables,
        rows,
        removed,
    })
}

/// `sqlcipher_export` of the store (one read snapshot) into `tmp` under
/// `key`, reopened and checked.
fn copy_into(
    db: &Path,
    state: FileState,
    key: &DbKey,
    tmp: &Path,
) -> Result<std::collections::BTreeMap<String, u64>, String> {
    create_private(tmp).map_err(|e| format!("kludge: db backup: create {}: {e}", tmp.display()))?;
    let src = Connection::open_with_flags(
        db,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(sql("open"))?;
    if state == FileState::Encrypted {
        apply_key(&src, key).map_err(sql("key"))?;
    }
    src.busy_timeout(Duration::from_secs(5))
        .map_err(sql("busy_timeout"))?;
    src.execute(
        "ATTACH DATABASE ?1 AS bk KEY ?2",
        params![tmp.to_string_lossy(), key.raw_literal().as_str()],
    )
    .map_err(sql("attach"))?;
    let av: i64 = src
        .query_row("PRAGMA main.auto_vacuum", [], |r| r.get(0))
        .map_err(sql("auto_vacuum"))?;
    src.execute_batch(&format!("PRAGMA bk.auto_vacuum = {av};"))
        .map_err(sql("auto_vacuum"))?;
    src.execute_batch("BEGIN;").map_err(sql("begin"))?;
    let copied = (|| {
        let counts = table_counts(&src, "main").map_err(sql("count rows"))?;
        src.query_row("SELECT sqlcipher_export('bk')", [], |_| Ok(()))
            .map_err(sql("sqlcipher_export"))?;
        let uv: i64 = src
            .query_row("PRAGMA main.user_version", [], |r| r.get(0))
            .map_err(sql("user_version"))?;
        src.execute_batch(&format!("PRAGMA bk.user_version = {uv};"))
            .map_err(sql("user_version"))?;
        Ok::<_, String>(counts)
    })();
    match &copied {
        Ok(_) => src.execute_batch("COMMIT;").map_err(sql("commit"))?,
        Err(_) => {
            let _ = src.execute_batch("ROLLBACK;");
        }
    }
    let counts = copied?;
    src.execute_batch("DETACH DATABASE bk;")
        .map_err(sql("detach"))?;
    drop(src);
    let check = Connection::open_with_flags(
        tmp,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(sql("reopen"))?;
    apply_key(&check, key).map_err(sql("key"))?;
    check_integrity(&check, "main").map_err(refused)?;
    if table_counts(&check, "main").map_err(sql("count rows"))? != counts {
        return Err("kludge: db backup: the copy's row counts differ from the store's".into());
    }
    Ok(counts)
}

/// Keep the newest `keep` `kludge.db.pre-*` (by modification time); the
/// paths removed.
fn prune(db: &Path, keep: usize) -> Vec<PathBuf> {
    let dir = data_dir_of(db);
    let prefix = format!(
        "{}.pre-",
        db.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    );
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut found: Vec<(std::time::SystemTime, PathBuf)> = rd
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false))
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            (n.starts_with(&prefix) && !n.ends_with("-wal") && !n.ends_with("-shm")).then(|| {
                let t = e
                    .metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(std::time::UNIX_EPOCH);
                (t, e.path())
            })
        })
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    let mut removed = Vec::new();
    for (_, p) in found.into_iter().skip(keep) {
        remove_db_files(&p);
        removed.push(p);
    }
    removed
}

/// What the real migration would do, from a migration of a copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DryRun {
    /// No store yet, or one encrypted already.
    NothingToMigrate,
    Plan {
        tables: usize,
        rows: u64,
        /// The `lance.bak-*` dirs the migration removes.
        lance_dirs: usize,
        /// Bytes of what it removes (the WAL, its index, those dirs).
        bytes: u64,
        /// The store's file name (`kludge.db`).
        name: String,
    },
}

impl DryRun {
    /// The one line `kludge db unlock --dry-run` prints.
    pub fn line(&self) -> String {
        match self {
            Self::NothingToMigrate => "nothing to migrate".into(),
            Self::Plan {
                tables,
                rows,
                lance_dirs,
                bytes,
                name,
            } => format!(
                "will encrypt {tables} tables, {rows} rows; will remove {name}-wal, {name}-shm and {lance_dirs} lance.bak-* dirs ({})",
                size_text(*bytes)
            ),
        }
    }
}

/// `12.3 MB` style.
pub fn size_text(b: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if b < 1024 {
        return format!("{b} B");
    }
    let mut v = b as f64 / 1024.0;
    let mut i = 0;
    while v >= 1024.0 && i + 1 < UNITS.len() {
        v /= 1024.0;
        i += 1;
    }
    format!("{v:.1} {}", UNITS[i])
}

fn tree_size(p: &Path) -> u64 {
    let Ok(m) = std::fs::symlink_metadata(p) else {
        return 0;
    };
    if !m.is_dir() {
        return m.len();
    }
    std::fs::read_dir(p)
        .map(|rd| rd.flatten().map(|e| tree_size(&e.path())).sum())
        .unwrap_or(0)
}

fn lance_backups(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| {
                    e.file_name().to_string_lossy().starts_with("lance.bak-")
                        && e.file_type().map(|t| t.is_dir()).unwrap_or(false)
                })
                .map(|e| e.path())
                .collect()
        })
        .unwrap_or_default()
}

/// Migrate a copy of the store at `db` (module docs); the store, its
/// Keychain item and the provider are never touched.
pub fn dry_run(db: &Path) -> Result<DryRun, String> {
    if file_state(db).map_err(|e| format!("kludge: db unlock --dry-run: {e}"))?
        != FileState::Plaintext
    {
        return Ok(DryRun::NothingToMigrate);
    }
    let dir = data_dir_of(db).join(format!(".kludge-dry-run-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|e| format!("kludge: db unlock --dry-run: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    }
    let out = dry_run_in(db, &dir);
    let _ = std::fs::remove_dir_all(&dir);
    out
}

fn dry_run_in(db: &Path, dir: &Path) -> Result<DryRun, String> {
    let fail = |what: &str, e: rusqlite::Error| format!("kludge: db unlock --dry-run: {what}: {e}");
    crate::sqlite_store::register_vec();
    let copy = dir.join("kludge.db");
    {
        let src = Connection::open_with_flags(
            db,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|e| fail("open", e))?;
        src.busy_timeout(Duration::from_secs(5))
            .map_err(|e| fail("busy_timeout", e))?;
        let mut dst = Connection::open(&copy).map_err(|e| fail("create the copy", e))?;
        let b = rusqlite::backup::Backup::new(&src, &mut dst).map_err(|e| fail("backup", e))?;
        b.run_to_completion(256, Duration::ZERO, None)
            .map_err(|e| fail("backup", e))?;
    }
    let throwaway = FixedKey::new(DbKey::generate().map_err(|e| e.0)?);
    let report = match migrate_inner(&copy, &throwaway, &|| None, false, false) {
        Ok(Some((_, r))) => r,
        Ok(None) => return Err("kludge: db unlock --dry-run: the copy was not plaintext".into()),
        Err(e) => return Err(format!("kludge: db unlock --dry-run: {}", e.text())),
    };
    let data = data_dir_of(db);
    let lance = lance_backups(&data);
    let bytes = ["-wal", "-shm"]
        .iter()
        .map(|s| tree_size(&sibling(db, s)))
        .sum::<u64>()
        + lance.iter().map(|p| tree_size(p)).sum::<u64>();
    Ok(DryRun::Plan {
        tables: report.tables,
        rows: report.rows,
        lance_dirs: lance.len(),
        bytes,
        name: db
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "kludge.db".into()),
    })
}

/// Remove the rollback copy (and the `lance.bak-*` dirs); whether there
/// was a copy.
pub fn drop_rollback(db: &Path) -> Result<bool, String> {
    let rb = rollback_path(db);
    let had = std::fs::symlink_metadata(&rb).is_ok();
    if had {
        std::fs::remove_file(&rb)
            .map_err(|e| format!("kludge: db unlock --drop-rollback: {}: {e}", rb.display()))?;
        for s in ["-wal", "-shm", "-journal"] {
            let _ = std::fs::remove_file(sibling(&rb, s));
        }
    }
    remove_lance_backups(&data_dir_of(db));
    Ok(had)
}

/// The line `db list` and the server's start print while a rollback copy
/// is left over (an install killed halfway).
pub fn rollback_leftover_line(db: &Path) -> Option<String> {
    let rb = rollback_path(db);
    rb.is_file().then(|| {
        format!(
            "rollback: {} is the plaintext store an unfinished upgrade kept; remove it with: kludge db unlock --drop-rollback",
            rb.display()
        )
    })
}

#[cfg(test)]
#[path = "upgrade_tests.rs"]
mod tests;
