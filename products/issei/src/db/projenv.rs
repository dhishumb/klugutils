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
        ALL_ENVS, EnvDiff, EnvFile, GithubSource, MasterRow, MasterValue, Onboarding, ProjectEnv,
        RefreshCounts, RunConfig, StoredVar,
    },
};

/// A `project_env_vars` row as selected by the queries below.
fn stored_var(r: &rusqlite::Row<'_>) -> rusqlite::Result<StoredVar> {
    Ok(StoredVar {
        env: r.get(0)?,
        key: r.get(1)?,
        value: r.get(2)?,
        secret: r.get::<_, i64>(3)? != 0,
        origin: r.get(4)?,
        position: r.get(5)?,
        gitops_value: r.get(6)?,
        gitops_differs: r.get::<_, i64>(7)? != 0,
    })
}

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

    /// One environment's stored values (`ALL_ENVS` = the secrets kept
    /// for every env), by position.
    pub fn project_env_vars(&self, project_id: i64, env: &str) -> anyhow::Result<Vec<StoredVar>> {
        let mut st = self.conn.prepare(
            "SELECT env, key, value, secret, origin, position, gitops_value, gitops_differs
             FROM project_env_vars
             WHERE project_id = ?1 AND env = ?2 ORDER BY position, key",
        )?;
        let rows = st.query_map(params![project_id, env], stored_var)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Every stored value of a project, every env (`*` and `local`
    /// included), by env then position.
    pub fn project_env_all(&self, project_id: i64) -> anyhow::Result<Vec<StoredVar>> {
        let mut st = self.conn.prepare(
            "SELECT env, key, value, secret, origin, position, gitops_value, gitops_differs
             FROM project_env_vars WHERE project_id = ?1 ORDER BY env, position, key",
        )?;
        let rows = st.query_map([project_id], stored_var)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// One stored value.
    pub fn project_var(
        &self,
        project_id: i64,
        env: &str,
        key: &str,
    ) -> anyhow::Result<Option<StoredVar>> {
        Ok(self
            .conn
            .query_row(
                "SELECT env, key, value, secret, origin, position, gitops_value, gitops_differs
                 FROM project_env_vars WHERE project_id = ?1 AND env = ?2 AND key = ?3",
                params![project_id, env, key],
                stored_var,
            )
            .optional()?)
    }

    /// Import what gitops gave a project, in one transaction: issei's
    /// store is where the env lives, so a key new in gitops is added, a
    /// value nobody changed since the last import (origin `gitops`)
    /// follows gitops (and goes when gitops drops it), and a value of
    /// the user's (edited, or the `.env`'s) is kept: its gitops value is
    /// noted and, when gitops changed it to something else, the row is
    /// marked `gitops_differs`. Never written over. What changed, per
    /// environment, and the counts.
    pub fn store_gitops(
        &self,
        project_id: i64,
        read: &Read,
        dev_env: &str,
    ) -> anyhow::Result<(Vec<EnvDiff>, RefreshCounts)> {
        let before: Vec<ProjectEnv> = self.project_envs(project_id)?;
        let mut old: BTreeMap<String, BTreeMap<String, StoredVar>> = BTreeMap::new();
        for e in &before {
            old.insert(
                e.name.clone(),
                self.project_env_vars(project_id, &e.name)?
                    .into_iter()
                    .map(|v| (v.key.clone(), v))
                    .collect(),
            );
        }
        // A value new to the store takes the key's flag: the owner's
        // mark, else what its other values say (a key is a secret or it
        // is not); a key new to the project is plain.
        let flags = self.key_flags(project_id)?;
        let tx = self.conn.unchecked_transaction()?;
        let stamp = now();
        let mut diffs = Vec::new();
        let mut counts = RefreshCounts::default();
        for (pos, e) in read.envs.iter().enumerate() {
            tx.execute(
                "INSERT INTO project_envs (project_id, env, is_dev, file, found_at, position)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(project_id, env) DO UPDATE SET is_dev = excluded.is_dev,
                     file = excluded.file, found_at = excluded.found_at,
                     position = excluded.position",
                params![
                    project_id,
                    e.name,
                    (e.name == dev_env) as i64,
                    e.own.as_ref().map(|s| s.file.display().to_string()),
                    e.own.as_ref().map(|s| s.found_at.clone()),
                    pos as i64,
                ],
            )?;
            let was = old.remove(&e.name);
            let mut d = EnvDiff {
                env: e.name.clone(),
                new_env: was.is_none(),
                ..Default::default()
            };
            let was = was.unwrap_or_default();
            for (i, (k, v)) in e.vars.iter().enumerate() {
                match was.get(k) {
                    None => {
                        tx.execute(
                            "INSERT INTO project_env_vars (project_id, env, key, value, secret, origin,
                                 position, updated_at, gitops_value, gitops_differs)
                             VALUES (?1, ?2, ?3, ?4, ?7, 'gitops', ?5, ?6, ?4, 0)",
                            params![
                                project_id,
                                e.name,
                                k,
                                v,
                                i as i64,
                                stamp,
                                flags.get(k).copied().unwrap_or(false) as i64
                            ],
                        )?;
                        d.added.push(k.clone());
                        counts.added += 1;
                    }
                    Some(row) if row.origin == "gitops" => {
                        if row.value != *v {
                            d.changed.push(k.clone());
                            counts.updated += 1;
                        }
                        if row.value != *v
                            || row.gitops_value.as_deref() != Some(v.as_str())
                            || row.position != i as i64
                        {
                            tx.execute(
                                "UPDATE project_env_vars SET value = ?4, gitops_value = ?4,
                                     gitops_differs = 0, position = ?5, updated_at = ?6
                                 WHERE project_id = ?1 AND env = ?2 AND key = ?3",
                                params![project_id, e.name, k, v, i as i64, stamp],
                            )?;
                        }
                    }
                    // The user's value: kept, whatever gitops says now.
                    Some(row) => {
                        if row.gitops_value.as_deref() != Some(v.as_str()) {
                            if row.gitops_value.is_some() {
                                d.changed.push(k.clone());
                            } else {
                                d.added.push(k.clone());
                            }
                            tx.execute(
                                "UPDATE project_env_vars SET gitops_value = ?4, gitops_differs = ?5
                                 WHERE project_id = ?1 AND env = ?2 AND key = ?3",
                                params![project_id, e.name, k, v, (row.value != *v) as i64],
                            )?;
                        }
                    }
                }
            }
            for (k, row) in &was {
                if e.vars.iter().any(|(x, _)| x == k) {
                    continue;
                }
                if row.origin == "gitops" {
                    tx.execute(
                        "DELETE FROM project_env_vars WHERE project_id = ?1 AND env = ?2 AND key = ?3",
                        params![project_id, e.name, k],
                    )?;
                    counts.removed += 1;
                    d.removed.push(k.clone());
                } else if row.gitops_value.is_some() {
                    tx.execute(
                        "UPDATE project_env_vars SET gitops_value = NULL, gitops_differs = 0
                         WHERE project_id = ?1 AND env = ?2 AND key = ?3",
                        params![project_id, e.name, k],
                    )?;
                    d.removed.push(k.clone());
                }
            }
            diffs.push(d);
        }
        // An environment gitops no longer has: its untouched values go;
        // the user's stay, and so does the environment while it holds
        // any.
        for (gone, rows) in old {
            let mut removed = Vec::new();
            for (k, row) in &rows {
                if row.origin == "gitops" {
                    counts.removed += 1;
                    removed.push(k.clone());
                } else if row.gitops_value.is_some() {
                    removed.push(k.clone());
                }
            }
            tx.execute(
                "DELETE FROM project_env_vars WHERE project_id = ?1 AND env = ?2 AND origin = 'gitops'",
                params![project_id, gone],
            )?;
            tx.execute(
                "UPDATE project_env_vars SET gitops_value = NULL, gitops_differs = 0
                 WHERE project_id = ?1 AND env = ?2",
                params![project_id, gone],
            )?;
            let left: i64 = tx.query_row(
                "SELECT count(*) FROM project_env_vars WHERE project_id = ?1 AND env = ?2",
                params![project_id, gone],
                |r| r.get(0),
            )?;
            if left == 0 {
                tx.execute(
                    "DELETE FROM project_envs WHERE project_id = ?1 AND env = ?2",
                    params![project_id, gone],
                )?;
            }
            diffs.push(EnvDiff {
                env: gone,
                gone: true,
                removed,
                ..Default::default()
            });
        }
        counts.differs = tx.query_row(
            "SELECT count(*) FROM project_env_vars WHERE project_id = ?1 AND gitops_differs = 1",
            [project_id],
            |r| r.get::<_, i64>(0),
        )? as usize;
        tx.commit()?;
        Ok((diffs, counts))
    }

    /// Set one value of a project's env (create it when it is not
    /// there). A value that differs from gitops's is `edited`; the same
    /// as gitops's is `gitops` again (a refresh follows it once more).
    /// Setting a value clears its `gitops_differs` mark. `secret`:
    /// `None` keeps the stored flag (a new row: not secret). Whether the
    /// row was created.
    pub fn set_project_value(
        &self,
        project_id: i64,
        env: &str,
        key: &str,
        value: &str,
        secret: Option<bool>,
    ) -> anyhow::Result<bool> {
        let stamp = now();
        match self.project_var(project_id, env, key)? {
            Some(row) => {
                let secret = secret.unwrap_or(row.secret);
                if row.value == value && row.secret == secret && !row.gitops_differs {
                    return Ok(false);
                }
                let origin = if row.value == value {
                    row.origin.clone()
                } else if row.gitops_value.as_deref() == Some(value) {
                    "gitops".to_string()
                } else {
                    "edited".to_string()
                };
                self.conn.execute(
                    "UPDATE project_env_vars SET value = ?4, secret = ?5, origin = ?6,
                         gitops_differs = 0, updated_at = ?7
                     WHERE project_id = ?1 AND env = ?2 AND key = ?3",
                    params![project_id, env, key, value, secret as i64, origin, stamp],
                )?;
                Ok(false)
            }
            None => {
                self.conn.execute(
                    "INSERT INTO project_env_vars (project_id, env, key, value, secret, origin,
                         position, updated_at, gitops_value, gitops_differs)
                     VALUES (?1, ?2, ?3, ?4, ?5, 'edited',
                         (SELECT coalesce(max(position), -1) + 1 FROM project_env_vars
                          WHERE project_id = ?1 AND env = ?2), ?6, NULL, 0)",
                    params![
                        project_id,
                        env,
                        key,
                        value,
                        secret.unwrap_or(false) as i64,
                        stamp
                    ],
                )?;
                Ok(true)
            }
        }
    }

    /// Take gitops's value for one key: the value becomes the one gitops
    /// gave, origin `gitops`, the mark cleared. `false` when gitops has
    /// no value for it.
    pub fn take_gitops_value(&self, project_id: i64, env: &str, key: &str) -> anyhow::Result<bool> {
        let n = self.conn.execute(
            "UPDATE project_env_vars SET value = gitops_value, origin = 'gitops',
                 gitops_differs = 0, updated_at = ?4
             WHERE project_id = ?1 AND env = ?2 AND key = ?3 AND gitops_value IS NOT NULL",
            params![project_id, env, key, now()],
        )?;
        Ok(n > 0)
    }

    /// Remove `keys` from one env of a project, all or nothing: the keys
    /// that env has no value for when any is missing.
    pub fn remove_project_vars(
        &self,
        project_id: i64,
        env: &str,
        keys: &[String],
    ) -> anyhow::Result<Result<(), Vec<String>>> {
        let tx = self.conn.unchecked_transaction()?;
        let mut missing = Vec::new();
        for k in keys {
            let n = tx.execute(
                "DELETE FROM project_env_vars WHERE project_id = ?1 AND env = ?2 AND key = ?3",
                params![project_id, env, k],
            )?;
            if n == 0 {
                missing.push(k.clone());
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

    /// Delete one stored value (no transaction of its own: the caller's
    /// holds it). Whether there was one.
    pub fn delete_project_var(
        &self,
        project_id: i64,
        env: &str,
        key: &str,
    ) -> anyhow::Result<bool> {
        Ok(self.conn.execute(
            "DELETE FROM project_env_vars WHERE project_id = ?1 AND env = ?2 AND key = ?3",
            params![project_id, env, key],
        )? > 0)
    }

    /// Delete a key from every env of a project (`*` and `local`
    /// included), and the owner's mark of it. How many values went.
    pub fn delete_project_key(&self, project_id: i64, key: &str) -> anyhow::Result<usize> {
        self.conn.execute(
            "DELETE FROM project_key_marks WHERE project_id = ?1 AND key = ?2",
            params![project_id, key],
        )?;
        Ok(self.conn.execute(
            "DELETE FROM project_env_vars WHERE project_id = ?1 AND key = ?2",
            params![project_id, key],
        )?)
    }

    /// Mark a key secret (or not) in every env of a project. How many
    /// values it touched.
    pub fn set_project_secret(
        &self,
        project_id: i64,
        key: &str,
        secret: bool,
    ) -> anyhow::Result<usize> {
        Ok(self.conn.execute(
            "UPDATE project_env_vars SET secret = ?3 WHERE project_id = ?1 AND key = ?2",
            params![project_id, key, secret as i64],
        )?)
    }

    /// The owner's word on a key (schema v15): it is a secret, or it is
    /// not, in every env of the project, kept over the name rule and
    /// over every import. Every stored value of the key takes the flag;
    /// no value changes. How many values it touched.
    pub fn mark_project_key(
        &self,
        project_id: i64,
        key: &str,
        secret: bool,
    ) -> anyhow::Result<usize> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO project_key_marks (project_id, key, secret, marked_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(project_id, key) DO UPDATE SET secret = excluded.secret,
                 marked_at = excluded.marked_at",
            params![project_id, key, secret as i64, now()],
        )?;
        let n = tx.execute(
            "UPDATE project_env_vars SET secret = ?3 WHERE project_id = ?1 AND key = ?2",
            params![project_id, key, secret as i64],
        )?;
        tx.commit()?;
        Ok(n)
    }

    /// The owner's marks of a project's keys: key → secret.
    pub fn key_marks(&self, project_id: i64) -> anyhow::Result<BTreeMap<String, bool>> {
        let mut st = self
            .conn
            .prepare("SELECT key, secret FROM project_key_marks WHERE project_id = ?1")?;
        let rows = st.query_map([project_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? != 0))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The flag a value stored now for each known key of a project
    /// takes: the owner's mark, else secret when any of the key's stored
    /// values is. A key in neither is not in the map.
    pub fn key_flags(&self, project_id: i64) -> anyhow::Result<BTreeMap<String, bool>> {
        let mut out: BTreeMap<String, bool> = BTreeMap::new();
        for s in self.project_env_all(project_id)? {
            *out.entry(s.key).or_insert(false) |= s.secret;
        }
        out.extend(self.key_marks(project_id)?);
        Ok(out)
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

    /// Add the env file's keys gitops lacks to `envs` (the lower envs:
    /// `local`, `dit`; none = `*`, every env, as before 4.0) for keys
    /// each has no value for yet; a stored one is never written over.
    /// Each `(key, value, secret)` is stored with the key's flag when the
    /// store has one ([`Db::key_flags`]: the owner's mark, else its other
    /// values'), else with its own (the name rule's). The keys added to
    /// any of them: `(secret, plain)`.
    pub fn add_env_file_values(
        &self,
        project_id: i64,
        pairs: &[(String, String, bool)],
        envs: &[String],
    ) -> anyhow::Result<(Vec<String>, Vec<String>)> {
        let all = [ALL_ENVS.to_string()];
        let envs = if envs.is_empty() { &all[..] } else { envs };
        let flags = self.key_flags(project_id)?;
        let tx = self.conn.unchecked_transaction()?;
        let stamp = now();
        let (mut secret, mut plain) = (Vec::new(), Vec::new());
        for env in envs {
            let next: i64 = tx.query_row(
                "SELECT coalesce(max(position), -1) + 1 FROM project_env_vars
                 WHERE project_id = ?1 AND env = ?2",
                params![project_id, env],
                |r| r.get(0),
            )?;
            for (i, (k, v, by_rule)) in pairs.iter().enumerate() {
                let flag = flags.get(k).copied().unwrap_or(*by_rule);
                let n = tx.execute(
                    "INSERT OR IGNORE INTO project_env_vars
                         (project_id, env, key, value, secret, origin, position, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?7, 'dotenv', ?5, ?6)",
                    params![project_id, env, k, v, next + i as i64, stamp, flag as i64],
                )?;
                let list = if flag { &mut secret } else { &mut plain };
                if n > 0 && !list.contains(k) {
                    list.push(k.clone());
                }
            }
        }
        tx.commit()?;
        Ok((secret, plain))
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

    /// Each project's value under the master list (one environment or
    /// all), by environment, key, then project: the rows
    /// [`Db::rebuild_master`] wrote beside each master row. Read only.
    pub fn master_env_values(&self, env: Option<&str>) -> anyhow::Result<Vec<MasterValue>> {
        let mut st = self.conn.prepare(
            "SELECT m.env, m.key, p.slug, m.value, m.secret
             FROM master_env_projects m JOIN projects p ON p.id = m.project_id
             WHERE ?1 IS NULL OR m.env = ?1 ORDER BY m.env = '*', m.env, m.key, p.slug",
        )?;
        let rows = st.query_map([env], |r| {
            Ok(MasterValue {
                env: r.get(0)?,
                key: r.get(1)?,
                project: r.get(2)?,
                value: r.get(3)?,
                secret: r.get::<_, i64>(4)? != 0,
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
        SCHEMA_VERSION, key, open_encrypted, table_counts, tests::UNDO_V12, tests::UNDO_V15,
        tests::UNDO_V16, tests::UNDO_V17, upgrade,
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
            .execute_batch(&format!(
                "{UNDO_V17} {UNDO_V16} {UNDO_V15} {UNDO_V12} PRAGMA user_version = 11;"
            ))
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
                "{UNDO_V17} {UNDO_V16} {UNDO_V15} {} {} PRAGMA user_version = 12;",
                super::super::tests::UNDO_V14,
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

    /// A store as 4.0 / 4.1 left it (schema v14: every `.env`-only key a
    /// secret, whatever its name) upgrades to v15 keeping every value and
    /// every flag: a secret the old rule made cannot be told from one the
    /// owner meant, so nothing is unmasked on a guess. The owner's mark
    /// turns it plain, and a refresh keeps that.
    #[test]
    fn a_v14_store_keeps_its_old_rule_secrets_until_the_owner_marks_them() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("issei");
        let repo = dir.path().join("widget-api");
        copy_dir(&fixture("node-single"), &repo);
        std::fs::write(repo.join(".env"), "PORT=3999\nAPI_TOKEN=fake-tok\n").unwrap();
        let db = Db::open(&root).unwrap();
        let cfg = Config::default();
        let draft = detect::scan(&repo, &cfg).unwrap();
        let (p, _) = crate::projenv::onboard(
            &db,
            &cfg,
            crate::projenv::Target::New(draft),
            crate::projenv::Answers {
                gitops: Some(fixture("gitops/widget-api")),
                ..Default::default()
            },
        )
        .unwrap();
        let pid = p.id.unwrap();
        // 4.1's shape: PORT stored secret by the old rule; back to v14.
        db.set_project_secret(pid, "PORT", true).unwrap();
        db.conn()
            .execute_batch(&format!(
                "{UNDO_V17} {UNDO_V16} {UNDO_V15} PRAGMA user_version = 14;"
            ))
            .unwrap();
        let before = rows_of(&db, pid);
        drop(db);

        let c = upgrade::check(&root).unwrap();
        assert!(c.ok && c.would_migrate_schema, "{c:?}");
        assert_eq!((c.schema, c.schema_wanted), (14, SCHEMA_VERSION));
        let db = Db::open(&root).unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
        let k = key::load(&root).unwrap().unwrap();
        let copy = open_encrypted(&upgrade::backup_path(&root), &k).unwrap();
        let v: i32 = copy
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, 14, "the copy kept first is the v14 store");
        drop(copy);
        assert_eq!(rows_of(&db, pid), before, "every value and flag kept");
        assert!(db.key_marks(pid).unwrap().is_empty());
        let xq1 = |db: &Db| crate::projenv::resolve(db, &cfg, &p, Some(&p.apps[0]), "xq1").unwrap();
        assert!(
            xq1(&db).missing.contains(&"PORT".to_string()),
            "still a secret"
        );

        // The owner's mark makes it plain; a refresh keeps it.
        crate::storeenv::mark(&db, &p, "PORT", false).unwrap();
        assert_eq!(db.key_marks(pid).unwrap().get("PORT"), Some(&false));
        assert!(!xq1(&db).missing.contains(&"PORT".to_string()));
        crate::projenv::refresh(&db, &cfg, &p, &crate::gitops::remote::fake::FakeGh::new())
            .unwrap();
        assert!(!xq1(&db).missing.contains(&"PORT".to_string()));
        let dit = db.project_var(pid, "dit", "PORT").unwrap().unwrap();
        assert_eq!((dit.value.as_str(), dit.secret), ("3999", false));
        // API_TOKEN, a secret by name, is untouched by all of it.
        assert!(xq1(&db).missing.contains(&"API_TOKEN".to_string()));
    }

    fn copy_dir(from: &std::path::Path, to: &std::path::Path) {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap().flatten() {
            let (p, dest) = (e.path(), to.join(e.file_name()));
            if p.is_dir() {
                copy_dir(&p, &dest);
            } else {
                std::fs::copy(&p, &dest).unwrap();
            }
        }
    }

    /// `(env, key, value, secret, origin)` of every stored value of a
    /// project, sorted.
    fn rows_of(db: &Db, pid: i64) -> Vec<(String, String, String, bool, String)> {
        let mut v: Vec<_> = db
            .conn()
            .prepare(
                "SELECT env, key, value, secret, origin FROM project_env_vars
                 WHERE project_id = ?1",
            )
            .unwrap()
            .query_map([pid], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect();
        v.sort();
        v
    }

    /// A store as 3.8.0 left it (schema v13: a project's `.env` secrets
    /// under env `*`, for every env) upgrades keeping every value: the
    /// secrets become `local` and `dit` values, gitops rows remember
    /// what gitops gave, a secret gitops also has stays under `*`, and
    /// a project with neither `local` nor `dit` keeps its `*` secrets
    /// (launching exactly as before).
    #[test]
    fn a_3_8_store_upgrades_keeping_every_value_and_its_env_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("issei");
        let repo = dir.path().join("widget-api");
        copy_dir(&fixture("node-single"), &repo);
        std::fs::write(
            repo.join(".env"),
            "WIDGET_API_TOKEN=fake-token-1\nSHARED_DB_PASSWORD=fake-pw-1\n",
        )
        .unwrap();
        let db = Db::open(&root).unwrap();
        let cfg = Config::default();
        let draft = detect::scan(&repo, &cfg).unwrap();
        let (p, _) = crate::projenv::onboard(
            &db,
            &cfg,
            crate::projenv::Target::New(draft),
            crate::projenv::Answers {
                gitops: Some(fixture("gitops/widget-api")),
                ..Default::default()
            },
        )
        .unwrap();
        let a = p.id.unwrap();
        // A second project whose envs are neither the dev env nor dit.
        let other = detect::scan(&fixture("py-django"), &cfg).unwrap();
        let (q, _) = crate::onboard::onboard(&db, other).unwrap();
        let b = q.id.unwrap();
        // Back to v13, 3.8.0's shape, plus the two cases it could hold.
        db.conn()
            .execute_batch(&format!(
                "{UNDO_V17} {UNDO_V16} {UNDO_V15} {} PRAGMA user_version = 13;
                 INSERT INTO project_env_vars
                   (project_id, env, key, value, secret, origin, position, updated_at)
                   VALUES ({a}, '*', 'DB_HOST', 'fake-shadowed', 1, 'dotenv', 9, 'then');
                 INSERT INTO project_envs (project_id, env, is_dev, position)
                   VALUES ({b}, 'qa1', 0, 0), ({b}, 'prd', 0, 1);
                 INSERT INTO project_env_vars
                   (project_id, env, key, value, secret, origin, position, updated_at)
                   VALUES ({b}, 'qa1', 'HOST', 'qa1.example.test', 0, 'gitops', 0, 'then'),
                          ({b}, '*', 'DJANGO_SECRET', 'fake-django', 1, 'dotenv', 0, 'then');",
                super::super::tests::UNDO_V14
            ))
            .unwrap();
        let before_a = rows_of(&db, a);
        let before_b = rows_of(&db, b);
        let stars: Vec<_> = before_a.iter().filter(|r| r.0 == "*").cloned().collect();
        assert_eq!(
            stars
                .iter()
                .map(|r| r.1.as_str())
                .collect::<std::collections::BTreeSet<_>>(),
            ["DB_HOST", "SHARED_DB_PASSWORD", "WIDGET_API_TOKEN"].into(),
            "3.8.0's shape: the .env secrets under *"
        );
        assert!(before_a.iter().all(|r| r.0 == "*" || r.4 == "gitops"));
        drop(db);

        let c = upgrade::check(&root).unwrap();
        assert!(c.ok && c.would_migrate_schema, "{c:?}");
        assert_eq!((c.schema, c.schema_wanted), (13, SCHEMA_VERSION));
        let db = Db::open(&root).unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
        let k = key::load(&root).unwrap().unwrap();
        let copy = open_encrypted(&upgrade::backup_path(&root), &k).unwrap();
        let v: i32 = copy
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, 13, "the copy kept first is the v13 store");
        drop(copy);

        let after_a = rows_of(&db, a);
        // Every gitops value is where it was, and remembers gitops gave it.
        for r in before_a.iter().filter(|r| r.0 != "*") {
            assert!(after_a.contains(r), "kept: {r:?}");
            let s = db.project_var(a, &r.0, &r.1).unwrap().unwrap();
            assert_eq!(s.gitops_value.as_deref(), Some(r.2.as_str()));
            assert!(!s.gitops_differs);
        }
        // The .env secrets: values of local and dit, no longer *.
        for r in stars.iter().filter(|r| r.1 != "DB_HOST") {
            for env in ["local", "dit"] {
                let moved = (env.to_string(), r.1.clone(), r.2.clone(), true, r.4.clone());
                assert!(after_a.contains(&moved), "{moved:?} in {after_a:?}");
            }
            assert!(!after_a.iter().any(|x| x.0 == "*" && x.1 == r.1));
            for env in ["pac", "prod", "xq1"] {
                assert!(
                    !after_a.iter().any(|x| x.0 == env && x.1 == r.1),
                    "{} not copied up into {env}",
                    r.1
                );
            }
        }
        // The shadowed one stays as it was.
        assert!(after_a.contains(&stars.iter().find(|r| r.1 == "DB_HOST").unwrap().clone()));
        assert_eq!(
            after_a.len(),
            before_a.len() + 2,
            "two secrets, two envs each, * gone"
        );
        // The other project: untouched.
        assert_eq!(rows_of(&db, b), before_b);

        // Launches: dit carries the secrets as before; xq1 names them.
        let dit = crate::projenv::resolve(&db, &cfg, &p, Some(&p.apps[0]), "dit").unwrap();
        let value = |r: &crate::projenv::Resolved, k: &str| {
            r.vars.iter().find(|v| v.key == k).map(|v| v.value.clone())
        };
        assert_eq!(
            value(&dit, "WIDGET_API_TOKEN").as_deref(),
            Some("fake-token-1")
        );
        let xq1 = crate::projenv::resolve(&db, &cfg, &p, Some(&p.apps[0]), "xq1").unwrap();
        assert_eq!(value(&xq1, "WIDGET_API_TOKEN"), None);
        assert!(
            xq1.missing.contains(&"WIDGET_API_TOKEN".to_string()),
            "{:?}",
            xq1.missing
        );
    }
}
