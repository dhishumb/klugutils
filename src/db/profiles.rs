//! Run profiles: a named set of apps with an env and a mode, saved
//! from the Run tab (`p`) and started with one pick (or `issei launch
//! --profile`). The apps are `(project slug, app id)` pairs; a project
//! that is removed or an app that is gone is skipped at launch and
//! said so.

use rusqlite::{OptionalExtension, params};

use super::{Db, now};
use crate::model::{EnvName, Mode, Profile};

impl Db {
    /// Insert or replace the profile named `p.name`; its `id` is
    /// filled in.
    pub fn save_profile(&self, p: &mut Profile) -> anyhow::Result<()> {
        let name = p.name.trim().to_string();
        if name.is_empty() {
            anyhow::bail!("a profile needs a name");
        }
        if p.apps.is_empty() {
            anyhow::bail!("a profile needs at least one app");
        }
        let apps = serde_json::to_string(&p.apps)?;
        self.conn.execute(
            "INSERT INTO profiles (name, env, mode, apps_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(name) DO UPDATE SET env = excluded.env, mode = excluded.mode,
                                            apps_json = excluded.apps_json",
            params![name, p.env.as_str(), p.mode.to_string(), apps, now()],
        )?;
        p.id = self
            .conn
            .query_row("SELECT id FROM profiles WHERE name = ?1", [&name], |r| {
                r.get(0)
            })
            .optional()?;
        p.name = name;
        Ok(())
    }

    pub fn list_profiles(&self) -> anyhow::Result<Vec<Profile>> {
        let mut st = self.conn.prepare(
            "SELECT id, name, env, mode, apps_json, created_at FROM profiles ORDER BY name",
        )?;
        let rows = st.query_map([], profile_row)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn get_profile(&self, name: &str) -> anyhow::Result<Option<Profile>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, name, env, mode, apps_json, created_at FROM profiles
                 WHERE name = ?1 COLLATE NOCASE",
                [name.trim()],
                profile_row,
            )
            .optional()?)
    }

    pub fn delete_profile(&self, name: &str) -> anyhow::Result<bool> {
        let n = self.conn.execute(
            "DELETE FROM profiles WHERE name = ?1 COLLATE NOCASE",
            [name.trim()],
        )?;
        Ok(n > 0)
    }
}

fn profile_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Profile> {
    let apps: String = r.get(4)?;
    Ok(Profile {
        id: Some(r.get(0)?),
        name: r.get(1)?,
        env: r
            .get::<_, String>(2)?
            .parse::<EnvName>()
            .unwrap_or(EnvName::Local),
        mode: r.get::<_, String>(3)?.parse::<Mode>().unwrap_or(Mode::Run),
        apps: serde_json::from_str(&apps).unwrap_or_default(),
        created_at: r.get(5)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_save_replace_list_and_delete() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(dir.path()).unwrap();
        let mut p = Profile {
            id: None,
            name: " checkout ".into(),
            env: EnvName::Qa,
            mode: Mode::Debug,
            apps: vec![("pay".into(), "api".into()), ("web".into(), "web".into())],
            created_at: String::new(),
        };
        db.save_profile(&mut p).unwrap();
        assert!(p.id.is_some());
        assert_eq!(p.name, "checkout");
        let got = db.get_profile("CHECKOUT").unwrap().unwrap();
        assert_eq!(got.env, EnvName::Qa);
        assert_eq!(got.mode, Mode::Debug);
        assert_eq!(got.apps, p.apps);
        // Same name: replaced, same id.
        p.env = EnvName::Dev;
        p.apps.pop();
        let id = p.id;
        db.save_profile(&mut p).unwrap();
        assert_eq!(p.id, id);
        let all = db.list_profiles().unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].env, EnvName::Dev);
        assert_eq!(all[0].apps.len(), 1);
        assert!(
            db.save_profile(&mut Profile {
                apps: vec![],
                ..p.clone()
            })
            .is_err()
        );
        assert!(db.delete_profile("checkout").unwrap());
        assert!(!db.delete_profile("checkout").unwrap());
        assert!(db.list_profiles().unwrap().is_empty());
    }
}
