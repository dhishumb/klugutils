//! Run profiles: a named set of apps with an env and a mode, saved
//! from the run tab (`p`) and started with one pick (or `issei launch
//! --profile`). The apps are `(project slug, app id)` pairs; a project
//! that is removed or an app that is gone is skipped at launch and
//! said so.
//!
//! Every app gets a default profile when it is stored (named after the
//! app, else `slug/app`; local, run; `default` set). Removing an app or
//! a project drops it from every profile, and a profile left with no
//! apps goes; renaming a project follows into every profile.

use rusqlite::{OptionalExtension, params};

use super::{Db, now};
use crate::model::{EnvName, Mode, Profile};

impl Db {
    /// Insert or replace the profile named `p.name`; its `id` is
    /// filled in. This is the user's save: the profile is not a
    /// default one after it, whatever it was.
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
            "INSERT INTO profiles (name, env, mode, apps_json, created_at, is_default)
             VALUES (?1, ?2, ?3, ?4, ?5, 0)
             ON CONFLICT(name) DO UPDATE SET env = excluded.env, mode = excluded.mode,
                                            apps_json = excluded.apps_json, is_default = 0",
            params![name, p.env_name(), p.mode.to_string(), apps, now()],
        )?;
        p.id = self
            .conn
            .query_row("SELECT id FROM profiles WHERE name = ?1", [&name], |r| {
                r.get(0)
            })
            .optional()?;
        p.name = name;
        p.default = false;
        Ok(())
    }

    pub fn list_profiles(&self) -> anyhow::Result<Vec<Profile>> {
        let mut st = self.conn.prepare(
            "SELECT id, name, env, mode, apps_json, created_at, is_default FROM profiles
             ORDER BY name",
        )?;
        let rows = st.query_map([], profile_row)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn get_profile(&self, name: &str) -> anyhow::Result<Option<Profile>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, name, env, mode, apps_json, created_at, is_default FROM profiles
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

    /// Keep only the `(slug, app)` pairs `keep` says yes to, in every
    /// profile; a profile left with none is deleted. Returns how many
    /// profiles changed.
    pub(crate) fn prune_profiles(
        conn: &rusqlite::Connection,
        keep: impl Fn(&str, &str) -> bool,
    ) -> anyhow::Result<usize> {
        let mut changed = 0;
        for p in all_profiles(conn)? {
            let apps: Vec<(String, String)> =
                p.apps.iter().filter(|(s, a)| keep(s, a)).cloned().collect();
            if apps.len() == p.apps.len() {
                continue;
            }
            if apps.is_empty() {
                conn.execute("DELETE FROM profiles WHERE id = ?1", [p.id])?;
            } else {
                set_apps(conn, p.id, &apps)?;
            }
            changed += 1;
        }
        Ok(changed)
    }

    /// The app `from` of project `slug` was folded into `into`: the
    /// default profile made for `from` goes; every other profile names
    /// `into` where it named `from`, once, at the first place either
    /// was. Returns how many profiles changed.
    pub(crate) fn fold_in_profiles(
        conn: &rusqlite::Connection,
        slug: &str,
        from: &str,
        into: &str,
    ) -> anyhow::Result<usize> {
        let mut changed = 0;
        for p in all_profiles(conn)? {
            if !p.apps.iter().any(|(s, a)| s == slug && a == from) {
                continue;
            }
            if p.default && p.apps.len() == 1 {
                conn.execute("DELETE FROM profiles WHERE id = ?1", [p.id])?;
                changed += 1;
                continue;
            }
            let mut apps: Vec<(String, String)> = Vec::new();
            for (s, a) in p.apps {
                let pair = if s == slug && a == from {
                    (s, into.to_string())
                } else {
                    (s, a)
                };
                if !apps.contains(&pair) {
                    apps.push(pair);
                }
            }
            set_apps(conn, p.id, &apps)?;
            changed += 1;
        }
        Ok(changed)
    }

    /// A project's slug changed: every profile follows.
    pub(crate) fn rename_in_profiles(
        conn: &rusqlite::Connection,
        from: &str,
        to: &str,
    ) -> anyhow::Result<()> {
        for p in all_profiles(conn)? {
            if !p.apps.iter().any(|(s, _)| s == from) {
                continue;
            }
            let apps: Vec<(String, String)> = p
                .apps
                .into_iter()
                .map(|(s, a)| (if s == from { to.to_string() } else { s }, a))
                .collect();
            set_apps(conn, p.id, &apps)?;
        }
        Ok(())
    }
}

/// The default profile of a newly stored app: named after the app if
/// no profile has that name, else `slug/app`; local, run. Nothing when
/// both names are taken.
pub(crate) fn add_default_profile(
    conn: &rusqlite::Connection,
    slug: &str,
    app_id: &str,
) -> anyhow::Result<()> {
    let taken = |name: &str| -> rusqlite::Result<bool> {
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM profiles WHERE name = ?1 COLLATE NOCASE)",
            [name],
            |r| r.get(0),
        )
    };
    let name = if !taken(app_id)? {
        app_id.to_string()
    } else {
        let qualified = format!("{slug}/{app_id}");
        if taken(&qualified)? {
            return Ok(());
        }
        qualified
    };
    let apps = serde_json::to_string(&[(slug, app_id)])?;
    conn.execute(
        "INSERT INTO profiles (name, env, mode, apps_json, created_at, is_default)
         VALUES (?1, ?2, ?3, ?4, ?5, 1)",
        params![
            name,
            EnvName::Local.as_str(),
            Mode::Run.to_string(),
            apps,
            now()
        ],
    )?;
    Ok(())
}

fn all_profiles(conn: &rusqlite::Connection) -> anyhow::Result<Vec<Profile>> {
    let mut st = conn.prepare(
        "SELECT id, name, env, mode, apps_json, created_at, is_default FROM profiles ORDER BY id",
    )?;
    let rows = st.query_map([], profile_row)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn set_apps(
    conn: &rusqlite::Connection,
    id: Option<i64>,
    apps: &[(String, String)],
) -> anyhow::Result<()> {
    conn.execute(
        "UPDATE profiles SET apps_json = ?2 WHERE id = ?1",
        params![id, serde_json::to_string(apps)?],
    )?;
    Ok(())
}

fn profile_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Profile> {
    let apps: String = r.get(4)?;
    let mut p = Profile {
        id: Some(r.get(0)?),
        name: r.get(1)?,
        env: EnvName::Local,
        db_env: None,
        mode: r.get::<_, String>(3)?.parse::<Mode>().unwrap_or(Mode::Run),
        apps: serde_json::from_str(&apps).unwrap_or_default(),
        created_at: r.get(5)?,
        default: r.get(6)?,
    };
    // The env by its real name (6.0.0): one of the four, or a store
    // environment's (`xq1`).
    let env: String = r.get(2)?;
    if !env.trim().is_empty() {
        p.set_env_name(env.trim());
    }
    Ok(p)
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
            db_env: None,
            mode: Mode::Debug,
            apps: vec![("pay".into(), "api".into()), ("web".into(), "web".into())],
            created_at: String::new(),
            default: true,
        };
        db.save_profile(&mut p).unwrap();
        assert!(p.id.is_some());
        assert_eq!(p.name, "checkout");
        assert!(!p.default, "a save is the user's");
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

    fn project(slug: &str, apps: &[&str]) -> crate::model::Project {
        crate::model::Project {
            id: None,
            slug: slug.into(),
            name: slug.into(),
            root: std::path::PathBuf::from(format!("/tmp/{slug}")),
            apps: apps
                .iter()
                .map(|a| crate::model::App::new(*a, *a, crate::model::AppKind::Node))
                .collect(),
            added_at: String::new(),
        }
    }

    fn names(db: &Db) -> Vec<(String, bool)> {
        db.list_profiles()
            .unwrap()
            .into_iter()
            .map(|p| (p.name, p.default))
            .collect()
    }

    #[test]
    fn every_stored_app_gets_a_default_profile() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(dir.path()).unwrap();
        let mut pay = project("pay", &["api", "web"]);
        db.insert_project(&mut pay).unwrap();
        let api = db.get_profile("api").unwrap().unwrap();
        assert_eq!(api.apps, vec![("pay".to_string(), "api".to_string())]);
        assert_eq!(
            (api.env, api.mode, api.default),
            (EnvName::Local, Mode::Run, true)
        );
        // The same app id in another project: the name is taken, so
        // `slug/app`; an app a rescan adds gets one too.
        let mut shop = project("shop", &["api"]);
        db.insert_project(&mut shop).unwrap();
        let mut worker = crate::model::App::new("worker", "w", crate::model::AppKind::Node);
        db.insert_app(shop.id.unwrap(), &mut worker).unwrap();
        assert_eq!(
            names(&db),
            vec![
                ("api".into(), true),
                ("shop/api".into(), true),
                ("web".into(), true),
                ("worker".into(), true),
            ]
        );
        assert_eq!(
            db.get_profile("shop/api").unwrap().unwrap().apps,
            vec![("shop".to_string(), "api".to_string())]
        );
        // A save under a default's name makes it the user's.
        let mut mine = db.get_profile("web").unwrap().unwrap();
        mine.apps.push(("shop".into(), "worker".into()));
        db.save_profile(&mut mine).unwrap();
        assert!(!db.get_profile("web").unwrap().unwrap().default);
        // A rename follows into every profile.
        db.rename_project("shop", "store").unwrap();
        assert_eq!(
            db.get_profile("web").unwrap().unwrap().apps[1],
            ("store".to_string(), "worker".to_string())
        );
        // Removing an app drops it everywhere; an empty profile goes.
        let worker_id = db.get_project("store").unwrap().unwrap().apps[1]
            .id
            .unwrap();
        db.delete_app(worker_id).unwrap();
        assert!(db.get_profile("worker").unwrap().is_none());
        assert_eq!(db.get_profile("web").unwrap().unwrap().apps.len(), 1);
        // Removing a project: the same for each of its apps.
        db.delete_project("pay").unwrap();
        assert_eq!(names(&db), vec![("shop/api".into(), true)]);
    }

    #[test]
    fn a_store_from_before_v11_seeds_its_defaults_once() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("issei");
        let db = Db::open(&root).unwrap();
        db.insert_project(&mut project("pay", &["api", "web"]))
            .unwrap();
        db.insert_project(&mut project("shop", &["api"])).unwrap();
        // A v10 store: no defaults, the user's own profile named `web`.
        db.conn().execute_batch("DELETE FROM profiles;").unwrap();
        db.save_profile(&mut Profile {
            id: None,
            name: "web".into(),
            env: EnvName::Qa,
            db_env: None,
            mode: Mode::Debug,
            apps: vec![("shop".into(), "api".into())],
            created_at: String::new(),
            default: false,
        })
        .unwrap();
        db.conn()
            .execute_batch(&format!(
                "{} {} {} ALTER TABLE profiles DROP COLUMN is_default; {} PRAGMA user_version = 10;",
                super::super::tests::UNDO_V17,
                super::super::tests::UNDO_V16,
                super::super::tests::UNDO_V15,
                super::super::tests::UNDO_V12
            ))
            .unwrap();
        drop(db);
        // `store check` is a dry run: nothing seeded.
        let c = super::super::upgrade::check(&root).unwrap();
        assert!(c.would_migrate_schema, "{c:?}");
        let k = super::super::key::load(&root).unwrap().unwrap();
        let conn = super::super::open_encrypted(&root.join("issei.db"), &k).unwrap();
        let n: i64 = conn
            .query_row("SELECT count(*) FROM profiles", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1);
        drop(conn);

        let db = Db::open(&root).unwrap();
        assert_eq!(db.schema_version().unwrap(), super::super::SCHEMA_VERSION);
        assert_eq!(
            names(&db),
            vec![
                ("api".into(), true),
                ("pay/web".into(), true),
                ("shop/api".into(), true),
                ("web".into(), false),
            ]
        );
        let web = db.get_profile("web").unwrap().unwrap();
        assert_eq!((web.env, web.mode), (EnvName::Qa, Mode::Debug));
        assert_eq!(
            db.get_profile("pay/web").unwrap().unwrap().apps,
            vec![("pay".to_string(), "web".to_string())]
        );
        // One deleted stays deleted: the seed ran with the migration.
        assert!(db.delete_profile("api").unwrap());
        drop(db);
        let db = Db::open(&root).unwrap();
        assert!(db.get_profile("api").unwrap().is_none());
        assert_eq!(names(&db).len(), 3);
    }
}
