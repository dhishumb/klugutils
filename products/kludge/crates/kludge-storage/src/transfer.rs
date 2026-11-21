//! Moving the store to another Mac (7.0): `kludge db export` / `db
//! import`. The Keychain key never leaves this Mac - an export is the
//! store re-encrypted under a passphrase (SQLCipher passphrase mode, its
//! default KDF: PBKDF2-HMAC-SHA512, 256,000 iterations), an import
//! re-encrypts that under this Mac's own key.
//!
//! The passphrase only ever reaches SQLite as a bound parameter (`ATTACH
//! DATABASE ?1 AS x KEY ?2`), never formatted into SQL. Every file this
//! writes is created `0600` as a temp file beside its target, checked
//! (`integrity_check`, every table's row count), fsynced and renamed in.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, params};

use crate::encrypt_migration::{
    FileState, OpenRefusal, apply_key, check_integrity, create_private, existing, file_state,
    remove_db_files, sibling, sync_file_and_dir, table_counts, totals,
};
use crate::key::{DbKey, KeyProvider, account_for, mint, zero};

/// The shortest passphrase either verb takes (characters).
pub const PASSPHRASE_MIN_CHARS: usize = 12;

/// A passphrase under [`PASSPHRASE_MIN_CHARS`]: exit 2.
pub const PASSPHRASE_TOO_SHORT: &str = "kludge: the passphrase needs at least 12 characters";

/// The export's two prompts differ: exit 1.
pub const PASSPHRASE_MISMATCH: &str = "kludge: the two passphrases differ";

/// `db export` onto an existing file: exit 1.
pub const EXPORT_EXISTS: &str = "kludge: db export: <file> already exists";

/// `db import` while a server answers the socket: exit 1.
pub const IMPORT_NEEDS_SERVER_STOPPED: &str =
    "kludge: db import needs the server stopped; run: kludge server stop";

/// `db import` of a file the passphrase does not open: exit 1.
pub const IMPORT_WRONG_PASSPHRASE: &str =
    "kludge: db import: wrong passphrase or not a kludge export";

/// `db import` over a store holding user data, without `--replace`:
/// exit 1. `<path>` is where `--replace` would keep it.
pub const IMPORT_STORE_HAS_DATA: &str = "kludge: db import: the store already has data; use --replace (the current store is kept as <path>)";

/// A passphrase: zeroed on drop, `Debug` redacted, never printed.
pub struct Passphrase(String);

impl Passphrase {
    /// Take ownership of typed or piped text (one trailing newline is the
    /// caller's to drop).
    pub fn new(text: String) -> Self {
        Self(text)
    }

    /// The text, for binding.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// At least [`PASSPHRASE_MIN_CHARS`] characters.
    pub fn long_enough(&self) -> bool {
        self.0.chars().count() >= PASSPHRASE_MIN_CHARS
    }

    /// The same text, compared without an early exit.
    pub fn same_as(&self, other: &Passphrase) -> bool {
        let (a, b) = (self.0.as_bytes(), other.0.as_bytes());
        a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
    }
}

impl std::fmt::Debug for Passphrase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Passphrase(****)")
    }
}

impl Drop for Passphrase {
    fn drop(&mut self) {
        // SAFETY: zero bytes are valid UTF-8; the String is dropped next.
        zero(unsafe { self.0.as_bytes_mut() });
    }
}

/// What an export or import moved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transferred {
    pub tables: usize,
    pub rows: u64,
    /// `db import --replace`: where the replaced store was kept.
    pub backup: Option<PathBuf>,
}

/// Where `db import --replace` keeps the current store:
/// `kludge.db.before-import-<stamp>`.
pub fn backup_path(db: &Path, stamp: &str) -> PathBuf {
    sibling(db, &format!(".before-import-{stamp}"))
}

fn sql(what: &'static str) -> impl Fn(rusqlite::Error) -> String {
    move |e| format!("sqlite {what}: {e}")
}

fn keyed(db: &Path, key: &DbKey) -> Result<Connection, String> {
    crate::sqlite_store::register_vec();
    let c = Connection::open_with_flags(
        db,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("open {}: {e}", db.display()))?;
    apply_key(&c, key).map_err(sql("key"))?;
    c.busy_timeout(Duration::from_secs(5))
        .map_err(sql("busy_timeout"))?;
    Ok(c)
}

fn refusal(r: OpenRefusal) -> String {
    match r {
        OpenRefusal::Pinned(l) => l,
        OpenRefusal::Failed(e) => e,
    }
}

/// Write the store at `db` (opened with `key`) to `dest`, encrypted
/// under `pass`. One read snapshot, so a running server is fine.
/// Refuses an existing `dest` ([`EXPORT_EXISTS`]).
pub fn export(
    db: &Path,
    key: &DbKey,
    dest: &Path,
    pass: &Passphrase,
) -> Result<Transferred, String> {
    if std::fs::symlink_metadata(dest).is_ok() {
        return Err(EXPORT_EXISTS.replace("<file>", &dest.display().to_string()));
    }
    let name = dest
        .file_name()
        .ok_or_else(|| format!("kludge: db export: {} is not a file name", dest.display()))?
        .to_string_lossy()
        .into_owned();
    let tmp = dest.with_file_name(format!(".{name}.tmp-{}", std::process::id()));
    remove_db_files(&tmp);
    let out = export_into(db, key, &tmp, pass).and_then(|counts| {
        sync_file_and_dir(&tmp).map_err(|e| format!("fsync {}: {e}", tmp.display()))?;
        // A hard link never replaces: a `dest` that appeared meanwhile
        // is refused, not overwritten.
        std::fs::hard_link(&tmp, dest).map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                EXPORT_EXISTS.replace("<file>", &dest.display().to_string())
            } else {
                format!("write {}: {e}", dest.display())
            }
        })?;
        let _ = sync_file_and_dir(dest);
        Ok(counts)
    });
    remove_db_files(&tmp);
    let counts = out?;
    let (tables, rows) = totals(&counts);
    Ok(Transferred {
        tables,
        rows,
        backup: None,
    })
}

fn export_into(
    db: &Path,
    key: &DbKey,
    tmp: &Path,
    pass: &Passphrase,
) -> Result<BTreeMap<String, u64>, String> {
    create_private(tmp).map_err(|e| format!("create {}: {e}", tmp.display()))?;
    let src = keyed(db, key)?;
    src.execute(
        "ATTACH DATABASE ?1 AS exp KEY ?2",
        params![tmp.to_string_lossy(), pass.as_str()],
    )
    .map_err(sql("attach"))?;
    let av: i64 = src
        .query_row("PRAGMA main.auto_vacuum", [], |r| r.get(0))
        .map_err(sql("auto_vacuum"))?;
    src.execute_batch(&format!("PRAGMA exp.auto_vacuum = {av};"))
        .map_err(sql("auto_vacuum"))?;
    // One read snapshot of `main` for the counts and the copy.
    src.execute_batch("BEGIN;").map_err(sql("begin"))?;
    let copied = (|| -> Result<BTreeMap<String, u64>, String> {
        let counts = table_counts(&src, "main").map_err(sql("count rows"))?;
        src.query_row("SELECT sqlcipher_export('exp')", [], |_| Ok(()))
            .map_err(sql("sqlcipher_export"))?;
        let uv: i64 = src
            .query_row("PRAGMA main.user_version", [], |r| r.get(0))
            .map_err(sql("user_version"))?;
        src.execute_batch(&format!("PRAGMA exp.user_version = {uv};"))
            .map_err(sql("user_version"))?;
        Ok(counts)
    })();
    match copied {
        Ok(_) => src.execute_batch("COMMIT;").map_err(sql("commit"))?,
        Err(_) => {
            let _ = src.execute_batch("ROLLBACK;");
        }
    }
    let counts = copied?;
    src.execute_batch("DETACH DATABASE exp;")
        .map_err(sql("detach"))?;
    drop(src);
    // Reopen with the passphrase only.
    let check = Connection::open_in_memory().map_err(sql("open"))?;
    check
        .execute(
            "ATTACH DATABASE ?1 AS v KEY ?2",
            params![tmp.to_string_lossy(), pass.as_str()],
        )
        .map_err(sql("reattach"))?;
    check_integrity(&check, "v").map_err(refusal)?;
    if table_counts(&check, "v").map_err(sql("count rows"))? != counts {
        return Err("kludge: db export: the written copy's row counts differ".into());
    }
    Ok(counts)
}

/// Rows that are the user's: notes, HTTP collections and history,
/// profiles holding something, saved config documents, Valkey
/// connections, indexed roots. What a start writes by itself (meta,
/// index versions, help vectors, the five seeded profiles) is not.
pub fn has_user_data(c: &Connection, schema: &str) -> rusqlite::Result<bool> {
    let table = |name: &str| -> rusqlite::Result<bool> {
        c.query_row(
            &format!("SELECT 1 FROM \"{schema}\".sqlite_master WHERE type = 'table' AND name = ?1"),
            [name],
            |_| Ok(()),
        )
        .map(|_| true)
        .or_else(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => Ok(false),
            e => Err(e),
        })
    };
    if table("kv")? {
        let n: i64 = c.query_row(
            &format!(
                "SELECT count(*) FROM \"{schema}\".kv WHERE tbl IN
                 ('http/collections', 'http/history', 'config/docs', 'cloud/valkey', 'kg/repos')"
            ),
            [],
            |r| r.get(0),
        )?;
        if n > 0 {
            return Ok(true);
        }
        let mut st = c.prepare(&format!(
            "SELECT value FROM \"{schema}\".kv WHERE tbl = 'env/profiles'"
        ))?;
        let rows = st.query_map([], |r| r.get::<_, Vec<u8>>(0))?;
        for v in rows {
            if profile_holds_data(&v?) {
                return Ok(true);
            }
        }
    }
    if table("vec_meta")? {
        let n: i64 = c.query_row(
            &format!("SELECT count(*) FROM \"{schema}\".vec_meta WHERE tbl = 'notes/items'"),
            [],
            |r| r.get(0),
        )?;
        if n > 0 {
            return Ok(true);
        }
    }
    Ok(false)
}

/// A profile row the user made or filled: not one of the seeded five, or
/// any value or cookie set.
fn profile_holds_data(bytes: &[u8]) -> bool {
    let Ok(p) = serde_json::from_slice::<crate::EnvProfile>(bytes) else {
        return true;
    };
    !crate::DEFAULT_PROFILES.contains(&p.name.as_str())
        || p.http
            .iter()
            .chain(p.env.iter())
            .any(|v| !v.value.is_empty())
        || !p.cookies.is_empty()
}

/// Import the export `file` (opened with `pass`) as the store at `db`,
/// re-encrypted under this Mac's key from `provider`. A store holding
/// user data needs `replace`, which keeps it as [`backup_path`] (still
/// encrypted under its key); one this Mac cannot open (no key, or a key
/// that does not open it) is kept there too. A wrong passphrase changes
/// nothing. The caller refuses while a server runs.
pub fn import(
    file: &Path,
    pass: &Passphrase,
    db: &Path,
    provider: &dyn KeyProvider,
    replace: bool,
    stamp: &str,
) -> Result<Transferred, String> {
    crate::sqlite_store::register_vec();
    // 1. The export: opens, is whole, its counts.
    let probe = Connection::open_in_memory().map_err(sql("open"))?;
    let attached = probe.execute(
        "ATTACH DATABASE ?1 AS imp KEY ?2",
        params![file.to_string_lossy(), pass.as_str()],
    );
    let opened = attached.is_ok()
        && probe
            .query_row("SELECT count(*) FROM imp.sqlite_master", [], |r| {
                r.get::<_, i64>(0)
            })
            .is_ok();
    if !opened {
        return Err(IMPORT_WRONG_PASSPHRASE.into());
    }
    check_integrity(&probe, "imp").map_err(refusal)?;
    let want = table_counts(&probe, "imp").map_err(sql("count rows"))?;
    drop(probe);

    // 2. The store here: can this Mac open it, and does it hold anything?
    // (Its directory first: the account is its canonical path's.)
    if let Some(dir) = db.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    }
    let account = account_for(db);
    if let Some(r) = crate::encrypt_migration::test_key_refusal(provider, &account, db) {
        return Err(refusal(r));
    }
    let backup = backup_path(db, stamp);
    let state = file_state(db).map_err(|e| format!("read {}: {e}", db.display()))?;
    let mut key: Option<DbKey> = None;
    let mut keep_aside = false;
    match state {
        FileState::Missing => {}
        FileState::Plaintext => {
            // A 6.x store: encrypt it first, as any opener would.
            let (k, _) =
                crate::encrypt_migration::prepare(db, provider, &|| None).map_err(refusal)?;
            key = Some(k);
        }
        FileState::Encrypted => match existing(db, provider, &account) {
            Ok(k) => key = Some(k),
            // No key here, or one that does not open it: nothing here can
            // read it, so it is kept aside whatever `replace` says.
            Err(OpenRefusal::Pinned(_)) => keep_aside = true,
            Err(OpenRefusal::Failed(e)) => return Err(e),
        },
    }
    if let Some(k) = &key {
        let c = keyed(db, k)?;
        let data = has_user_data(&c, "main").map_err(sql("read the store"))?;
        if data && !replace {
            return Err(IMPORT_STORE_HAS_DATA.replace("<path>", &backup.display().to_string()));
        }
        keep_aside = data;
        let _ = c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
    }

    // 3. Put the current store aside (or out of the way).
    let mut kept = None;
    if state != FileState::Missing {
        if keep_aside {
            for s in ["", "-wal", "-shm"] {
                let from = sibling(db, s);
                if from.exists() {
                    let to = sibling(&backup, s);
                    std::fs::rename(&from, &to)
                        .map_err(|e| format!("keep {}: {e}", from.display()))?;
                    restrict(&to);
                }
            }
            kept = Some(backup.clone());
        }
    }
    // A key exists for a store that is still here (an empty one about to
    // be replaced), else the path is clear and a key may be minted.
    let key = match key {
        Some(k) if !keep_aside => k,
        _ => mint(provider, &account).map_err(|e| crate::key::refusal_line(&e, &account))?,
    };

    // 4. Re-encrypt into a temp file under this Mac's key; check; rename.
    let tmp = sibling(db, ".import-tmp");
    remove_db_files(&tmp);
    let built = build_import(file, pass, &tmp, &key, &want);
    if let Err(e) = built {
        remove_db_files(&tmp);
        return Err(e);
    }
    sync_file_and_dir(&tmp).map_err(|e| format!("fsync {}: {e}", tmp.display()))?;
    for s in ["-wal", "-shm", "-journal"] {
        let _ = std::fs::remove_file(sibling(db, s));
    }
    std::fs::rename(&tmp, db).map_err(|e| format!("rename into {}: {e}", db.display()))?;
    let _ = sync_file_and_dir(db);
    // The store's key may be another one now: the next opener reseals
    // the recovery blob (7.1) to it.
    crate::recovery::forget(db);
    let (tables, rows) = totals(&want);
    Ok(Transferred {
        tables,
        rows,
        backup: kept,
    })
}

fn build_import(
    file: &Path,
    pass: &Passphrase,
    tmp: &Path,
    key: &DbKey,
    want: &BTreeMap<String, u64>,
) -> Result<(), String> {
    create_private(tmp).map_err(|e| format!("create {}: {e}", tmp.display()))?;
    let c = keyed(tmp, key)?;
    c.execute(
        "ATTACH DATABASE ?1 AS imp KEY ?2",
        params![file.to_string_lossy(), pass.as_str()],
    )
    .map_err(sql("attach"))?;
    let av: i64 = c
        .query_row("PRAGMA imp.auto_vacuum", [], |r| r.get(0))
        .map_err(sql("auto_vacuum"))?;
    c.execute_batch(&format!("PRAGMA main.auto_vacuum = {av};"))
        .map_err(sql("auto_vacuum"))?;
    c.query_row("SELECT sqlcipher_export('main', 'imp')", [], |_| Ok(()))
        .map_err(sql("sqlcipher_export"))?;
    let uv: i64 = c
        .query_row("PRAGMA imp.user_version", [], |r| r.get(0))
        .map_err(sql("user_version"))?;
    c.execute_batch(&format!("PRAGMA main.user_version = {uv};"))
        .map_err(sql("user_version"))?;
    c.execute_batch("DETACH DATABASE imp;")
        .map_err(sql("detach"))?;
    drop(c);
    let v = keyed(tmp, key)?;
    check_integrity(&v, "main").map_err(refusal)?;
    if &table_counts(&v, "main").map_err(sql("count rows"))? != want {
        return Err("kludge: db import: the re-encrypted copy's row counts differ".into());
    }
    Ok(())
}

#[cfg(unix)]
fn restrict(p: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
fn restrict(_p: &Path) {}

#[cfg(test)]
#[path = "transfer_tests.rs"]
mod tests;
