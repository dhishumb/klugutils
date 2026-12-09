//! The env of a project that takes it from the store (onboarded with
//! gitops), as the Env tab and `issei env` see and edit it: every key ×
//! `local` and each environment, each value with where it came from
//! (`gitops`, `.env`, `edited`, or `derived` for `local` worked out from
//! the dev env), the secrets an env still needs as placeholders, and the
//! edits. Issei's store is the source of truth: gitops is only imported
//! (onboarding, refresh) and every value is edited in place.
//!
//! The grid shows exactly what a launch writes: each column is
//! [`projenv::resolve`] for that env and the selected app. Nothing here
//! prints or logs a value.

pub mod text;

use crate::{
    config::Config,
    db::Db,
    envfile,
    model::{App, EnvName, Project},
    projenv::{self, Origin},
};

/// One cell of the grid: a key in one env.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cell {
    /// The value a launch writes; `None` = none (blank counts as none).
    pub value: Option<String>,
    pub secret: bool,
    /// Where the value came from; `None` = no value stored.
    pub origin: Option<Origin>,
    /// Gitops's value for this key and env, when it has one.
    pub gitops_value: Option<String>,
    /// An edited value gitops now gives differently.
    pub gitops_differs: bool,
    /// A secret the app needs with no value here: `- needs value`.
    pub needs_value: bool,
}

/// How many of the app's secrets one env has no value for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Missing {
    pub env: String,
    pub missing: usize,
    pub total: usize,
}

impl Missing {
    /// `3 of 9 secrets missing for xq1`.
    pub fn line(&self) -> String {
        format!(
            "{} of {} secret{} missing for {}",
            self.missing,
            self.total,
            if self.total == 1 { "" } else { "s" },
            self.env
        )
    }
}

/// What the Env tab shows for a project that takes its env from the
/// store.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Grid {
    pub slug: String,
    pub app: Option<String>,
    /// Where its gitops is read from (a folder or the repo's URL).
    pub gitops: String,
    /// The dev env (`local` is worked out from it).
    pub dev: String,
    /// Column names: `local` (when the dev env is stored) then each
    /// environment, in the store's order.
    pub envs: Vec<String>,
    pub keys: Vec<String>,
    /// `cells[key][env]`.
    pub cells: Vec<Vec<Cell>>,
    /// How `local` came to be.
    pub local: Option<String>,
    /// An env that could not be worked out, said.
    pub problem: Option<String>,
    /// Per env, the app's secrets with no value.
    pub missing: Vec<Missing>,
    /// The project's keys [`projenv::OLD_RULE`]
    /// ([`projenv::old_rule_secrets`]): a notice names them and `R`.
    pub old_rule: Vec<String>,
}

impl Grid {
    pub fn col(&self, env: &str) -> Option<usize> {
        self.envs.iter().position(|e| e == env)
    }

    pub fn row(&self, key: &str) -> Option<usize> {
        self.keys.iter().position(|k| k == key)
    }

    pub fn cell(&self, row: usize, col: usize) -> Option<&Cell> {
        self.cells.get(row).and_then(|r| r.get(col))
    }

    /// One line for every env: `all 9 secrets have values`, or the
    /// envs that miss some (`3 of 9 secrets missing for xq1 · …`).
    pub fn missing_line(&self) -> String {
        let total = self.missing.first().map(|m| m.total).unwrap_or(0);
        let short: Vec<String> = self
            .missing
            .iter()
            .filter(|m| m.missing > 0)
            .map(Missing::line)
            .collect();
        match (total, short.is_empty()) {
            (0, _) => "no secrets known for this app".into(),
            (n, true) => format!(
                "every env has a value for {} secret{}",
                if n == 1 {
                    "its".to_string()
                } else {
                    format!("all {n}")
                },
                if n == 1 { "" } else { "s" }
            ),
            (_, false) => short.join(" · "),
        }
    }
}

/// Whether `project` takes its env from the store: onboarded with
/// gitops, not a library, environments stored (what a launch checks:
/// [`projenv::for_launch`]).
pub fn from_store(db: &Db, project: &Project) -> bool {
    let Some(pid) = project.id else {
        return false;
    };
    match db.onboarding(pid) {
        Ok(Some(o)) => {
            !o.library && o.gitops().is_some() && db.project_envs(pid).is_ok_and(|e| !e.is_empty())
        }
        _ => false,
    }
}

/// The grid of `project` for `app` (which decides `local`'s host and
/// port, and adds its own secret keys).
pub fn grid(db: &Db, cfg: &Config, project: &Project, app: Option<&App>) -> Grid {
    let mut g = Grid {
        slug: project.slug.clone(),
        app: app.map(|a| a.app_id.clone()),
        ..Default::default()
    };
    let Some(pid) = project.id else {
        return g;
    };
    if let Ok(Some(o)) = db.onboarding(pid) {
        g.gitops = o.gitops_text().unwrap_or_default();
        g.dev = projenv::layout_for(cfg, &o).dev_env;
    }
    let names = projenv::env_names(db, cfg, pid).unwrap_or_default();
    let mut cols: Vec<(String, projenv::Resolved)> = Vec::new();
    for name in &names {
        match projenv::resolve(db, cfg, project, app, name) {
            Ok(r) => {
                if name == projenv::LOCAL {
                    g.local = Some(r.label.clone());
                }
                cols.push((name.clone(), r));
            }
            Err(e) => g.problem = Some(format!("{name}: {e:#}")),
        }
    }
    let known = projenv::known_secrets(db, pid, app).unwrap_or_default();
    for (_, r) in &cols {
        for v in &r.vars {
            if !g.keys.contains(&v.key) {
                g.keys.push(v.key.clone());
            }
        }
    }
    for k in &known {
        if !g.keys.contains(k) {
            g.keys.push(k.clone());
        }
    }
    g.envs = cols.iter().map(|(n, _)| n.clone()).collect();
    g.cells = g
        .keys
        .iter()
        .map(|k| {
            cols.iter()
                .map(|(_, r)| {
                    let v = r.vars.iter().find(|v| &v.key == k);
                    let meta = r.meta.get(k);
                    Cell {
                        value: v.map(|v| v.value.clone()).filter(|s| !s.is_empty()),
                        secret: v.is_some_and(|v| v.secret) || known.contains(k),
                        origin: v.and(meta.map(|m| m.origin)),
                        gitops_value: meta.and_then(|m| m.gitops_value.clone()),
                        gitops_differs: meta.is_some_and(|m| m.gitops_differs),
                        needs_value: r.missing.contains(k),
                    }
                })
                .collect()
        })
        .collect();
    g.missing = cols
        .iter()
        .map(|(n, r)| Missing {
            env: n.clone(),
            missing: r.missing.len(),
            total: known.len(),
        })
        .collect();
    g.old_rule = projenv::old_rule_secrets(db, pid).unwrap_or_default();
    g
}

/// The store env `typed` names for `project`: one of its envs (`local`,
/// `dit`, `xq1`, …), else `local` / `dev` / `qa` / `prod` mapped as a
/// launch maps them. The error lists its envs.
pub fn env_name(db: &Db, cfg: &Config, project: &Project, typed: &str) -> anyhow::Result<String> {
    let pid = project
        .id
        .ok_or_else(|| anyhow::anyhow!("project {} is not stored", project.slug))?;
    let names = projenv::env_names(db, cfg, pid)?;
    let t = typed.trim();
    if names.iter().any(|n| n == t) {
        return Ok(t.to_string());
    }
    if let (Ok(e), Some(o)) = (t.parse::<EnvName>(), db.onboarding(pid)?)
        && let Ok(n) = projenv::launch_env_name(&projenv::layout_for(cfg, &o), e, &project.slug)
        && names.contains(&n)
    {
        return Ok(n);
    }
    anyhow::bail!(
        "`{}` has no `{t}` environment (it has: {})",
        project.slug,
        names.join(", ")
    )
}

/// Set `key` in `env` (a column name) to `value`. A new value is secret
/// when `secret` says so, else when the app needs it as a secret, the
/// env shows it as one, or its name says so. Whether it was created.
#[allow(clippy::too_many_arguments)]
pub fn set(
    db: &Db,
    cfg: &Config,
    project: &Project,
    app: Option<&App>,
    env: &str,
    key: &str,
    value: &str,
    secret: Option<bool>,
) -> anyhow::Result<bool> {
    let pid = project
        .id
        .ok_or_else(|| anyhow::anyhow!("project {} is not stored", project.slug))?;
    if !envfile::is_valid_key(key) {
        anyhow::bail!(
            "`{key}` is not an env key (letters, digits and _, not starting with a digit)"
        );
    }
    let env = env_name(db, cfg, project, env)?;
    let flag = secret;
    let secret = match (secret, db.project_var(pid, &env, key)?) {
        (Some(s), _) => Some(s),
        (None, Some(_)) => None,
        (None, None) => {
            let shown = projenv::resolve(db, cfg, project, app, &env)
                .ok()
                .and_then(|r| r.vars.into_iter().find(|v| v.key == key))
                .is_some_and(|v| v.secret);
            Some(
                shown
                    || projenv::known_secrets(db, pid, app)?
                        .iter()
                        .any(|k| k == key)
                    || envfile::is_secret_pair(key, value),
            )
        }
    };
    let created = db.set_project_value(pid, &env, key, value, secret)?;
    // A flag given is the key's in every env, as for an app's own
    // values, and the owner's mark: kept over every later import.
    if let Some(s) = flag {
        db.mark_project_key(pid, key, s)?;
    }
    Ok(created)
}

/// Remove `keys` from one env, all or nothing: the keys it has no
/// stored value for when any is missing.
pub fn unset(
    db: &Db,
    cfg: &Config,
    project: &Project,
    env: &str,
    keys: &[String],
) -> anyhow::Result<Result<String, Vec<String>>> {
    let pid = project
        .id
        .ok_or_else(|| anyhow::anyhow!("project {} is not stored", project.slug))?;
    let env = env_name(db, cfg, project, env)?;
    Ok(db.remove_project_vars(pid, &env, keys)?.map(|()| env))
}

/// Take gitops's value for `key` in `env`.
pub fn take_gitops(db: &Db, project: &Project, env: &str, key: &str) -> anyhow::Result<()> {
    let pid = project
        .id
        .ok_or_else(|| anyhow::anyhow!("project {} is not stored", project.slug))?;
    if !db.take_gitops_value(pid, env, key)? {
        anyhow::bail!("gitops has no value for {key} in {env}");
    }
    Ok(())
}

/// Add `key` to every env, blank (a secret when its name says so). How
/// many envs got it.
pub fn add_key(db: &Db, cfg: &Config, project: &Project, key: &str) -> anyhow::Result<usize> {
    let pid = project
        .id
        .ok_or_else(|| anyhow::anyhow!("project {} is not stored", project.slug))?;
    if !envfile::is_valid_key(key) {
        anyhow::bail!("`{key}` is not a valid key");
    }
    let secret = envfile::is_secret_key(key);
    let mut n = 0;
    for env in projenv::env_names(db, cfg, pid)? {
        if db.project_var(pid, &env, key)?.is_none() {
            db.set_project_value(pid, &env, key, "", Some(secret))?;
            n += 1;
        }
    }
    Ok(n)
}

/// Delete `key` from every env of the project, and from its apps' own
/// values (the sample's keys), so it is no placeholder either. How many
/// store values went.
pub fn delete_key(db: &Db, project: &Project, key: &str) -> anyhow::Result<usize> {
    let pid = project
        .id
        .ok_or_else(|| anyhow::anyhow!("project {} is not stored", project.slug))?;
    let n = db.delete_project_key(pid, key)?;
    for a in &project.apps {
        if let Some(id) = a.id {
            db.env_remove_key(id, key)?;
        }
    }
    Ok(n)
}

/// Flip whether `key` is secret ([`mark`] with the other flag). The new
/// flag.
pub fn toggle_secret(
    db: &Db,
    project: &Project,
    app: Option<&App>,
    key: &str,
) -> anyhow::Result<bool> {
    let pid = project
        .id
        .ok_or_else(|| anyhow::anyhow!("project {} is not stored", project.slug))?;
    let now = projenv::known_secrets(db, pid, app)?
        .iter()
        .any(|k| k == key);
    mark(db, project, key, !now)?;
    Ok(!now)
}

/// The owner's word on `key`: a secret (masked everywhere; an env with
/// no value shows `- needs value` and a launch there is refused without
/// `--force`) or plain (shown; nothing missing), in every env of the
/// project and in its apps' own values. No value changes. The mark is
/// kept: onboarding again and a refresh never undo it, and a value
/// stored later for the key takes it. How many store values took it.
pub fn mark(db: &Db, project: &Project, key: &str, secret: bool) -> anyhow::Result<usize> {
    let pid = project
        .id
        .ok_or_else(|| anyhow::anyhow!("project {} is not stored", project.slug))?;
    let n = db.mark_project_key(pid, key, secret)?;
    for a in &project.apps {
        if let Some(id) = a.id {
            db.env_set_secret(id, key, secret)?;
        }
    }
    db.rebuild_master()?;
    Ok(n)
}

/// The keys of `project` that are a secret only by the pre-5.0 rule
/// ([`projenv::old_rule_secrets`]); none for a project whose env is not
/// in the store ([`from_store`]).
pub fn old_rule(db: &Db, project: &Project) -> anyhow::Result<Vec<String>> {
    match project.id {
        Some(pid) if from_store(db, project) => projenv::old_rule_secrets(db, pid),
        _ => Ok(Vec::new()),
    }
}

/// Make the keys [`old_rule`] names plain, each exactly as `issei env
/// mark <slug> KEY --plain` does ([`mark`]: the owner's mark, kept over
/// every refresh and onboarding again). `only`: just these of them (the
/// keys a confirm named; one that is no longer a candidate is left
/// alone). The keys made plain, by name; no value is read or changed.
pub fn relax(db: &Db, project: &Project, only: Option<&[String]>) -> anyhow::Result<Vec<String>> {
    let keys: Vec<String> = old_rule(db, project)?
        .into_iter()
        .filter(|k| only.is_none_or(|o| o.contains(k)))
        .collect();
    for k in &keys {
        mark(db, project, k, false)?;
    }
    Ok(keys)
}

/// Copy `from`'s values into `to` where `to` has none (its placeholders
/// and the keys it lacks); a value `to` has is kept. (filled, kept).
pub fn copy_column(
    db: &Db,
    cfg: &Config,
    project: &Project,
    app: Option<&App>,
    from: &str,
    to: &str,
) -> anyhow::Result<(usize, usize)> {
    let pid = project
        .id
        .ok_or_else(|| anyhow::anyhow!("project {} is not stored", project.slug))?;
    let to = env_name(db, cfg, project, to)?;
    let src = projenv::resolve(db, cfg, project, app, from)?;
    let dst = projenv::resolve(db, cfg, project, app, &to)?;
    let (mut filled, mut kept) = (0, 0);
    for v in src.vars.iter().filter(|v| !v.value.trim().is_empty()) {
        let has = dst
            .vars
            .iter()
            .any(|d| d.key == v.key && !d.value.trim().is_empty());
        if has {
            kept += 1;
        } else {
            db.set_project_value(pid, &to, &v.key, &v.value, Some(v.secret))?;
            filled += 1;
        }
    }
    Ok((filled, kept))
}

/// What [`set_across`] did: where the value went, and where it could
/// not go, with the reason. Labels and reasons only, never the value.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Across {
    /// `widget-api (xq1)` for a gitops project, `shop/web (qa)` for an
    /// app's own values.
    pub set: Vec<String>,
    pub skipped: Vec<String>,
}

impl Across {
    /// `set API_KEY in 2 place(s): widget-api (xq1), shop/web (qa)`,
    /// then what was skipped and why.
    pub fn line(&self, key: &str) -> String {
        let mut s = format!(
            "set {key} in {} place(s){}",
            self.set.len(),
            if self.set.is_empty() {
                String::new()
            } else {
                format!(": {}", self.set.join(", "))
            }
        );
        if !self.skipped.is_empty() {
            s.push_str(&format!("; skipped: {}", self.skipped.join("; ")));
        }
        s
    }
}

/// Set `key` to `value` in one env, typed as `env`, for every app in
/// `targets`: an app of a project whose env is in the store sets the
/// project's value (once per project) in the store env `env` names
/// ([`env_name`]: one of its envs, or local / dev / qa / prod as a
/// launch maps them), any other app its own value in local / dev / qa /
/// prod. A target `env` names nothing for is skipped, with the reason.
pub fn set_across(
    db: &Db,
    cfg: &Config,
    targets: &[(Project, App)],
    env: &str,
    key: &str,
    value: &str,
) -> anyhow::Result<Across> {
    if !envfile::is_valid_key(key) {
        anyhow::bail!("`{key}` is not a valid key");
    }
    let mut out = Across::default();
    let mut done: Vec<i64> = Vec::new();
    let mut store = false;
    for (p, a) in targets {
        if from_store(db, p) {
            let Some(pid) = p.id else { continue };
            if done.contains(&pid) {
                continue;
            }
            done.push(pid);
            match env_name(db, cfg, p, env) {
                Ok(name) => {
                    set(db, cfg, p, Some(a), &name, key, value, None)?;
                    store = true;
                    out.set.push(format!("{} ({name})", p.slug));
                }
                Err(e) => out.skipped.push(format!("{e:#}")),
            }
            continue;
        }
        let Some(id) = a.id else { continue };
        match env.trim().parse::<EnvName>() {
            Ok(e) => {
                db.env_set_across(&[id], e, key, value)?;
                out.set.push(format!("{}/{} ({e})", p.slug, a.app_id));
            }
            Err(_) => out.skipped.push(format!(
                "`{}/{}` has no `{}` env (local, dev, qa, prod)",
                p.slug,
                a.app_id,
                env.trim()
            )),
        }
    }
    if store {
        db.rebuild_master()?;
    }
    Ok(out)
}

/// One row of `issei env show` for a project that takes its env from
/// the store: the fields of the classic rows, then where the value came
/// from (added fields only).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Row {
    pub app: String,
    pub env: String,
    pub key: String,
    /// The mask when `masked`; empty for a placeholder.
    pub value: String,
    pub secret: bool,
    pub masked: bool,
    /// `gitops`, `.env`, `edited` or `derived`; `null` = no value.
    pub origin: Option<&'static str>,
    /// An edited value gitops now gives differently.
    pub gitops_differs: bool,
    /// A secret the app needs with no value in this env.
    pub needs_value: bool,
}

/// The rows of `project` (`app` narrows to one app, `env` to one env:
/// a column name, or local / dev / qa / prod as a launch maps them),
/// secrets masked unless `reveal`.
pub fn rows(
    db: &Db,
    cfg: &Config,
    project: &Project,
    app: Option<&str>,
    env: Option<&str>,
    reveal: bool,
) -> anyhow::Result<Vec<Row>> {
    let env = match env {
        Some(e) => Some(env_name(db, cfg, project, e)?),
        None => None,
    };
    // The listing order (`projenv::order_envs`: local, dit, xq1, prod
    // by default), the same as the text output and every other list.
    let stored = match project.id {
        Some(pid) => projenv::env_names(db, cfg, pid)?,
        None => Vec::new(),
    };
    let mut out = Vec::new();
    for a in project
        .apps
        .iter()
        .filter(|a| app.is_none_or(|id| a.app_id == id))
    {
        let g = grid(db, cfg, project, Some(a));
        for name in &stored {
            let Some(c) = g.col(name) else {
                continue;
            };
            if env.as_ref().is_some_and(|e| e != name) {
                continue;
            }
            for (r, key) in g.keys.iter().enumerate() {
                let cell = &g.cells[r][c];
                if cell.value.is_none() && !cell.needs_value && cell.origin.is_none() {
                    continue;
                }
                let value = cell.value.clone().unwrap_or_default();
                let masked = cell.secret && !reveal && !value.is_empty();
                out.push(Row {
                    app: a.app_id.clone(),
                    env: name.clone(),
                    key: key.clone(),
                    value: if masked {
                        crate::db::browse::MASK.to_string()
                    } else {
                        value
                    },
                    secret: cell.secret,
                    masked,
                    origin: cell.origin.map(Origin::label),
                    gitops_differs: cell.gitops_differs,
                    needs_value: cell.needs_value,
                });
            }
        }
    }
    Ok(out)
}
