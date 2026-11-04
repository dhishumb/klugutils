//! Opening the store: [`open`] (the server, standalone, every CLI
//! command that opens it) and [`open_at`] hand out the trait handles
//! every layer takes over one [`SqliteStore`].

use std::path::{Path, PathBuf};
use std::sync::Arc;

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
    let s = Arc::new(SqliteStore::open(db)?);
    Ok(OpenedStore {
        kv: s.clone(),
        vec: s.clone(),
        sqlite: s,
        db: db.to_path_buf(),
    })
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
        drop(o);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
