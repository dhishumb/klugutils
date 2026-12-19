//! The vault (2.0.0): one SQLCipher 4 database, `vault.db`, opened with a
//! raw 32-byte key (`PRAGMA key = "x'<64 hex>'"`, no KDF) then
//! `cipher_memory_security = ON`, in WAL mode. Edited in place: a change
//! writes the rows it touches, never the whole vault.
//!
//! Tables: `entries` (one row per [`Entry`]; the card fields and the tags
//! as JSON columns) and `settings` (one row per [`Settings`] field). The
//! file is created 0600; SQLite gives the `-wal` and `-shm` the same mode.

use crate::key::Key;
use crate::model::{CardFields, Category, Entry, Settings, Vault};
use crate::{Error, Result, fsutil};
use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// The schema this build writes; bump with every entry in [`MIGRATIONS`].
pub const SCHEMA_VERSION: i32 = 1;

const MIGRATIONS: &[&str] = &[
    // v1 (2.0.0)
    r#"
CREATE TABLE entries (
    id              TEXT PRIMARY KEY,
    category        TEXT NOT NULL,      -- login | card | note | custom
    custom_category TEXT,               -- the name, when category = custom
    title           TEXT NOT NULL,
    username        TEXT,
    password        TEXT NOT NULL DEFAULT '',
    url             TEXT,
    notes           TEXT,
    card            TEXT,               -- JSON CardFields, or NULL
    tags            TEXT NOT NULL DEFAULT '[]',  -- JSON array
    created_at      TEXT NOT NULL,      -- RFC 3339, to the nanosecond
    updated_at      TEXT NOT NULL
);
CREATE TABLE settings (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
"#,
];

const COLUMNS: &str = "id, category, custom_category, title, username, password, url, notes, card, tags, created_at, updated_at";

/// An open vault.
pub struct Store {
    conn: Connection,
    path: PathBuf,
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Store").field("path", &self.path).finish()
    }
}

/// What a file at `path` looks like from its first bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Missing,
    Empty,
    /// A plaintext SQLite database (not a vault).
    PlainSqlite,
    /// A Yoink 1.x vault blob (`YOINKv01`).
    LegacyVault,
    /// Anything else: what an encrypted SQLCipher file looks like.
    Opaque,
}

/// Look at `path`'s header without a key.
pub fn file_kind(path: &Path) -> Result<FileKind> {
    use std::io::Read;
    let mut f = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(FileKind::Missing),
        Err(e) => return Err(e.into()),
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
        0 => FileKind::Empty,
        _ if n >= 16 && &head == b"SQLite format 3\0" => FileKind::PlainSqlite,
        _ if n >= 8 && &head[..8] == crate::crypto::MAGIC => FileKind::LegacyVault,
        _ => FileKind::Opaque,
    })
}

impl Store {
    /// A new, empty vault at `path` (which must not exist), 0600.
    pub fn create(path: &Path, key: &Key) -> Result<Store> {
        if path.exists() {
            return Err(Error::Msg(format!("{} already exists", path.display())));
        }
        {
            let mut o = std::fs::OpenOptions::new();
            o.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                o.mode(0o600);
            }
            o.open(path)?;
        }
        let made = (|| {
            let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
            apply_key(&conn, key)?;
            let s = Store {
                conn,
                path: path.to_path_buf(),
            };
            s.setup()?;
            Ok(s)
        })();
        if made.is_err() {
            fsutil::remove_db_files(path);
        }
        made
    }

    /// Open the vault at `path` with `key`. [`Error::WrongKey`] when the
    /// key does not open it (SQLCipher only finds out on the first read).
    pub fn open(path: &Path, key: &Key) -> Result<Store> {
        match file_kind(path)? {
            FileKind::Missing => {
                return Err(Error::Missing(format!("no vault at {}", path.display())));
            }
            FileKind::Empty | FileKind::PlainSqlite | FileKind::LegacyVault => {
                return Err(Error::Msg(format!(
                    "{} is not a yoink 2 vault (SQLCipher)",
                    path.display()
                )));
            }
            FileKind::Opaque => {}
        }
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        apply_key(&conn, key)?;
        if conn
            .query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(()))
            .is_err()
        {
            return Err(Error::WrongKey);
        }
        let s = Store {
            conn,
            path: path.to_path_buf(),
        };
        s.setup()?;
        Ok(s)
    }

    /// Open a replica's copy read-only: nothing this connection does can
    /// change the file, and it makes no `-wal` or `-shm` (a pulled copy is
    /// in rollback-journal mode, [`settle_copy`]), so a newer copy renamed
    /// over it never meets an older connection's side files.
    pub fn open_read_only(path: &Path, key: &Key) -> Result<Store> {
        match file_kind(path)? {
            FileKind::Missing => {
                return Err(Error::Missing(format!("no vault at {}", path.display())));
            }
            FileKind::Opaque => {}
            _ => {
                return Err(Error::Msg(format!(
                    "{} is not a yoink 2 vault (SQLCipher)",
                    path.display()
                )));
            }
        }
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        apply_key(&conn, key)?;
        if conn
            .query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(()))
            .is_err()
        {
            return Err(Error::WrongKey);
        }
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let have: i32 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if have != SCHEMA_VERSION {
            return Err(Error::Msg(format!(
                "this copy of the vault is schema v{have} and this yoink reads v{SCHEMA_VERSION}; pull again (yoink replica pull) after updating yoink"
            )));
        }
        Ok(Store {
            conn,
            path: path.to_path_buf(),
        })
    }

    /// Give the vault a new key (`yoink rekey`), in place. Refused while
    /// any other connection has the vault open: leaving WAL mode needs the
    /// only connection, so the switch is the check, and a TUI left open
    /// can never keep writing to a file whose key changed under it.
    pub fn rekey(&self, new: &Key) -> Result<()> {
        self.conn.busy_timeout(std::time::Duration::ZERO)?;
        let mode: std::result::Result<String, _> =
            self.conn
                .query_row("PRAGMA journal_mode = DELETE", [], |r| r.get(0));
        let alone = matches!(&mode, Ok(m) if m.eq_ignore_ascii_case("delete"));
        let done = if alone {
            self.conn
                .execute_batch(&format!(
                    "PRAGMA rekey = {};",
                    new.pragma_literal().as_str()
                ))
                .map_err(Error::from)
        } else {
            Err(Error::Msg(
                "another yoink has the vault open (the TUI, or a yoink command still running); close it and run yoink rekey again; nothing was changed"
                    .into(),
            ))
        };
        let _ = self.conn.pragma_update(None, "journal_mode", "WAL");
        self.conn.busy_timeout(std::time::Duration::from_secs(5))?;
        done
    }

    fn setup(&self) -> Result<()> {
        self.conn.busy_timeout(std::time::Duration::from_secs(5))?;
        self.conn.pragma_update(None, "journal_mode", "WAL")?;
        let have: i32 = self
            .conn
            .pragma_query_value(None, "user_version", |r| r.get(0))?;
        if have > SCHEMA_VERSION {
            return Err(Error::Msg(format!(
                "the vault's schema (v{have}) is newer than this yoink (v{SCHEMA_VERSION}); upgrade yoink"
            )));
        }
        for (i, sql) in MIGRATIONS.iter().enumerate() {
            let v = i as i32 + 1;
            if v <= have {
                continue;
            }
            self.conn
                .execute_batch(&format!("BEGIN;{sql}PRAGMA user_version = {v};COMMIT;"))?;
        }
        Ok(())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Every entry, in the order they were added.
    pub fn entries(&self) -> Result<Vec<Entry>> {
        let mut st = self
            .conn
            .prepare(&format!("SELECT {COLUMNS} FROM entries ORDER BY rowid"))?;
        let rows = st.query_map([], row_to_raw)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?.into_entry()?);
        }
        Ok(out)
    }

    pub fn entry(&self, id: Uuid) -> Result<Option<Entry>> {
        self.conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM entries WHERE id = ?1"),
                [id.to_string()],
                row_to_raw,
            )
            .optional()?
            .map(RawEntry::into_entry)
            .transpose()
    }

    pub fn count(&self) -> Result<usize> {
        let n: i64 = self
            .conn
            .query_row("SELECT count(*) FROM entries", [], |r| r.get(0))?;
        Ok(n as usize)
    }

    /// Insert `e`, or update the entry with its id in place.
    pub fn put(&self, e: &Entry) -> Result<()> {
        put_on(&self.conn, e)
    }

    /// Delete the entry `id`; false when there was none.
    pub fn delete(&self, id: Uuid) -> Result<bool> {
        let n = self
            .conn
            .execute("DELETE FROM entries WHERE id = ?1", [id.to_string()])?;
        Ok(n > 0)
    }

    pub fn settings(&self) -> Result<Settings> {
        let mut s = Settings::default();
        let mut st = self.conn.prepare("SELECT key, value FROM settings")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        for r in rows {
            let (k, v) = r?;
            match k.as_str() {
                "idle_lock_secs" => s.idle_lock_secs = v.parse().unwrap_or(s.idle_lock_secs),
                "clipboard_clear_secs" => {
                    s.clipboard_clear_secs = v.parse().unwrap_or(s.clipboard_clear_secs)
                }
                "custom_categories" => s.custom_categories = serde_json::from_str(&v)?,
                _ => {}
            }
        }
        Ok(s)
    }

    pub fn save_settings(&self, s: &Settings) -> Result<()> {
        save_settings_on(&self.conn, s)
    }

    /// The whole vault, for the TUI and the migration's check.
    pub fn load_vault(&self) -> Result<Vault> {
        Ok(Vault {
            entries: self.entries()?,
            settings: self.settings()?,
        })
    }

    /// Make the vault exactly `v`, in one transaction.
    pub fn replace_all(&mut self, v: &Vault) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM entries", [])?;
        for e in &v.entries {
            put_on(&tx, e)?;
        }
        save_settings_on(&tx, &v.settings)?;
        tx.commit()?;
        Ok(())
    }

    /// Fold the WAL into the database file, so the file alone is the
    /// whole vault (before it is copied).
    pub fn checkpoint(&self) -> Result<()> {
        self.conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
        Ok(())
    }

    /// `PRAGMA cipher_version`, e.g. `4.20.0 community`.
    pub fn cipher_version(&self) -> Option<String> {
        self.conn
            .query_row("PRAGMA cipher_version", [], |r| r.get(0))
            .ok()
    }
}

/// Make a copy at `path` (with its `-wal` beside it, if any) whole and
/// checked, for a replica: opened with `key` (SQLite folds the log in),
/// migrated to this build's schema, checkpointed, put in rollback-journal
/// mode (so a replica's read-only connections make no side files) and
/// `quick_check`ed. The number of entries. [`Error::WrongKey`] when `key`
/// does not open it.
pub fn settle_copy(path: &Path, key: &Key) -> Result<usize> {
    let s = Store::open(path, key)?;
    s.checkpoint()?;
    let mode: String = s
        .conn
        .query_row("PRAGMA journal_mode = DELETE", [], |r| r.get(0))?;
    if !mode.eq_ignore_ascii_case("delete") {
        return Err(Error::Store(format!(
            "the copy stayed in {mode} mode; nothing was changed"
        )));
    }
    let check: String = s.conn.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
    if check != "ok" {
        let first = check.lines().find(|l| !l.starts_with("***")).unwrap_or("");
        return Err(Error::Store(format!(
            "the copy failed its check ({first}); nothing was changed"
        )));
    }
    s.count()
}

/// `PRAGMA key` as the first statement, as text: a bound parameter would
/// turn the raw-key form into a passphrase.
fn apply_key(conn: &Connection, key: &Key) -> Result<()> {
    conn.execute_batch(&format!(
        "PRAGMA key = {}; PRAGMA cipher_memory_security = ON;",
        key.pragma_literal().as_str()
    ))?;
    Ok(())
}

fn put_on(conn: &Connection, e: &Entry) -> Result<()> {
    let (category, custom) = match &e.category {
        Category::Login => ("login", None),
        Category::CreditCard => ("card", None),
        Category::SecureNote => ("note", None),
        Category::Custom(n) => ("custom", Some(n.as_str())),
    };
    let card = e.card.as_ref().map(serde_json::to_string).transpose()?;
    let tags = serde_json::to_string(&e.tags)?;
    conn.execute(
        &format!(
            "INSERT INTO entries ({COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
             ON CONFLICT(id) DO UPDATE SET
               category = excluded.category, custom_category = excluded.custom_category,
               title = excluded.title, username = excluded.username, password = excluded.password,
               url = excluded.url, notes = excluded.notes, card = excluded.card, tags = excluded.tags,
               created_at = excluded.created_at, updated_at = excluded.updated_at"
        ),
        params![
            e.id.to_string(),
            category,
            custom,
            e.title,
            e.username,
            e.password,
            e.url,
            e.notes,
            card,
            tags,
            stamp(&e.created_at),
            stamp(&e.updated_at),
        ],
    )?;
    Ok(())
}

fn save_settings_on(conn: &Connection, s: &Settings) -> Result<()> {
    let rows = [
        ("idle_lock_secs", s.idle_lock_secs.to_string()),
        ("clipboard_clear_secs", s.clipboard_clear_secs.to_string()),
        (
            "custom_categories",
            serde_json::to_string(&s.custom_categories)?,
        ),
    ];
    for (k, v) in rows {
        conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![k, v],
        )?;
    }
    Ok(())
}

fn stamp(t: &DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::AutoSi, true)
}

fn parse_stamp(s: &str) -> Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .map(|t| t.with_timezone(&Utc))
        .map_err(|e| Error::Store(format!("a bad timestamp in the vault ({e})")))
}

struct RawEntry {
    id: String,
    category: String,
    custom: Option<String>,
    title: String,
    username: Option<String>,
    password: String,
    url: Option<String>,
    notes: Option<String>,
    card: Option<String>,
    tags: String,
    created_at: String,
    updated_at: String,
}

fn row_to_raw(r: &rusqlite::Row<'_>) -> rusqlite::Result<RawEntry> {
    Ok(RawEntry {
        id: r.get(0)?,
        category: r.get(1)?,
        custom: r.get(2)?,
        title: r.get(3)?,
        username: r.get(4)?,
        password: r.get(5)?,
        url: r.get(6)?,
        notes: r.get(7)?,
        card: r.get(8)?,
        tags: r.get(9)?,
        created_at: r.get(10)?,
        updated_at: r.get(11)?,
    })
}

impl RawEntry {
    fn into_entry(self) -> Result<Entry> {
        let category = match self.category.as_str() {
            "login" => Category::Login,
            "card" => Category::CreditCard,
            "note" => Category::SecureNote,
            _ => Category::Custom(self.custom.unwrap_or_default()),
        };
        let card: Option<CardFields> =
            self.card.as_deref().map(serde_json::from_str).transpose()?;
        Ok(Entry {
            id: Uuid::parse_str(&self.id)
                .map_err(|e| Error::Store(format!("a bad entry id in the vault ({e})")))?,
            category,
            title: self.title,
            username: self.username,
            password: self.password,
            url: self.url,
            notes: self.notes,
            card,
            created_at: parse_stamp(&self.created_at)?,
            updated_at: parse_stamp(&self.updated_at)?,
            tags: serde_json::from_str(&self.tags)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vault {
        let mut v = Vault::new();
        let mut l = Entry::new(Category::Login, "github");
        l.username = Some("vikram".into());
        l.password = "swordfish".into();
        l.url = Some("https://github.com".into());
        l.tags = vec!["work".into(), "code".into()];
        v.add(l);
        let mut c = Entry::new(Category::CreditCard, "amex");
        c.card = Some(CardFields {
            holder: Some("V G".into()),
            number: Some("3782 822463 10005".into()),
            expiry: Some("12/29".into()),
            cvv: Some("1234".into()),
        });
        v.add(c);
        let mut n = Entry::new(Category::SecureNote, "wifi");
        n.notes = Some("home: hunter2".into());
        v.add(n);
        v.add(Entry::new(
            Category::Custom("login".into()),
            "a custom named login",
        ));
        v.settings.idle_lock_secs = 120;
        v.settings.custom_categories = vec!["login".into()];
        v
    }

    #[test]
    fn a_vault_round_trips_field_for_field() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("vault.db");
        let k = Key::generate();
        let mut s = Store::create(&p, &k).unwrap();
        let v = sample();
        s.replace_all(&v).unwrap();
        drop(s);
        let s = Store::open(&p, &k).unwrap();
        let back = s.load_vault().unwrap();
        assert_eq!(back.entries, v.entries);
        assert_eq!(back.settings, v.settings);
        assert_eq!(s.count().unwrap(), 4);
        assert!(s.cipher_version().unwrap().starts_with('4'));
    }

    #[test]
    fn put_updates_in_place_and_delete_removes() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("vault.db");
        let k = Key::generate();
        let s = Store::create(&p, &k).unwrap();
        let v = sample();
        for e in &v.entries {
            s.put(e).unwrap();
        }
        let mut first = v.entries[0].clone();
        first.password = "changed".into();
        s.put(&first).unwrap();
        let all = s.entries().unwrap();
        assert_eq!(all.len(), 4);
        assert_eq!(all[0].password, "changed", "order kept on update");
        assert!(s.delete(first.id).unwrap());
        assert!(!s.delete(first.id).unwrap());
        assert_eq!(s.entry(first.id).unwrap(), None);
        assert_eq!(s.entry(v.entries[1].id).unwrap().unwrap(), v.entries[1]);
    }

    #[test]
    fn the_file_is_encrypted_0600_and_a_wrong_key_does_not_open_it() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("vault.db");
        let k = Key::generate();
        let s = Store::create(&p, &k).unwrap();
        s.put(&sample().entries[0]).unwrap();
        s.checkpoint().unwrap();
        drop(s);
        assert_eq!(file_kind(&p).unwrap(), FileKind::Opaque);
        let raw = std::fs::read(&p).unwrap();
        assert!(
            !raw.windows(b"swordfish".len()).any(|w| w == b"swordfish"),
            "no plaintext password on disk"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        assert!(matches!(
            Store::open(&p, &Key::generate()),
            Err(Error::WrongKey)
        ));
        assert!(Store::open(&p, &k).is_ok());
        assert!(matches!(
            Store::open(&t.path().join("nope.db"), &k),
            Err(Error::Missing(_))
        ));
        assert!(Store::create(&p, &k).is_err(), "never over a vault");
    }

    #[test]
    fn without_the_key_sqlite_cannot_read_a_page_so_no_backup_without_it() {
        // Why `yoink serve` copies files instead of using SQLite's backup:
        // the backup reads the source through its pager, and a connection
        // without the key cannot read page 1.
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("vault.db");
        let s = Store::create(&p, &Key::generate()).unwrap();
        s.put(&sample().entries[0]).unwrap();
        let conn = Connection::open_with_flags(&p, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let e = conn
            .query_row("SELECT count(*) FROM sqlite_master", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap_err();
        assert!(e.to_string().contains("not a database"), "{e}");
    }

    #[test]
    fn a_settled_copy_opens_read_only_and_refuses_writes() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("vault.db");
        let k = Key::generate();
        let mut s = Store::create(&p, &k).unwrap();
        s.replace_all(&sample()).unwrap();
        drop(s);
        assert_eq!(settle_copy(&p, &k).unwrap(), 4);
        assert!(!fsutil::with_suffix(&p, "-wal").exists());
        let ro = Store::open_read_only(&p, &k).unwrap();
        assert_eq!(ro.count().unwrap(), 4);
        assert!(ro.put(&Entry::new(Category::Login, "x")).is_err());
        drop(ro);
        assert!(!fsutil::with_suffix(&p, "-wal").exists(), "no side files");
        assert!(!fsutil::with_suffix(&p, "-shm").exists(), "no side files");
        assert!(matches!(
            Store::open_read_only(&p, &Key::generate()),
            Err(Error::WrongKey)
        ));
        assert!(matches!(
            settle_copy(&p, &Key::generate()),
            Err(Error::WrongKey)
        ));
    }

    #[test]
    fn rekey_changes_the_key_and_is_refused_while_another_connection_is_open() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("vault.db");
        let k = Key::generate();
        let mut s = Store::create(&p, &k).unwrap();
        s.replace_all(&sample()).unwrap();
        let other = Store::open(&p, &k).unwrap();
        let k2 = Key::generate();
        let e = s.rekey(&k2).unwrap_err();
        assert!(
            e.to_string().contains("another yoink has the vault open"),
            "{e}"
        );
        drop(other);
        assert!(Store::open(&p, &k).is_ok(), "still the old key");
        s.rekey(&k2).unwrap();
        s.put(&Entry::new(Category::Login, "after")).unwrap();
        drop(s);
        assert!(matches!(Store::open(&p, &k), Err(Error::WrongKey)));
        assert_eq!(Store::open(&p, &k2).unwrap().count().unwrap(), 5);
    }
}
