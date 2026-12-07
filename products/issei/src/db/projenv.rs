//! A project's env in the store (schema v12): its onboarding answers,
//! the environments read from gitops and their values, its secrets,
//! the master list across projects, and the run / debug configs copied
//! at onboarding. The rules live in [`crate::projenv`]; this is rows.

use std::{collections::BTreeMap, path::PathBuf};

use rusqlite::{OptionalExtension, params};

use super::{Db, now};
use crate::{
    gitops::{Read, input::RepoRef},
    model::{DebugKind, Mode},
    projenv::{
        ALL_ENVS, EnvDiff, EnvFile, GithubSource, MasterRow, Onboarding, ProjectEnv, RunConfig,
        StoredVar,
    },
};

fn json_vec(v: &[String]) -> String {
    serde_json::to_string(v).expect("Vec<String> serializes")
}

fn vec_json(s: &str) -> Vec<String> {
    serde_json::from_str(s).unwrap_or_default()
}

impl Db {
    /// What onboarding recorded for a project; `None` = never onboarded.
    pub fn onboarding(&self, project_id: i64) -> anyhow::Result<Option<Onboarding>> {
        Ok(self
            .conn
            .query_row(
                "SELECT project_id, library, github, github_source, gitops_path, gitops_layout,
                        onboarded_at, refreshed_at, gitops_host, gitops_repo, gitops_ref,
                        gitops_sub, env_file
                 FROM project_onboarding WHERE project_id = ?1",
                [project_id],
                |r| {
                    let host: Option<String> = r.get(8)?;
                    let repo: Option<String> = r.get(9)?;
                    let gitops_repo = match (host, repo) {
                        (Some(host), Some(repo)) => {
                            repo.split_once('/').map(|(owner, name)| RepoRef {
                                host,
                                owner: owner.to_string(),
                                repo: name.to_string(),
                                r#ref: r.get::<_, Option<String>>(10).ok().flatten(),
                                sub: r
                                    .get::<_, Option<String>>(11)
                                    .ok()
                                    .flatten()
                                    .unwrap_or_default(),
                            })
                        }
                        _ => None,
                    };
                    Ok(Onboarding {
                        project_id: r.get(0)?,
                        library: r.get::<_, i64>(1)? != 0,
                        github: r.get(2)?,
                        github_source: GithubSource::parse(&r.get::<_, String>(3)?),
                        gitops_path: r.get::<_, Option<String>>(4)?.map(PathBuf::from),
                        gitops_repo,
                        layout: serde_json::from_str(&r.get::<_, String>(5)?).unwrap_or_default(),
                        env_file: EnvFile::from_db(r.get(12)?),
                        onboarded_at: r.get(6)?,
                        refreshed_at: r.get(7)?,
                    })
                },
            )
            .optional()?)
    }

    /// Insert or replace a project's onboarding row.
    pub fn save_onboarding(&self, o: &Onboarding) -> anyhow::Result<()> {
        self.conn.execute(
            "INSERT INTO project_onboarding (project_id, library, github, github_source, gitops_path,
                 gitops_layout, onboarded_at, refreshed_at, gitops_host, gitops_repo, gitops_ref,
                 gitops_sub, env_file)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
             ON CONFLICT(project_id) DO UPDATE SET library = excluded.library,
                 github = excluded.github, github_source = excluded.github_source,
                 gitops_path = excluded.gitops_path, gitops_layout = excluded.gitops_layout,
                 refreshed_at = excluded.refreshed_at, gitops_host = excluded.gitops_host,
                 gitops_repo = excluded.gitops_repo, gitops_ref = excluded.gitops_ref,
                 gitops_sub = excluded.gitops_sub, env_file = excluded.env_file",
            params![
                o.project_id,
                o.library as i64,
                o.github,
                o.github_source.as_str(),
                o.gitops_path.as_ref().map(|p| p.display().to_string()),
                serde_json::to_string(&o.layout)?,
                if o.onboarded_at.is_empty() {
                    now()
                } else {
                    o.onboarded_at.clone()
                },
                o.refreshed_at,
                o.gitops_repo.as_ref().map(|g| g.host.clone()),
                o.gitops_repo.as_ref().map(|g| g.slug()),
                o.gitops_repo.as_ref().and_then(|g| g.r#ref.clone()),
                o.gitops_repo.as_ref().map(|g| g.sub.clone()),
                o.env_file.to_db(),
            ],
        )?;
        Ok(())
    }

    /// The environments read from gitops, in folder order, with their
    /// key counts.
    pub fn project_envs(&self, project_id: i64) -> anyhow::Result<Vec<ProjectEnv>> {
        let mut st = self.conn.prepare(
            "SELECT e.env, e.is_dev, e.file, e.found_at,
                    (SELECT count(*) FROM project_env_vars v
                     WHERE v.project_id = e.project_id AND v.env = e.env)
             FROM project_envs e WHERE e.project_id = ?1 ORDER BY e.position, e.env",
        )?;
        let rows = st.query_map([project_id], |r| {
            Ok(ProjectEnv {
                name: r.get(0)?,
                dev: r.get::<_, i64>(1)? != 0,
                file: r.get(2)?,
                found_at: r.get(3)?,
                keys: r.get::<_, i64>(4)? as usize,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// One environment's stored values (`ALL_ENVS` = the secrets), by
    /// position.
    pub fn project_env_vars(&self, project_id: i64, env: &str) -> anyhow::Result<Vec<StoredVar>> {
        let mut st = self.conn.prepare(
            "SELECT env, key, value, secret, origin, position FROM project_env_vars
             WHERE project_id = ?1 AND env = ?2 ORDER BY position, key",
        )?;
        let rows = st.query_map(params![project_id, env], |r| {
            Ok(StoredVar {
                env: r.get(0)?,
                key: r.get(1)?,
                value: r.get(2)?,
                secret: r.get::<_, i64>(3)? != 0,
                origin: r.get(4)?,
                position: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Replace what gitops gave a project (its environments and their
    /// values) with `read`, in one transaction; the secrets stay. What
    /// changed, per environment.
    pub fn store_gitops(
        &self,
        project_id: i64,
        read: &Read,
        dev_env: &str,
    ) -> anyhow::Result<Vec<EnvDiff>> {
        let before: Vec<ProjectEnv> = self.project_envs(project_id)?;
        let mut old: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
        for e in &before {
            old.insert(
                e.name.clone(),
                self.project_env_vars(project_id, &e.name)?
                    .into_iter()
                    .map(|v| (v.key, v.value))
                    .collect(),
            );
        }
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "DELETE FROM project_env_vars WHERE project_id = ?1 AND origin = 'gitops'",
            [project_id],
        )?;
        tx.execute(
            "DELETE FROM project_envs WHERE project_id = ?1",
            [project_id],
        )?;
        let stamp = now();
        let mut diffs = Vec::new();
        for (pos, e) in read.envs.iter().enumerate() {
            tx.execute(
                "INSERT INTO project_envs (project_id, env, is_dev, file, found_at, position)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    project_id,
                    e.name,
                    (e.name == dev_env) as i64,
                    e.own.as_ref().map(|s| s.file.display().to_string()),
                    e.own.as_ref().map(|s| s.found_at.clone()),
                    pos as i64,
                ],
            )?;
            for (i, (k, v)) in e.vars.iter().enumerate() {
                tx.execute(
                    "INSERT INTO project_env_vars (project_id, env, key, value, secret, origin, position, updated_at)
                     VALUES (?1, ?2, ?3, ?4, 0, 'gitops', ?5, ?6)",
                    params![project_id, e.name, k, v, i as i64, stamp],
                )?;
            }
            let was = old.remove(&e.name);
            let mut d = EnvDiff {
                env: e.name.clone(),
                new_env: was.is_none(),
                ..Default::default()
            };
            let was = was.unwrap_or_default();
            for (k, v) in &e.vars {
                match was.get(k) {
                    None => d.added.push(k.clone()),
                    Some(o) if o != v => d.changed.push(k.clone()),
                    _ => {}
                }
            }
            for k in was.keys() {
                if !e.vars.iter().any(|(x, _)| x == k) {
                    d.removed.push(k.clone());
                }
            }
            diffs.push(d);
        }
        for (gone, keys) in old {
            diffs.push(EnvDiff {
                env: gone,
                gone: true,
                removed: keys.into_keys().collect(),
                ..Default::default()
            });
        }
        tx.commit()?;
        Ok(diffs)
    }

    /// Forget what gitops gave a project (it has no gitops folder any
    /// more, or is a library now); its secrets stay.
    pub fn clear_gitops(&self, project_id: i64) -> anyhow::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "DELETE FROM project_env_vars WHERE project_id = ?1 AND origin = 'gitops'",
            [project_id],
        )?;
        tx.execute(
            "DELETE FROM project_envs WHERE project_id = ?1",
            [project_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Add secrets (env `*`) for keys the project has none for yet; a
    /// stored one is never written over. The keys added.
    pub fn add_secrets(
        &self,
        project_id: i64,
        pairs: &[(String, String)],
    ) -> anyhow::Result<Vec<String>> {
        let tx = self.conn.unchecked_transaction()?;
        let next: i64 = tx.query_row(
            "SELECT coalesce(max(position), -1) + 1 FROM project_env_vars
             WHERE project_id = ?1 AND env = ?2",
            params![project_id, ALL_ENVS],
            |r| r.get(0),
        )?;
        let stamp = now();
        let mut added = Vec::new();
        for (i, (k, v)) in pairs.iter().enumerate() {
            let n = tx.execute(
                "INSERT OR IGNORE INTO project_env_vars
                     (project_id, env, key, value, secret, origin, position, updated_at)
                 VALUES (?1, ?2, ?3, ?4, 1, 'dotenv', ?5, ?6)",
                params![project_id, ALL_ENVS, k, v, next + i as i64, stamp],
            )?;
            if n > 0 {
                added.push(k.clone());
            }
        }
        tx.commit()?;
        Ok(added)
    }

    /// Rebuild the master list from every onboarded project's stored
    /// values: one row per (environment, key) with the projects that
    /// have it, and whether they agree on the value. Libraries have no
    /// env and are not in it.
    pub fn rebuild_master(&self) -> anyhow::Result<usize> {
        struct Seen {
            values: Vec<(i64, String, String, bool)>,
        }
        let mut st = self.conn.prepare(
            "SELECT v.env, v.key, v.project_id, p.slug, v.value, v.secret
             FROM project_env_vars v JOIN projects p ON p.id = v.project_id
             JOIN project_onboarding o ON o.project_id = v.project_id AND o.library = 0
             ORDER BY v.env, v.key, p.slug",
        )?;
        let rows: Vec<(String, String, i64, String, String, bool)> = st
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get::<_, i64>(5)? != 0,
                ))
            })?
            .collect::<Result<_, _>>()?;
        drop(st);
        let mut by: BTreeMap<(String, String), Seen> = BTreeMap::new();
        for (env, key, pid, slug, value, secret) in rows {
            by.entry((env, key))
                .or_insert(Seen { values: Vec::new() })
                .values
                .push((pid, slug, value, secret));
        }
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM master_env_projects", [])?;
        tx.execute("DELETE FROM master_env", [])?;
        let stamp = now();
        for ((env, key), seen) in &by {
            let first = &seen.values[0].2;
            let common = seen.values.iter().all(|(_, _, v, _)| v == first);
            let secret = seen.values.iter().any(|(_, _, _, s)| *s);
            let used_by: Vec<&str> = seen.values.iter().map(|(_, s, _, _)| s.as_str()).collect();
            tx.execute(
                "INSERT INTO master_env (env, key, value, status, secret, projects, used_by, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    env,
                    key,
                    common.then_some(first),
                    if common { "common" } else { "differs" },
                    secret as i64,
                    seen.values.len() as i64,
                    used_by.join(","),
                    stamp
                ],
            )?;
            for (pid, _, v, s) in &seen.values {
                tx.execute(
                    "INSERT INTO master_env_projects (env, key, project_id, value, secret)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![env, key, pid, v, *s as i64],
                )?;
            }
        }
        tx.commit()?;
        Ok(by.len())
    }

    /// The master list, one environment or all, by environment then key.
    pub fn master_env(&self, env: Option<&str>) -> anyhow::Result<Vec<MasterRow>> {
        let mut st = self.conn.prepare(
            "SELECT env, key, value, status, secret, projects, used_by FROM master_env
             WHERE ?1 IS NULL OR env = ?1 ORDER BY env = '*', env, key",
        )?;
        let rows = st.query_map([env], |r| {
            Ok(MasterRow {
                env: r.get(0)?,
                key: r.get(1)?,
                value: r.get(2)?,
                common: r.get::<_, String>(3)? == "common",
                secret: r.get::<_, i64>(4)? != 0,
                projects: r.get::<_, i64>(5)? as usize,
                used_by: r
                    .get::<_, String>(6)?
                    .split(',')
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .collect(),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Replace the configs detection made for a project (origin
    /// `detected`); configs of another origin stay.
    pub fn replace_detected_configs(
        &self,
        project_id: i64,
        configs: &[(i64, RunConfig)],
    ) -> anyhow::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "DELETE FROM run_configs WHERE project_id = ?1 AND origin = 'detected'",
            [project_id],
        )?;
        let stamp = now();
        for (app_row_id, c) in configs {
            tx.execute(
                "INSERT INTO run_configs (project_id, app_row_id, app_id, mode, argv_json, pre_json,
                     cwd, debug_kind, debug_program, port_key, default_port, origin, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 'detected', ?12)",
                params![
                    project_id,
                    app_row_id,
                    c.app_id,
                    c.mode.to_string(),
                    json_vec(&c.argv),
                    json_vec(&c.pre),
                    c.cwd,
                    c.debug_kind.to_string(),
                    c.debug_program,
                    c.port_key,
                    c.default_port.map(i64::from),
                    stamp,
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// A project's run / debug configs, by app then mode.
    pub fn run_configs(&self, project_id: i64) -> anyhow::Result<Vec<RunConfig>> {
        let mut st = self.conn.prepare(
            "SELECT c.app_id, c.mode, c.argv_json, c.pre_json, c.cwd, c.debug_kind, c.debug_program,
                    c.port_key, c.default_port, c.origin
             FROM run_configs c JOIN apps a ON a.id = c.app_row_id
             WHERE c.project_id = ?1 ORDER BY a.position, a.id, c.id",
        )?;
        let rows = st.query_map([project_id], |r| {
            Ok(RunConfig {
                app_id: r.get(0)?,
                mode: r.get::<_, String>(1)?.parse::<Mode>().unwrap_or(Mode::Run),
                argv: vec_json(&r.get::<_, String>(2)?),
                pre: vec_json(&r.get::<_, String>(3)?),
                cwd: r.get(4)?,
                debug_kind: r
                    .get::<_, String>(5)?
                    .parse::<DebugKind>()
                    .unwrap_or(DebugKind::None),
                debug_program: r.get(6)?,
                port_key: r.get(7)?,
                default_port: r
                    .get::<_, Option<i64>>(8)?
                    .and_then(|p| u16::try_from(p).ok()),
                origin: r.get(9)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        SCHEMA_VERSION, key, open_encrypted, table_counts, tests::UNDO_V12, upgrade,
    };
    use super::*;
    use crate::{config::Config, detect, model::EnvName};

    fn fixture(name: &str) -> PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name)
    }

    #[test]
    fn a_v11_store_migrates_keeping_its_data_and_launches_as_before() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("issei");
        let db = Db::open(&root).unwrap();
        let cfg = Config::default();
        let draft = detect::scan(&fixture("node-single"), &cfg).unwrap();
        let (p, _) = crate::onboard::onboard(&db, draft).unwrap();
        let app = p.apps[0].id.unwrap();
        db.env_set_value(app, EnvName::Local, "PORT", "3999")
            .unwrap();
        db.settings_set("probe", "\"kept\"").unwrap();
        // Back to v11: what v12 added gone, the version lowered.
        db.conn()
            .execute_batch(&format!("{UNDO_V12} PRAGMA user_version = 11;"))
            .unwrap();
        let want = table_counts(db.conn()).unwrap();
        drop(db);

        let c = upgrade::check(&root).unwrap();
        assert!(c.ok && c.would_migrate_schema, "{c:?}");
        assert_eq!((c.schema, c.schema_wanted), (11, SCHEMA_VERSION));

        let db = Db::open(&root).unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
        let have = table_counts(db.conn()).unwrap();
        for (table, n) in &want {
            let got = have.iter().find(|(t, _)| t == table).map(|(_, n)| *n);
            assert_eq!(got, Some(*n), "{table} kept its rows");
        }
        for t in [
            "project_onboarding",
            "project_envs",
            "project_env_vars",
            "master_env",
            "master_env_projects",
            "run_configs",
        ] {
            assert_eq!(
                have.iter().find(|(x, _)| x == t).map(|(_, n)| *n),
                Some(0),
                "{t} is new and empty"
            );
        }
        // The copy from before the migration is the v11 store.
        let k = key::load(&root).unwrap().unwrap();
        let copy = open_encrypted(&upgrade::backup_path(&root), &k).unwrap();
        let v: i32 = copy
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, 11);
        drop(copy);
        // Never onboarded: the old values, as before.
        let p = db.get_project("node-single").unwrap().unwrap();
        assert!(db.onboarding(p.id.unwrap()).unwrap().is_none());
        let plan =
            crate::launch::plan::build(&db, &cfg, &p, EnvName::Local, Mode::Run, &[], &|_| true)
                .unwrap();
        assert!(plan.apps[0].env_source.is_none());
        assert!(plan.apps[0].env_text.contains("PORT=3999\n"));
        // Onboarding it now attaches to the stored project.
        let (again, r) = crate::projenv::onboard(
            &db,
            &cfg,
            crate::projenv::Target::Stored(p.clone()),
            crate::projenv::Answers {
                gitops: Some(fixture("gitops/gadget-web")),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(again.id, p.id);
        assert_eq!(r.envs.len(), 2);
        assert_eq!(db.list_projects().unwrap().len(), 1);
    }

    #[test]
    fn a_v12_onboarding_row_keeps_its_gitops_folder_after_v13() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("issei");
        let db = Db::open(&root).unwrap();
        let cfg = Config::default();
        let draft = detect::scan(&fixture("node-single"), &cfg).unwrap();
        let (p, _) = crate::projenv::onboard(
            &db,
            &cfg,
            crate::projenv::Target::New(draft),
            crate::projenv::Answers {
                gitops: Some(fixture("gitops/gadget-web")),
                ..Default::default()
            },
        )
        .unwrap();
        let pid = p.id.unwrap();
        // Back to v12: the new columns gone.
        db.conn()
            .execute_batch(&format!(
                "{} PRAGMA user_version = 12;",
                super::super::tests::UNDO_V13
            ))
            .unwrap();
        drop(db);
        let db = Db::open(&root).unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
        let o = db.onboarding(pid).unwrap().unwrap();
        assert_eq!(o.gitops_path, Some(fixture("gitops/gadget-web")));
        assert_eq!(o.gitops_repo, None);
        assert_eq!(o.env_file, EnvFile::Auto, "not chosen: the first found");
        let r = crate::projenv::refresh(&db, &cfg, &p, &crate::gitops::remote::fake::FakeGh::new())
            .unwrap();
        assert_eq!(r.envs.len(), 2);
        // A repo and an env file round-trip.
        let mut o = o;
        o.gitops_path = None;
        o.gitops_repo = Some(RepoRef {
            host: "github.example.test".into(),
            owner: "acme".into(),
            repo: "gitops".into(),
            r#ref: None,
            sub: "apps/svc-a".into(),
        });
        o.env_file = EnvFile::File(".env.local".into());
        db.save_onboarding(&o).unwrap();
        assert_eq!(db.onboarding(pid).unwrap().unwrap(), o);
        o.env_file = EnvFile::None;
        db.save_onboarding(&o).unwrap();
        assert_eq!(db.onboarding(pid).unwrap().unwrap().env_file, EnvFile::None);
    }
}
