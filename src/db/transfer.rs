//! Moving the store to another Mac: `store export` writes a copy
//! encrypted with a passphrase (SQLCipher's passphrase mode, its default
//! KDF), `store import` takes such a copy and re-encrypts it under this
//! Mac's own Keychain key. The raw key is never in an export.

use std::path::{Path, PathBuf};

use anyhow::Context;
use rusqlite::Connection;

use super::{Db, apply_key, export_copy, key, passphrase_literal, table_counts};

/// Passphrases shorter than this are refused.
pub const MIN_PASSPHRASE: usize = 12;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exported {
    pub file: PathBuf,
    pub tables: usize,
    pub rows: i64,
}

/// Write the open store as `file`, encrypted with `pass`. `file` must
/// not exist. 0600.
pub fn export(db: &Db, file: &Path, pass: &str) -> anyhow::Result<Exported> {
    check_passphrase(pass)?;
    anyhow::ensure!(
        !file.exists(),
        "store export: {} exists already",
        file.display()
    );
    if let Some(dir) = file.parent()
        && !dir.as_os_str().is_empty()
    {
        std::fs::create_dir_all(dir)?;
    }
    let _ = db.conn().pragma_update(None, "wal_checkpoint", "TRUNCATE");
    export_copy(db.conn(), file, &passphrase_literal(pass))?;
    let counts = table_counts(db.conn())?;
    Ok(Exported {
        file: file.to_path_buf(),
        tables: counts.len(),
        rows: counts.iter().map(|(_, n)| n).sum(),
    })
}

pub fn check_passphrase(pass: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        pass.chars().count() >= MIN_PASSPHRASE,
        "the passphrase is under {MIN_PASSPHRASE} characters"
    );
    Ok(())
}

/// `OLD=NEW`: a project root that starts with `OLD` gets `NEW` there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rewrite {
    pub from: String,
    pub to: String,
}

impl std::str::FromStr for Rewrite {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.split_once('=') {
            Some((a, b)) if !a.is_empty() && !b.is_empty() => Ok(Rewrite {
                from: a.to_string(),
                to: b.to_string(),
            }),
            _ => Err(format!("`{s}` is not OLD=NEW")),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Imported {
    pub file: PathBuf,
    pub tables: usize,
    pub rows: i64,
    /// Where the store that was here went (`--replace`).
    pub replaced: Option<PathBuf>,
    /// Projects whose root is not a directory on this Mac.
    pub missing_roots: Vec<(String, PathBuf)>,
}

/// Open an export with its passphrase and check it; the error for a
/// wrong passphrase names the file.
fn open_export(file: &Path, pass: &str) -> anyhow::Result<Connection> {
    anyhow::ensure!(
        file.is_file(),
        "store import: no file at {}",
        file.display()
    );
    // Read-write: an attached database inherits the flags, and the copy
    // is created through this connection. Nothing is written to `file`.
    let src = Connection::open(file).with_context(|| format!("open {}", file.display()))?;
    apply_key(&src, &passphrase_literal(pass))?;
    if src
        .query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(()))
        .is_err()
    {
        anyhow::bail!(
            "store import: that passphrase does not open {}",
            file.display()
        );
    }
    let ok: String = src.pragma_query_value(None, "integrity_check", |r| r.get(0))?;
    anyhow::ensure!(
        ok == "ok",
        "store import: integrity_check on {}: {ok}",
        file.display()
    );
    let version: i32 = src.pragma_query_value(None, "user_version", |r| r.get(0))?;
    anyhow::ensure!(
        version <= super::SCHEMA_VERSION,
        "store import: {} is schema v{version}, newer than this issei (v{}); upgrade issei",
        file.display(),
        super::SCHEMA_VERSION
    );
    Ok(src)
}

/// Whether the store under `root` holds anything a user made.
fn has_data(root: &Path) -> anyhow::Result<bool> {
    if !root.join("issei.db").exists() {
        return Ok(false);
    }
    let db = Db::open(root)?;
    let n: i64 = db.conn().query_row(
        "SELECT (SELECT count(*) FROM projects) + (SELECT count(*) FROM stories)
              + (SELECT count(*) FROM profiles) + (SELECT count(*) FROM settings)",
        [],
        |r| r.get(0),
    )?;
    Ok(n > 0)
}

/// Replace (or create) the store under `root` from `file`. The store
/// here must be closed. Refuses a store with data unless `replace`,
/// which keeps it aside as `issei.db.replaced-<stamp>` (still encrypted
/// under this Mac's key). The passphrase is checked, and the file, before
/// anything here is touched.
pub fn import(
    root: &Path,
    file: &Path,
    pass: &str,
    replace: bool,
    rewrites: &[Rewrite],
) -> anyhow::Result<Imported> {
    super::private_dir(root)?;
    let src = open_export(file, pass)?;
    let path = root.join("issei.db");
    if !replace && has_data(root)? {
        anyhow::bail!(
            "store import: this store already has data; pass --replace to keep it aside and replace it"
        );
    }
    // This Mac's key (made now when there is none yet).
    let (k, _) = key::load_or_create(root)?;
    let tmp = path.with_extension("db.import.tmp");
    let _ = std::fs::remove_file(&tmp);
    export_copy(&src, &tmp, &k.pragma_literal())?;
    drop(src);
    let mut replaced = None;
    if path.exists() {
        // Fold the WAL in, then move it aside whole.
        if let Ok(old) = super::open_encrypted(&path, &k) {
            let _ = old.pragma_update(None, "wal_checkpoint", "TRUNCATE");
        }
        let stamp = jiff::ZonedDateTime::now().strftime("%Y%m%d-%H%M%S");
        let aside = path.with_extension(format!("db.replaced-{stamp}"));
        std::fs::rename(&path, &aside)?;
        for side in ["-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{side}", path.display()));
        }
        replaced = Some(aside);
    }
    std::fs::rename(&tmp, &path)?;
    // Open as usual (the schema migrates if the export is older), then
    // the roots.
    let db = Db::open(root)?;
    for rw in rewrites {
        db.conn().execute(
            "UPDATE projects SET root = ?2 || substr(root, length(?1) + 1)
             WHERE root = ?1 OR root LIKE ?1 || '/%'",
            rusqlite::params![rw.from, rw.to],
        )?;
    }
    let counts = table_counts(db.conn())?;
    let mut missing_roots = Vec::new();
    let mut st = db
        .conn()
        .prepare("SELECT slug, root FROM projects ORDER BY slug")?;
    for row in st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (slug, root) = row?;
        let p = PathBuf::from(root);
        if !p.is_dir() {
            missing_roots.push((slug, p));
        }
    }
    Ok(Imported {
        file: file.to_path_buf(),
        tables: counts.len(),
        rows: counts.iter().map(|(_, n)| n).sum(),
        replaced,
        missing_roots,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AppKind, EnvName, Project};

    fn seeded(root: &Path) -> Db {
        let db = Db::open(root).unwrap();
        let mut p = Project {
            id: None,
            slug: "pay".into(),
            name: "pay".into(),
            root: PathBuf::from("/Users/old/src/pay"),
            apps: vec![crate::model::App::new("api", ".", AppKind::Node)],
            added_at: String::new(),
        };
        db.insert_project(&mut p).unwrap();
        let id = p.apps[0].id.unwrap();
        let mut v = crate::model::EnvVar::new("STRIPE_KEY", "sk-fake-value-for-tests");
        v.secret = true;
        db.env_upsert(id, EnvName::Qa, &v).unwrap();
        db
    }

    #[test]
    fn export_then_import_elsewhere_keeps_every_row_and_rewrites_roots() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let db = seeded(a.path());
        let want = table_counts(db.conn()).unwrap();
        let file = out.path().join("issei.export");
        let short = export(&db, &file, "short").unwrap_err().to_string();
        assert!(short.contains("under 12 characters"), "{short}");
        let e = export(&db, &file, "correct horse battery").unwrap();
        assert_eq!(
            (e.tables, e.rows),
            (want.len(), want.iter().map(|(_, n)| n).sum())
        );
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(!super::super::is_plaintext(&file).unwrap(), "encrypted");
        assert!(
            export(&db, &file, "correct horse battery").is_err(),
            "never overwrites"
        );
        drop(db);
        // The second Mac: a different scratch dir, so a different key
        // account; a wrong passphrase is refused and nothing is made.
        let err = import(b.path(), &file, "wrong passphrase!", false, &[])
            .unwrap_err()
            .to_string();
        assert!(
            err.starts_with("store import: that passphrase does not open "),
            "{err}"
        );
        assert!(!b.path().join("issei.db").exists(), "untouched");
        let rw = vec!["/Users/old=/Users/new".parse::<Rewrite>().unwrap()];
        let i = import(b.path(), &file, "correct horse battery", false, &rw).unwrap();
        assert_eq!((i.tables, i.rows), (e.tables, e.rows));
        assert!(i.replaced.is_none());
        assert_eq!(i.missing_roots.len(), 1);
        assert_eq!(i.missing_roots[0].1, PathBuf::from("/Users/new/src/pay"));
        let db2 = Db::open(b.path()).unwrap();
        assert_eq!(table_counts(db2.conn()).unwrap(), want);
        let p = db2.get_project("pay").unwrap().unwrap();
        assert_eq!(p.root, PathBuf::from("/Users/new/src/pay"));
        let v = db2
            .env_get(p.apps[0].id.unwrap(), EnvName::Qa, "STRIPE_KEY")
            .unwrap()
            .unwrap();
        assert_eq!(v.value, "sk-fake-value-for-tests");
        assert!(v.secret);
        drop(db2);
        // A store with data refuses, unless --replace, which keeps it.
        let err = import(b.path(), &file, "correct horse battery", false, &[])
            .unwrap_err()
            .to_string();
        assert!(err.contains("--replace"), "{err}");
        let i = import(b.path(), &file, "correct horse battery", true, &[]).unwrap();
        let aside = i.replaced.unwrap();
        assert!(aside.exists());
        assert!(
            !super::super::is_plaintext(&aside).unwrap(),
            "the aside is encrypted"
        );
        let k = key::reload(b.path()).unwrap();
        assert!(
            super::super::open_encrypted(&aside, &k).is_ok(),
            "under this Mac's key"
        );
        assert_eq!(
            table_counts(Db::open(b.path()).unwrap().conn()).unwrap(),
            want
        );
    }
}
