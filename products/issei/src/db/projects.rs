//! `projects` and `apps` rows ⇄ [`Project`] / [`App`].

use std::path::{Path, PathBuf};

use anyhow::Context;
use rusqlite::{OptionalExtension, Row, params};

use super::{Db, now};
use crate::model::{App, AppKind, AppRole, DebugKind, EnvPolicy, Project, slugify};

fn json_vec(v: &[String]) -> String {
    serde_json::to_string(v).expect("Vec<String> serializes")
}

fn vec_json(s: &str) -> Vec<String> {
    serde_json::from_str(s).unwrap_or_default()
}

fn parse_text<T: std::str::FromStr<Err = String>>(s: String, what: &str) -> rusqlite::Result<T> {
    s.parse().map_err(|e: String| {
        rusqlite::Error::FromSqlConversionFailure(
            0,
            rusqlite::types::Type::Text,
            format!("{what}: {e}").into(),
        )
    })
}

fn app_from_row(r: &Row<'_>) -> rusqlite::Result<App> {
    Ok(App {
        id: Some(r.get("id")?),
        app_id: r.get("app_id")?,
        name: r.get("name")?,
        dir: PathBuf::from(r.get::<_, String>("dir")?),
        kind: parse_text::<AppKind>(r.get("kind")?, "kind")?,
        role: parse_text::<AppRole>(r.get("role")?, "role")?,
        enabled: r.get::<_, i64>("enabled")? != 0,
        sample: r.get::<_, Option<String>>("sample")?.map(PathBuf::from),
        env_target: PathBuf::from(r.get::<_, String>("env_target")?),
        port_key: r.get("port_key")?,
        default_port: r
            .get::<_, Option<i64>>("default_port")?
            .and_then(|p| u16::try_from(p).ok()),
        run: vec_json(&r.get::<_, String>("run_json")?),
        test: vec_json(&r.get::<_, String>("test_json")?),
        debug: vec_json(&r.get::<_, String>("debug_json")?),
        debug_pre: vec_json(&r.get::<_, String>("debug_pre_json")?),
        debug_kind: parse_text::<DebugKind>(r.get("debug_kind")?, "debug_kind")?,
        debug_program: r.get("debug_program")?,
        required_keys: vec_json(&r.get::<_, String>("required_json")?),
        env_policy: match r.get::<_, Option<String>>("env_policy")? {
            Some(s) if !s.is_empty() => Some(parse_text::<EnvPolicy>(s, "env_policy")?),
            _ => None,
        },
        venv: r
            .get::<_, Option<String>>("venv")?
            .as_deref()
            .unwrap_or("")
            .parse()
            .unwrap_or_default(),
        venv_activate: r.get::<_, i64>("venv_activate")? != 0,
        debug_from: r.get("debug_from")?,
        // NULL (or anything this issei does not know) = auto.
        native_debug: r
            .get::<_, Option<String>>("native_debug")?
            .as_deref()
            .unwrap_or("")
            .parse()
            .unwrap_or_default(),
    })
}

const APP_COLS: &str =
    "id, app_id, name, dir, kind, role, enabled, sample, env_target, port_key, default_port,
    run_json, test_json, debug_json, debug_pre_json, debug_kind, debug_program, required_json,
    env_policy, venv, venv_activate, debug_from, native_debug";

impl Db {
    /// A slug for `root` that no stored project uses: the directory name,
    /// then `-2`, `-3`, …
    pub fn free_slug(&self, root: &Path) -> anyhow::Result<String> {
        let base = slugify(
            root.file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("project"),
        );
        let taken: Vec<String> = {
            let mut st = self.conn.prepare("SELECT slug FROM projects")?;
            let rows = st.query_map([], |r| r.get(0))?;
            rows.collect::<Result<_, _>>()?
        };
        if !taken.contains(&base) {
            return Ok(base);
        }
        for n in 2.. {
            let s = format!("{base}-{n}");
            if !taken.contains(&s) {
                return Ok(s);
            }
        }
        unreachable!()
    }

    /// Insert a project and its apps in one transaction; fills the ids.
    /// The root must not already be stored.
    pub fn insert_project(&self, p: &mut Project) -> anyhow::Result<()> {
        if p.added_at.is_empty() {
            p.added_at = now();
        }
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO projects (slug, name, root, added_at) VALUES (?1, ?2, ?3, ?4)",
            params![p.slug, p.name, p.root.display().to_string(), p.added_at],
        )
        .with_context(|| format!("insert project {}", p.slug))?;
        p.id = Some(tx.last_insert_rowid());
        for (i, a) in p.apps.iter_mut().enumerate() {
            insert_app(&tx, p.id.unwrap(), a, i as i64)?;
            super::profiles::add_default_profile(&tx, &p.slug, &a.app_id)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Add one app to a stored project (and its default profile).
    pub fn insert_app(&self, project_id: i64, a: &mut App) -> anyhow::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        let (pos, slug): (i64, String) = tx.query_row(
            "SELECT (SELECT coalesce(max(position), -1) + 1 FROM apps WHERE project_id = ?1),
                    slug FROM projects WHERE id = ?1",
            [project_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        insert_app(&tx, project_id, a, pos)?;
        super::profiles::add_default_profile(&tx, &slug, &a.app_id)?;
        tx.commit()?;
        Ok(())
    }

    /// Rewrite every editable field of an app (by its row id).
    pub fn update_app(&self, a: &App) -> anyhow::Result<()> {
        let id = a.id.context("update_app: app has no id")?;
        self.conn.execute(
            "UPDATE apps SET name=?2, dir=?3, kind=?4, role=?5, enabled=?6, sample=?7, env_target=?8,
             port_key=?9, default_port=?10, run_json=?11, test_json=?12, debug_json=?13,
             debug_pre_json=?14, debug_kind=?15, debug_program=?16, required_json=?17,
             env_policy=?18, venv=?19, venv_activate=?20, debug_from=?21, native_debug=?22
             WHERE id = ?1",
            params![
                id,
                a.name,
                a.dir.display().to_string(),
                a.kind.to_string(),
                a.role.to_string(),
                a.enabled as i64,
                a.sample.as_ref().map(|p| p.display().to_string()),
                a.env_target.display().to_string(),
                a.port_key,
                a.default_port.map(i64::from),
                json_vec(&a.run),
                json_vec(&a.test),
                json_vec(&a.debug),
                json_vec(&a.debug_pre),
                a.debug_kind.to_string(),
                a.debug_program,
                json_vec(&a.required_keys),
                a.env_policy.map(|p| p.to_string()),
                venv_text(&a.venv),
                a.venv_activate as i64,
                a.debug_from,
                native_text(a.native_debug),
            ],
        )?;
        Ok(())
    }

    /// Remove an app and its env values; it leaves every profile (one
    /// left empty goes).
    pub fn delete_app(&self, app_row_id: i64) -> anyhow::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        let gone: Option<(String, String)> = tx
            .query_row(
                "SELECT p.slug, a.app_id FROM apps a JOIN projects p ON p.id = a.project_id
                 WHERE a.id = ?1",
                [app_row_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        tx.execute("DELETE FROM apps WHERE id = ?1", [app_row_id])?;
        if let Some((slug, app)) = gone {
            Db::prune_profiles(&tx, |s, a| !(s == slug && a == app))?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Fold the app `from` of project `slug` into `into` (one program,
    /// one app: `crate::fold`): `into` as given is stored, it gets every
    /// env value it lacks from `from` (a blank one of its own filled by
    /// `from`'s), every profile that named `from` names `into` (once, at
    /// the first place either was; `from`'s own default profile goes),
    /// and `from` goes. The caller holds the transaction.
    pub fn fold_app(&self, slug: &str, from: &App, into: &App) -> anyhow::Result<()> {
        let from_id = from.id.context("fold_app: the folded app has no id")?;
        let into_id = into.id.context("fold_app: the app kept has no id")?;
        self.update_app(into)?;
        self.conn.execute(
            "UPDATE env_vars AS t
                SET value = (SELECT f.value FROM env_vars f
                             WHERE f.app_id = ?1 AND f.env = t.env AND f.key = t.key),
                    secret = max(t.secret, (SELECT f.secret FROM env_vars f
                             WHERE f.app_id = ?1 AND f.env = t.env AND f.key = t.key)),
                    updated_at = ?3
              WHERE t.app_id = ?2 AND t.value = ''
                AND EXISTS (SELECT 1 FROM env_vars f
                            WHERE f.app_id = ?1 AND f.env = t.env AND f.key = t.key
                              AND f.value <> '')",
            params![from_id, into_id, now()],
        )?;
        self.conn.execute(
            "INSERT OR IGNORE INTO env_vars
                (app_id, env, key, value, position, comment, secret, required, updated_at)
             SELECT ?2, env, key, value, position + 10000, comment, secret, required, updated_at
               FROM env_vars WHERE app_id = ?1",
            params![from_id, into_id],
        )?;
        Db::fold_in_profiles(&self.conn, slug, &from.app_id, &into.app_id)?;
        self.conn
            .execute("DELETE FROM apps WHERE id = ?1", [from_id])?;
        Ok(())
    }

    /// Every project with its apps, by slug.
    pub fn list_projects(&self) -> anyhow::Result<Vec<Project>> {
        let mut st = self
            .conn
            .prepare("SELECT id, slug, name, root, added_at FROM projects ORDER BY slug")?;
        let mut projects: Vec<Project> = st
            .query_map([], |r| {
                Ok(Project {
                    id: Some(r.get(0)?),
                    slug: r.get(1)?,
                    name: r.get(2)?,
                    root: PathBuf::from(r.get::<_, String>(3)?),
                    apps: Vec::new(),
                    added_at: r.get(4)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        for p in &mut projects {
            p.apps = self.apps_of(p.id.unwrap())?;
        }
        Ok(projects)
    }

    pub fn get_project(&self, slug: &str) -> anyhow::Result<Option<Project>> {
        let p = self
            .conn
            .query_row(
                "SELECT id, slug, name, root, added_at FROM projects WHERE slug = ?1",
                [slug],
                |r| {
                    Ok(Project {
                        id: Some(r.get(0)?),
                        slug: r.get(1)?,
                        name: r.get(2)?,
                        root: PathBuf::from(r.get::<_, String>(3)?),
                        apps: Vec::new(),
                        added_at: r.get(4)?,
                    })
                },
            )
            .optional()?;
        match p {
            Some(mut p) => {
                p.apps = self.apps_of(p.id.unwrap())?;
                Ok(Some(p))
            }
            None => Ok(None),
        }
    }

    /// The stored project whose root is `root`, if any.
    pub fn project_by_root(&self, root: &Path) -> anyhow::Result<Option<Project>> {
        let slug: Option<String> = self
            .conn
            .query_row(
                "SELECT slug FROM projects WHERE root = ?1",
                [root.display().to_string()],
                |r| r.get(0),
            )
            .optional()?;
        match slug {
            Some(s) => self.get_project(&s),
            None => Ok(None),
        }
    }

    /// Give a project a new slug: the name it goes by everywhere (the
    /// sidebar, the CLI, stories). Returns the slug as stored (slugified).
    pub fn rename_project(&self, slug: &str, new: &str) -> anyhow::Result<String> {
        if new.trim().is_empty() {
            anyhow::bail!("the alias is empty");
        }
        let new = slugify(new);
        if new == slug {
            return Ok(new);
        }
        if self.get_project(&new)?.is_some() {
            anyhow::bail!("`{new}` is already a project");
        }
        let tx = self.conn.unchecked_transaction()?;
        let n = tx.execute(
            "UPDATE projects SET slug = ?2 WHERE slug = ?1",
            params![slug, new],
        )?;
        if n == 0 {
            anyhow::bail!("no project `{slug}`");
        }
        Db::rename_in_profiles(&tx, slug, &new)?;
        tx.commit()?;
        // The master list names projects by slug.
        self.rebuild_master()?;
        Ok(new)
    }

    /// Remove a project, its apps and env values; its apps leave every
    /// profile (one left empty goes). `true` if it existed.
    pub fn delete_project(&self, slug: &str) -> anyhow::Result<bool> {
        let tx = self.conn.unchecked_transaction()?;
        let n = tx.execute("DELETE FROM projects WHERE slug = ?1", [slug])?;
        if n > 0 {
            Db::prune_profiles(&tx, |s, _| s != slug)?;
        }
        tx.commit()?;
        if n > 0 {
            // Its env leaves the master list (its rows went with it).
            self.rebuild_master()?;
        }
        Ok(n > 0)
    }

    fn apps_of(&self, project_id: i64) -> anyhow::Result<Vec<App>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT {APP_COLS} FROM apps WHERE project_id = ?1 ORDER BY position, id"
        ))?;
        let rows = st.query_map([project_id], app_from_row)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

fn insert_app(
    conn: &rusqlite::Connection,
    project_id: i64,
    a: &mut App,
    pos: i64,
) -> anyhow::Result<()> {
    conn.execute(
        "INSERT INTO apps (project_id, app_id, name, dir, kind, role, enabled, sample, env_target,
            port_key, default_port, run_json, test_json, debug_json, debug_pre_json, debug_kind,
            debug_program, required_json, position, env_policy, venv, venv_activate, debug_from,
            native_debug)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24)",
        params![
            project_id,
            a.app_id,
            a.name,
            a.dir.display().to_string(),
            a.kind.to_string(),
            a.role.to_string(),
            a.enabled as i64,
            a.sample.as_ref().map(|p| p.display().to_string()),
            a.env_target.display().to_string(),
            a.port_key,
            a.default_port.map(i64::from),
            json_vec(&a.run),
            json_vec(&a.test),
            json_vec(&a.debug),
            json_vec(&a.debug_pre),
            a.debug_kind.to_string(),
            a.debug_program,
            json_vec(&a.required_keys),
            pos,
            a.env_policy.map(|p| p.to_string()),
            venv_text(&a.venv),
            a.venv_activate as i64,
            a.debug_from,
            native_text(a.native_debug),
        ],
    )
    .with_context(|| format!("insert app {}", a.app_id))?;
    a.id = Some(conn.last_insert_rowid());
    Ok(())
}

/// The native debug setting's column: NULL for the default (`auto`).
fn native_text(n: crate::model::NativeDebug) -> Option<&'static str> {
    (n != crate::model::NativeDebug::Auto).then(|| n.as_str())
}

/// The venv setting's column: NULL for the default.
fn venv_text(v: &crate::model::VenvSetting) -> Option<String> {
    match v {
        crate::model::VenvSetting::Auto => None,
        other => Some(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AppKind, AppRole, EnvName, EnvVar};

    fn project(root: &str) -> Project {
        let mut api = App::new("api", "services/api", AppKind::Node);
        api.run = vec!["pnpm".into(), "run".into(), "dev".into()];
        api.port_key = Some("PORT".into());
        api.default_port = Some(3000);
        let mut tests = App::new("e2e", ".", AppKind::Locust);
        tests.role = AppRole::Task;
        Project {
            id: None,
            slug: "demo".into(),
            name: "demo".into(),
            root: PathBuf::from(root),
            apps: vec![api, tests],
            added_at: String::new(),
        }
    }

    #[test]
    fn insert_list_update_delete_cascade() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(dir.path()).unwrap();
        let mut p = project("/tmp/demo");
        db.insert_project(&mut p).unwrap();
        assert!(p.id.is_some());
        assert!(p.apps.iter().all(|a| a.id.is_some()));
        assert!(!p.added_at.is_empty());

        let listed = db.list_projects().unwrap();
        assert_eq!(listed, vec![p.clone()]);
        assert_eq!(db.get_project("demo").unwrap(), Some(p.clone()));
        assert_eq!(
            db.project_by_root(Path::new("/tmp/demo"))
                .unwrap()
                .unwrap()
                .slug,
            "demo"
        );
        assert_eq!(db.get_project("nope").unwrap(), None);

        let mut api = p.apps[0].clone();
        api.role = AppRole::Task;
        api.debug = vec!["node".into(), "--inspect".into()];
        api.required_keys = vec!["PORT".into()];
        db.update_app(&api).unwrap();
        let again = db.get_project("demo").unwrap().unwrap();
        assert_eq!(again.apps[0], api);

        // Env rows cascade with the project.
        db.env_upsert(
            api.id.unwrap(),
            EnvName::Local,
            &EnvVar::new("PORT", "3000"),
        )
        .unwrap();
        assert!(db.delete_project("demo").unwrap());
        assert!(!db.delete_project("demo").unwrap());
        let n: i64 = db
            .conn()
            .query_row("SELECT count(*) FROM env_vars", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0);
        let n: i64 = db
            .conn()
            .query_row("SELECT count(*) FROM apps", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0);
    }

    #[test]
    fn slugs_do_not_collide_and_roots_are_unique() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(dir.path()).unwrap();
        assert_eq!(db.free_slug(Path::new("/a/My Repo")).unwrap(), "my-repo");
        let mut p = project("/a/My Repo");
        p.slug = "my-repo".into();
        db.insert_project(&mut p).unwrap();
        assert_eq!(db.free_slug(Path::new("/b/my-repo")).unwrap(), "my-repo-2");
        let mut dup = project("/a/My Repo");
        dup.slug = "other".into();
        assert!(db.insert_project(&mut dup).is_err(), "same root twice");
    }

    #[test]
    fn insert_app_appends_in_position_order() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(dir.path()).unwrap();
        let mut p = project("/tmp/demo");
        db.insert_project(&mut p).unwrap();
        let mut w = App::new("worker", "services/worker", AppKind::Python);
        db.insert_app(p.id.unwrap(), &mut w).unwrap();
        let ids: Vec<String> = db
            .get_project("demo")
            .unwrap()
            .unwrap()
            .apps
            .into_iter()
            .map(|a| a.app_id)
            .collect();
        assert_eq!(ids, vec!["api", "e2e", "worker"]);
        db.delete_app(w.id.unwrap()).unwrap();
        assert_eq!(db.get_project("demo").unwrap().unwrap().apps.len(), 2);
    }
}
