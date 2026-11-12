//! Noticing writes made outside this connection (the CLI, Pluck, the
//! launch engine's own connection) while the TUI is open: SQLite's
//! `data_version` moves only when another connection commits, and a
//! fingerprint of the tables the views show tells a change the user
//! can see from journal or transcript traffic.

use std::hash::{DefaultHasher, Hash, Hasher};

use rusqlite::types::ValueRef;

use super::Db;

/// What the views show: projects, apps and their env values, run
/// profiles, stories and their repos. Not the run journal, tokens or
/// agent turns, which the TUI's own engines write all the time.
const SHOWN: &[&str] = &[
    "projects",
    "apps",
    "env_vars",
    "profiles",
    "stories",
    "story_repos",
];

/// The fingerprints [`Db::fingerprint`] returns.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Fingerprint {
    /// Over [`SHOWN`].
    pub data: u64,
    /// Over `settings`.
    pub settings: u64,
}

impl Db {
    /// `PRAGMA data_version`: changes when another connection commits
    /// to the store, never for this one's own writes. Cheap.
    pub fn data_version(&self) -> anyhow::Result<i64> {
        Ok(self
            .conn
            .pragma_query_value(None, "data_version", |r| r.get(0))?)
    }

    /// A hash of every row of the tables the views show, and of the
    /// settings. Only compared within one process; never stored.
    pub fn fingerprint(&self) -> anyhow::Result<Fingerprint> {
        let mut h = DefaultHasher::new();
        for t in SHOWN {
            t.hash(&mut h);
            self.hash_rows(t, &mut h)?;
        }
        let data = h.finish();
        let mut h = DefaultHasher::new();
        self.hash_rows("settings", &mut h)?;
        Ok(Fingerprint {
            data,
            settings: h.finish(),
        })
    }

    fn hash_rows(&self, table: &str, h: &mut DefaultHasher) -> anyhow::Result<()> {
        let mut st = self
            .conn
            .prepare(&format!("SELECT * FROM {table} ORDER BY rowid"))?;
        let n = st.column_count();
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            for i in 0..n {
                match r.get_ref(i)? {
                    ValueRef::Null => 0u8.hash(h),
                    ValueRef::Integer(x) => (1u8, x).hash(h),
                    ValueRef::Real(x) => (2u8, x.to_bits()).hash(h),
                    ValueRef::Text(t) => (3u8, t).hash(h),
                    ValueRef::Blob(b) => (4u8, b).hash(h),
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_version_moves_for_other_connections_only() {
        let dir = tempfile::tempdir().unwrap();
        let a = Db::open(dir.path()).unwrap();
        let b = Db::open(dir.path()).unwrap();
        let v0 = a.data_version().unwrap();
        let f0 = a.fingerprint().unwrap();
        a.settings_set("mine", "1").unwrap();
        assert_eq!(a.data_version().unwrap(), v0, "own writes do not count");
        let f1 = a.fingerprint().unwrap();
        assert_eq!(f1.data, f0.data);
        assert_ne!(f1.settings, f0.settings);
        b.settings_set("theirs", "1").unwrap();
        assert_ne!(a.data_version().unwrap(), v0);
        // A write the views do not show leaves the fingerprint alone.
        b.conn()
            .execute(
                "INSERT INTO tokens (key, value, expires_at, fetched_at) VALUES ('k', 'v', 0, 0)",
                [],
            )
            .unwrap();
        let f2 = a.fingerprint().unwrap();
        assert_eq!(f2.data, f1.data);
        b.conn()
            .execute(
                "INSERT INTO stories (key, created_at) VALUES ('DEMO-1', 'now')",
                [],
            )
            .unwrap();
        assert_ne!(a.fingerprint().unwrap().data, f2.data);
    }
}
