//! `env_vars` rows: one per (app, env, key).

use rusqlite::{Row, params};

use super::{Db, now};
use crate::model::{EnvName, EnvVar};

fn var_from_row(r: &Row<'_>) -> rusqlite::Result<EnvVar> {
    Ok(EnvVar {
        key: r.get("key")?,
        value: r.get("value")?,
        position: r.get("position")?,
        comment: r.get("comment")?,
        secret: r.get::<_, i64>("secret")? != 0,
        required: r.get::<_, i64>("required")? != 0,
    })
}

/// One env value with everything lint needs to name it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LintRow {
    pub project_slug: String,
    pub app_row_id: i64,
    pub app_id: String,
    pub port_key: Option<String>,
    pub env: EnvName,
    pub var: EnvVar,
}

impl Db {
    /// All vars of one app in one env, by position.
    pub fn env_list(&self, app_row_id: i64, env: EnvName) -> anyhow::Result<Vec<EnvVar>> {
        let mut st = self.conn.prepare(
            "SELECT key, value, position, comment, secret, required FROM env_vars
             WHERE app_id = ?1 AND env = ?2 ORDER BY position, key",
        )?;
        let rows = st.query_map(params![app_row_id, env.as_str()], var_from_row)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn env_get(
        &self,
        app_row_id: i64,
        env: EnvName,
        key: &str,
    ) -> anyhow::Result<Option<EnvVar>> {
        let mut st = self.conn.prepare(
            "SELECT key, value, position, comment, secret, required FROM env_vars
             WHERE app_id = ?1 AND env = ?2 AND key = ?3",
        )?;
        let mut rows = st.query_map(params![app_row_id, env.as_str(), key], var_from_row)?;
        Ok(rows.next().transpose()?)
    }

    /// Insert or fully replace one var.
    pub fn env_upsert(&self, app_row_id: i64, env: EnvName, v: &EnvVar) -> anyhow::Result<()> {
        self.conn.execute(
            "INSERT INTO env_vars (app_id, env, key, value, position, comment, secret, required, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(app_id, env, key) DO UPDATE SET
                value = excluded.value, position = excluded.position, comment = excluded.comment,
                secret = excluded.secret, required = excluded.required, updated_at = excluded.updated_at",
            params![
                app_row_id,
                env.as_str(),
                v.key,
                v.value,
                v.position,
                v.comment,
                v.secret as i64,
                v.required as i64,
                now()
            ],
        )?;
        Ok(())
    }

    /// Insert a var only if the key is absent (re-sync).
    pub fn env_insert_missing(
        &self,
        app_row_id: i64,
        env: EnvName,
        v: &EnvVar,
    ) -> anyhow::Result<bool> {
        let n = self.conn.execute(
            "INSERT OR IGNORE INTO env_vars (app_id, env, key, value, position, comment, secret, required, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                app_row_id,
                env.as_str(),
                v.key,
                v.value,
                v.position,
                v.comment,
                v.secret as i64,
                v.required as i64,
                now()
            ],
        )?;
        Ok(n > 0)
    }

    /// Change one value; `false` if the key is not there.
    pub fn env_set_value(
        &self,
        app_row_id: i64,
        env: EnvName,
        key: &str,
        value: &str,
    ) -> anyhow::Result<bool> {
        let n = self.conn.execute(
            "UPDATE env_vars SET value = ?4, updated_at = ?5 WHERE app_id = ?1 AND env = ?2 AND key = ?3",
            params![app_row_id, env.as_str(), key, value, now()],
        )?;
        Ok(n > 0)
    }

    /// Mark `key` secret (masked in the grid) or not, in every env of
    /// the app; how many rows changed.
    pub fn env_set_secret(
        &self,
        app_row_id: i64,
        key: &str,
        secret: bool,
    ) -> anyhow::Result<usize> {
        Ok(self.conn.execute(
            "UPDATE env_vars SET secret = ?3, updated_at = ?4 WHERE app_id = ?1 AND key = ?2",
            params![app_row_id, key, secret as i64, now()],
        )?)
    }

    /// Remove `key` from every env of the app; how many rows went.
    pub fn env_remove_key(&self, app_row_id: i64, key: &str) -> anyhow::Result<usize> {
        Ok(self.conn.execute(
            "DELETE FROM env_vars WHERE app_id = ?1 AND key = ?2",
            params![app_row_id, key],
        )?)
    }

    /// Remove `key` from one env only.
    pub fn env_remove(&self, app_row_id: i64, env: EnvName, key: &str) -> anyhow::Result<bool> {
        Ok(self.conn.execute(
            "DELETE FROM env_vars WHERE app_id = ?1 AND env = ?2 AND key = ?3",
            params![app_row_id, env.as_str(), key],
        )? > 0)
    }

    /// Remove `keys` from one env, all or nothing: when any of them is
    /// not there nothing is removed and the missing ones come back as
    /// the error.
    pub fn env_remove_many(
        &self,
        app_row_id: i64,
        env: EnvName,
        keys: &[String],
    ) -> anyhow::Result<Result<(), Vec<String>>> {
        let tx = self.conn.unchecked_transaction()?;
        let mut missing = Vec::new();
        for key in keys {
            let n = tx.execute(
                "DELETE FROM env_vars WHERE app_id = ?1 AND env = ?2 AND key = ?3",
                params![app_row_id, env.as_str(), key],
            )?;
            if n == 0 {
                missing.push(key.clone());
            }
        }
        if missing.is_empty() {
            tx.commit()?;
            Ok(Ok(()))
        } else {
            tx.rollback()?;
            Ok(Err(missing))
        }
    }

    /// Copy every value of `from` into `to` for one app (keys missing in
    /// `to` are created). Returns how many rows were written.
    pub fn env_copy(&self, app_row_id: i64, from: EnvName, to: EnvName) -> anyhow::Result<usize> {
        let vars = self.env_list(app_row_id, from)?;
        let tx = self.conn.unchecked_transaction()?;
        for v in &vars {
            tx.execute(
                "INSERT INTO env_vars (app_id, env, key, value, position, comment, secret, required, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT(app_id, env, key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
                params![
                    app_row_id,
                    to.as_str(),
                    v.key,
                    v.value,
                    v.position,
                    v.comment,
                    v.secret as i64,
                    v.required as i64,
                    now()
                ],
            )?;
        }
        tx.commit()?;
        Ok(vars.len())
    }

    /// Set (or create) `key = value` in `env` for each of `app_row_ids`.
    /// Returns how many apps were touched.
    pub fn env_set_across(
        &self,
        app_row_ids: &[i64],
        env: EnvName,
        key: &str,
        value: &str,
    ) -> anyhow::Result<usize> {
        let tx = self.conn.unchecked_transaction()?;
        let mut n = 0;
        for id in app_row_ids {
            let pos: i64 = tx.query_row(
                "SELECT coalesce(max(position), -1) + 1 FROM env_vars WHERE app_id = ?1 AND env = ?2",
                params![id, env.as_str()],
                |r| r.get(0),
            )?;
            n += tx.execute(
                "INSERT INTO env_vars (app_id, env, key, value, position, comment, secret, required, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, NULL, ?6, 0, ?7)
                 ON CONFLICT(app_id, env, key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
                params![
                    id,
                    env.as_str(),
                    key,
                    value,
                    pos,
                    crate::envfile::is_secret_pair(key, value) as i64,
                    now()
                ],
            )?;
        }
        tx.commit()?;
        Ok(n)
    }

    /// Every var of every app of every project, for lint and set-across.
    pub fn env_all(&self) -> anyhow::Result<Vec<LintRow>> {
        let mut st = self.conn.prepare(
            "SELECT p.slug, a.id AS app_row_id, a.app_id, a.port_key, e.env,
                    e.key, e.value, e.position, e.comment, e.secret, e.required
             FROM env_vars e JOIN apps a ON a.id = e.app_id JOIN projects p ON p.id = a.project_id
             ORDER BY p.slug, a.position, e.env, e.position",
        )?;
        let rows = st.query_map([], |r| {
            let env: String = r.get("env")?;
            Ok(LintRow {
                project_slug: r.get("slug")?,
                app_row_id: r.get("app_row_id")?,
                app_id: r.get("app_id")?,
                port_key: r.get("port_key")?,
                env: env.parse().unwrap_or(EnvName::Local),
                var: var_from_row(r)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{App, AppKind, Project};
    use std::path::PathBuf;

    fn db_with_app() -> (tempfile::TempDir, Db, i64) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(dir.path()).unwrap();
        let mut p = Project {
            id: None,
            slug: "p".into(),
            name: "p".into(),
            root: PathBuf::from("/tmp/p"),
            apps: vec![App::new("a", ".", AppKind::Node)],
            added_at: String::new(),
        };
        db.insert_project(&mut p).unwrap();
        let id = p.apps[0].id.unwrap();
        (dir, db, id)
    }

    #[test]
    fn remove_many_is_all_or_nothing() {
        let (_d, db, id) = db_with_app();
        db.env_upsert(id, EnvName::Dev, &EnvVar::new("A", "1"))
            .unwrap();
        db.env_upsert(id, EnvName::Dev, &EnvVar::new("B", "2"))
            .unwrap();
        let r = db
            .env_remove_many(id, EnvName::Dev, &["A".into(), "NOPE".into()])
            .unwrap();
        assert_eq!(r, Err(vec!["NOPE".to_string()]));
        assert!(
            db.env_get(id, EnvName::Dev, "A").unwrap().is_some(),
            "rolled back"
        );
        let r = db
            .env_remove_many(id, EnvName::Dev, &["A".into(), "B".into()])
            .unwrap();
        assert_eq!(r, Ok(()));
        assert!(db.env_list(id, EnvName::Dev).unwrap().is_empty());
    }

    #[test]
    fn upsert_get_set_remove() {
        let (_d, db, id) = db_with_app();
        let mut v = EnvVar::new("PORT", "3000");
        v.comment = Some("# port".into());
        v.required = true;
        db.env_upsert(id, EnvName::Local, &v).unwrap();
        db.env_upsert(id, EnvName::Local, &EnvVar::new("API_KEY", ""))
            .unwrap();
        let got = db.env_get(id, EnvName::Local, "PORT").unwrap().unwrap();
        assert_eq!(got, v);
        assert!(
            db.env_get(id, EnvName::Local, "API_KEY")
                .unwrap()
                .unwrap()
                .secret
        );
        assert!(
            db.env_set_value(id, EnvName::Local, "PORT", "3100")
                .unwrap()
        );
        assert!(!db.env_set_value(id, EnvName::Dev, "PORT", "1").unwrap());
        assert_eq!(
            db.env_get(id, EnvName::Local, "PORT")
                .unwrap()
                .unwrap()
                .value,
            "3100"
        );
        assert!(
            !db.env_insert_missing(id, EnvName::Local, &EnvVar::new("PORT", "9"))
                .unwrap()
        );
        assert!(
            db.env_insert_missing(id, EnvName::Dev, &EnvVar::new("PORT", "9"))
                .unwrap()
        );
        assert_eq!(db.env_list(id, EnvName::Local).unwrap().len(), 2);
        assert_eq!(db.env_remove_key(id, "PORT").unwrap(), 2);
        assert!(db.env_remove(id, EnvName::Local, "API_KEY").unwrap());
        assert!(db.env_all().unwrap().is_empty());
    }

    #[test]
    fn copy_and_set_across() {
        let (_d, db, id) = db_with_app();
        db.env_upsert(id, EnvName::Local, &EnvVar::new("A", "1"))
            .unwrap();
        db.env_upsert(id, EnvName::Local, &EnvVar::new("B", "2"))
            .unwrap();
        db.env_upsert(id, EnvName::Qa, &EnvVar::new("A", "old"))
            .unwrap();
        assert_eq!(db.env_copy(id, EnvName::Local, EnvName::Qa).unwrap(), 2);
        let qa = db.env_list(id, EnvName::Qa).unwrap();
        assert_eq!(
            qa.iter()
                .map(|v| (v.key.as_str(), v.value.as_str()))
                .collect::<Vec<_>>(),
            vec![("A", "1"), ("B", "2")]
        );

        assert_eq!(
            db.env_set_across(&[id], EnvName::Prod, "API_BASE_URL", "https://x")
                .unwrap(),
            1
        );
        let prod = db.env_list(id, EnvName::Prod).unwrap();
        assert_eq!(prod.len(), 1);
        assert_eq!(prod[0].value, "https://x");
        let all = db.env_all().unwrap();
        assert_eq!(all.len(), 5);
        assert!(all.iter().all(|r| r.project_slug == "p" && r.app_id == "a"));
    }
}
