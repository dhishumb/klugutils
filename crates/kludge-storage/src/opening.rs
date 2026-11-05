//! Opening the store: [`open`] (the server, standalone, every CLI
//! command that opens it) and [`open_at`] hand out the trait handles
//! every layer takes over one [`SqliteStore`].
//!
//! Every path-based opener (these two, [`SqliteStore::open`],
//! [`SqliteStore::open_read_only`]) gets its key through
//! [`resolve_key`]: this process's key provider, a plaintext store
//! encrypted first.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::encrypt_migration::{self, OpenRefusal};
use crate::key::{self, DbKey};
use crate::sqlite_store::SqliteStore;
use crate::traits::{KvHandle, StorageResult, VectorHandle};

/// The opened store: the handles every layer takes, the store itself
/// and where it lives.
pub struct OpenedStore {
    pub kv: KvHandle,
    pub vec: VectorHandle,
    pub sqlite: Arc<SqliteStore>,
    /// The database file.
    pub db: PathBuf,
}

impl OpenedStore {
    /// `<path> (<size>)` of the database, for `kludge server status`.
    pub fn describe(&self) -> String {
        format!(
            "{} ({} bytes)",
            self.db.display(),
            self.sqlite.size_on_disk()
        )
    }
}

/// Open the store at [`crate::default_db_path`].
pub fn open() -> StorageResult<OpenedStore> {
    open_at(&crate::sqlite_store::default_db_path())
}

/// Open (creating when missing) the store at `db`.
pub fn open_at(db: &Path) -> StorageResult<OpenedStore> {
    Ok(wrap(SqliteStore::open(db)?, db))
}

/// Open (creating when missing) the store at `db` with `key`.
pub fn open_at_with_key(db: &Path, key: &DbKey) -> StorageResult<OpenedStore> {
    Ok(wrap(SqliteStore::open_keyed(db, key)?, db))
}

fn wrap(s: SqliteStore, db: &Path) -> OpenedStore {
    let s = Arc::new(s);
    OpenedStore {
        kv: s.clone(),
        vec: s.clone(),
        sqlite: s,
        db: db.to_path_buf(),
    }
}

/// The key for the store at `db` from this process's provider
/// ([`key::provider`]), after encrypting a plaintext file
/// (`encrypt_migration::prepare`; its count line goes to stderr - the
/// server's log). A refusal with a pinned line ([`key::KEYCHAIN_UNAVAILABLE`]
/// and friends) runs the installed fatal hook first (the binary prints
/// it and exits 1), then is the error. Once the key is in hand the
/// recovery blob is resealed when it is due (`recovery::auto_seal`: a
/// configured recipient and a missing or stale blob; never an error).
pub fn resolve_key(db: &Path) -> StorageResult<DbKey> {
    let k = resolve_key_unsealed(db)?;
    crate::recovery::auto_seal(db, &k);
    Ok(k)
}

/// [`resolve_key`] without the reseal (`kludge db seal`, which seals
/// itself).
pub fn resolve_key_unsealed(db: &Path) -> StorageResult<DbKey> {
    let p = key::provider();
    match encrypt_migration::prepare(db, &*p, &key::older_server) {
        Ok((k, report)) => {
            if let Some(r) = report {
                eprintln!("kludge: {}", r.line());
            }
            Ok(k)
        }
        Err(OpenRefusal::Pinned(line)) => {
            key::fatal(&line);
            Err(line)
        }
        Err(OpenRefusal::Failed(e)) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::traits::KvStore;

    #[test]
    fn open_at_creates_the_file_and_shares_one_store() {
        let dir = std::env::temp_dir().join(format!(
            "kludge-opening-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("kludge.db");
        let o = open_at(&db).unwrap();
        assert!(db.is_file());
        o.kv.put("t", b"k", b"v").unwrap();
        assert_eq!(o.sqlite.get("t", b"k").unwrap(), Some(b"v".to_vec()));
        assert!(o.describe().starts_with(&db.display().to_string()));
        assert!(
            o.sqlite
                .encryption_line()
                .starts_with("store: encrypted (SQLCipher 4."),
            "{}",
            o.sqlite.encryption_line()
        );
        drop(o);
        let head = std::fs::read(&db).unwrap();
        assert_ne!(&head[..16], crate::encrypt_migration::PLAINTEXT_HEADER);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
