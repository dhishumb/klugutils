//! The `settings` table: `key -> JSON text`, one row per top-level
//! [`crate::config::Config`] field.

use super::Db;

impl Db {
    pub fn settings_all(&self) -> anyhow::Result<Vec<(String, String)>> {
        let mut st = self
            .conn
            .prepare("SELECT key, value FROM settings ORDER BY key")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn settings_get(&self, key: &str) -> anyhow::Result<Option<String>> {
        Ok(self
            .conn
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
                r.get(0)
            })
            .ok())
    }

    pub fn settings_set(&self, key: &str, value: &str) -> anyhow::Result<()> {
        self.conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [key, value],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_get_all() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(dir.path()).unwrap();
        assert_eq!(db.settings_get("x").unwrap(), None);
        db.settings_set("x", "1").unwrap();
        db.settings_set("x", "2").unwrap();
        db.settings_set("a", "\"s\"").unwrap();
        assert_eq!(db.settings_get("x").unwrap().as_deref(), Some("2"));
        assert_eq!(
            db.settings_all().unwrap(),
            vec![("a".into(), "\"s\"".into()), ("x".into(), "2".into())]
        );
    }
}
