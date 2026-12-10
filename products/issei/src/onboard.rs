//! Store a scanned [`Draft`] as a project with blank env skeletons, and
//! rescan a stored project to pick up new apps.

use std::path::Path;

use crate::{
    config::Config,
    db::Db,
    detect::{self, Draft},
    envops,
    model::{App, EnvName, Project},
};

/// What onboarding wrote.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OnboardReport {
    pub slug: String,
    pub apps: usize,
    /// Env rows written (keys × 4 envs, summed over apps).
    pub env_rows: usize,
    /// Apps whose existing `.env` became their local env.
    pub imported: Vec<String>,
    pub notes: Vec<String>,
}

/// Insert the draft as a new project (its root must not be stored yet)
/// and seed all four envs of every app from its sample.
pub fn onboard(db: &Db, draft: Draft) -> anyhow::Result<(Project, OnboardReport)> {
    if let Some(existing) = db.project_by_root(&draft.root)? {
        anyhow::bail!(
            "{} is already onboarded as `{}` (use rescan)",
            draft.root.display(),
            existing.slug
        );
    }
    let slug = db.free_slug(&draft.root)?;
    // The launch configs the user kept: apps like the detected ones,
    // with the values of their `env`.
    let chosen = detect::vscode::chosen(&draft.vscode);
    let mut apps = draft.apps;
    // One program is one app (6.0.0): a config that runs a detected
    // app's program is that app's debug setup (the first per app; a
    // later one only adds what the app lacks), its `env` that app's.
    let mut setup_notes = Vec::new();
    let mut setup_env: Vec<(String, detect::vscode::EnvPairs)> = Vec::new();
    for (app_id, c) in detect::vscode::debug_setups(&draft.vscode) {
        let Some(a) = apps.iter_mut().find(|a| a.app_id == app_id) else {
            continue;
        };
        let from = c.to_app();
        if a.debug_from.is_none() {
            crate::fold::apply_debug_setup(a, &from, &draft.root);
            setup_notes.push(format!(
                "{app_id}: launch.json \"{}\" debugs the same program, so it is {app_id}'s debug setup, not an app of its own",
                c.name
            ));
        } else {
            crate::fold::keep_settings(a, &from);
            setup_notes.push(format!(
                "{app_id}: launch.json \"{}\" runs the same program too; {app_id} keeps \"{}\" as its debug setup",
                c.name,
                a.debug_from.as_deref().unwrap_or_default()
            ));
        }
        if !c.env.0.is_empty() {
            setup_env.push((app_id, c.env.clone()));
        }
    }
    apps.extend(chosen.iter().map(|(a, _)| a.clone()));
    let mut project = Project {
        id: None,
        slug: slug.clone(),
        name: draft.name,
        root: draft.root,
        apps,
        added_at: String::new(),
    };
    db.insert_project(&mut project)?;
    let mut report = OnboardReport {
        slug,
        apps: project.apps.len(),
        env_rows: 0,
        imported: Vec::new(),
        notes: draft.notes,
    };
    report.notes.extend(setup_notes);
    for app in &project.apps {
        report.env_rows += seed_envs(db, &project.root, app)?;
        // A filled-in env file already there (its `.env`, else its
        // `.env.local`, `.env.dev`, … : `detect::own_env_file`) is the
        // developer's local env: take its values so nothing has to be
        // typed twice.
        let own = detect::own_env_file(&project.root, app);
        let env_file = project.root.join(own.as_ref().unwrap_or(&app.env_target));
        if let Some(id) = app.id
            && env_file.is_file()
        {
            match envops::import_file(db, id, EnvName::Local, &env_file) {
                Ok(c) => {
                    report.env_rows += c.added;
                    report.imported.push(app.app_id.clone());
                    let mut note = format!(
                        "{}: {} value(s) from {} imported into local ({} new key(s))",
                        app.app_id,
                        c.added + c.changed,
                        own.as_ref().unwrap_or(&app.env_target).display(),
                        c.added
                    );
                    // Without a sample the other envs would stay empty:
                    // give them the same keys, blank, so the grid lines
                    // up and lint sees what is missing.
                    if app.sample.is_none() {
                        let text = std::fs::read_to_string(&env_file).unwrap_or_default();
                        let mut vars = crate::envfile::EnvDoc::parse(&text).to_vars();
                        vars.iter_mut().for_each(|v| v.value.clear());
                        let blank = crate::envfile::render_vars(&vars);
                        let c = envops::resync(db, app, &blank)?;
                        report.env_rows += c.added;
                        note.push_str(&format!(
                            "; no sample, so dev / qa / prod got its {} key(s) blank",
                            vars.len()
                        ));
                    }
                    report.notes.push(note);
                }
                Err(e) => report.notes.push(format!("{}: {e}", app.app_id)),
            }
        }
        if let (Some(id), Some((_, env))) =
            (app.id, chosen.iter().find(|(a, _)| a.app_id == app.app_id))
            && !env.0.is_empty()
        {
            report.env_rows += config_env(db, id, &app.app_id, env, &mut report.notes)?;
        }
        if let Some(id) = app.id {
            for (_, env) in setup_env.iter().filter(|(a, _)| *a == app.app_id) {
                report.env_rows += config_env(db, id, &app.app_id, env, &mut report.notes)?;
            }
        }
    }
    Ok((project, report))
}

/// A launch config's `env` goes where an app's local values go (over
/// its env file's, as in the editor), its keys blank in dev / qa / prod.
/// The note names keys and counts, never a value.
fn config_env(
    db: &Db,
    id: i64,
    app_id: &str,
    env: &detect::vscode::EnvPairs,
    notes: &mut Vec<String>,
) -> anyhow::Result<usize> {
    let text: String = env
        .0
        .iter()
        .filter(|(k, _)| crate::envfile::is_valid_key(k))
        .map(|(k, v)| format!("{}\n", crate::envfile::dotenv_line(k, v)))
        .collect();
    let blank: String = env
        .0
        .iter()
        .filter(|(k, _)| crate::envfile::is_valid_key(k))
        .map(|(k, _)| format!("{k}=\n"))
        .collect();
    let c = envops::import_values(db, id, EnvName::Local, &text)?;
    let mut rows = c.added;
    for e in [EnvName::Dev, EnvName::Qa, EnvName::Prod] {
        rows += envops::import_values(db, id, e, &blank)?.added;
    }
    let skipped = env
        .0
        .iter()
        .filter(|(k, _)| !crate::envfile::is_valid_key(k))
        .count();
    notes.push(format!(
        "{app_id}: {} value(s) from its launch config imported into local ({}){}; dev / qa / prod got the keys blank",
        c.added + c.changed,
        env.keys().join(", "),
        if skipped > 0 {
            format!(", {skipped} key(s) that are not env names skipped")
        } else {
            String::new()
        }
    ));
    Ok(rows)
}

/// Create the four env skeletons for one app from its sample (no-op
/// when it has none). Returns rows written.
pub fn seed_envs(db: &Db, root: &Path, app: &App) -> anyhow::Result<usize> {
    let Some(sample) = &app.sample else {
        return Ok(0);
    };
    let text = std::fs::read_to_string(root.join(sample))?;
    let counts = envops::resync(db, app, &text)?;
    Ok(counts.added)
}

/// Scan a stored project again: apps that are new (by dir + kind +
/// app_id) are added disabled, apps that vanished are reported, and
/// every app with a sample is re-synced.
pub fn rescan(db: &Db, cfg: &Config, project: &Project) -> anyhow::Result<OnboardReport> {
    let draft = detect::scan(&project.root, cfg)?;
    let pid = project
        .id
        .ok_or_else(|| anyhow::anyhow!("project is not stored"))?;
    let mut report = OnboardReport {
        slug: project.slug.clone(),
        apps: project.apps.len(),
        env_rows: 0,
        imported: Vec::new(),
        notes: draft.notes,
    };
    let same = |a: &App, b: &App| a.dir == b.dir && a.kind == b.kind && a.app_id == b.app_id;
    for mut app in draft.apps {
        if project.apps.iter().any(|have| same(have, &app)) {
            continue;
        }
        app.enabled = false;
        db.insert_app(pid, &mut app)?;
        report.env_rows += seed_envs(db, &project.root, &app)?;
        report.apps += 1;
        report
            .notes
            .push(format!("{}: new app added (disabled)", app.app_id));
    }
    let now = detect::scan(&project.root, cfg)?;
    for have in &project.apps {
        // An app taken from a launch config is detected while it is
        // still there.
        let still = now.apps.iter().any(|a| same(a, have))
            || now
                .vscode
                .iter()
                .any(|c| c.app_id == have.app_id && c.dir == have.dir);
        if !still {
            report.notes.push(format!(
                "{}: no longer detected at {} (kept; delete it if it is gone)",
                have.app_id,
                have.dir.display()
            ));
        }
        report.env_rows += seed_envs(db, &project.root, have)?;
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{detect::fixture, model::EnvName};

    #[test]
    fn onboard_seeds_four_envs_per_app() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(dir.path()).unwrap();
        let cfg = Config::default();
        let draft = detect::scan(&fixture("node-pnpm-mono"), &cfg).unwrap();
        let (project, report) = onboard(&db, draft).unwrap();
        assert_eq!(report.slug, "node-pnpm-mono");
        assert_eq!(report.apps, 2);
        // api: 4 keys, web: 1 key, × 4 envs
        assert_eq!(report.env_rows, 20);
        let api = &project.apps[0];
        let local = db.env_list(api.id.unwrap(), EnvName::Local).unwrap();
        let pairs: Vec<(&str, &str)> = local
            .iter()
            .map(|v| (v.key.as_str(), v.value.as_str()))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("APP_PORT", "4000"),
                ("DB_PORT", "5432"),
                ("REDIS_URL", "redis://localhost:6379"),
                ("JWT_SECRET", "")
            ]
        );
        assert!(local[3].secret);
        // Second onboarding of the same root is refused.
        let draft = detect::scan(&fixture("node-pnpm-mono"), &cfg).unwrap();
        assert!(
            onboard(&db, draft)
                .unwrap_err()
                .to_string()
                .contains("already")
        );
    }

    #[test]
    fn onboard_imports_an_existing_env_file_into_local() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("node-single");
        copy_dir(&fixture("node-single"), &repo);
        std::fs::write(
            repo.join(".env"),
            "PORT=3100\nAPI_KEY=sk-live\nEXTRA=1\nbad line\n",
        )
        .unwrap();
        let db = Db::open(&tmp.path().join("store")).unwrap();
        let draft = detect::scan(&repo, &Config::default()).unwrap();
        let (project, report) = onboard(&db, draft).unwrap();
        let app = &project.apps[0];
        assert!(
            report
                .notes
                .iter()
                .any(|n| n.contains("imported into local")),
            "{:?}",
            report.notes
        );
        let get = |env: EnvName, k: &str| {
            db.env_get(app.id.unwrap(), env, k)
                .unwrap()
                .map(|v| v.value)
        };
        assert_eq!(get(EnvName::Local, "PORT").as_deref(), Some("3100"));
        assert_eq!(get(EnvName::Local, "API_KEY").as_deref(), Some("sk-live"));
        assert_eq!(get(EnvName::Local, "EXTRA").as_deref(), Some("1"));
        // The sample's shape stays: NODE_ENV kept, nothing removed.
        assert_eq!(
            get(EnvName::Local, "NODE_ENV").as_deref(),
            Some("development")
        );
        // Other envs are untouched.
        assert_eq!(get(EnvName::Dev, "PORT").as_deref(), Some("3000"));
        assert_eq!(get(EnvName::Dev, "API_KEY").as_deref(), Some(""));
        assert_eq!(get(EnvName::Dev, "EXTRA"), None);
    }

    #[test]
    fn without_a_sample_the_env_file_supplies_the_keys() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("node-single");
        copy_dir(&fixture("node-single"), &repo);
        std::fs::remove_file(repo.join(".env.example")).unwrap();
        std::fs::write(
            repo.join(".env"),
            "# the port\nPORT=3100\nAPI_KEY=sk-live\nDB_URL=postgres://x\n",
        )
        .unwrap();
        let db = Db::open(&tmp.path().join("store")).unwrap();
        let draft = detect::scan(&repo, &Config::default()).unwrap();
        assert!(
            draft
                .notes
                .iter()
                .any(|n| n.contains(".env is used instead")),
            "{:?}",
            draft.notes
        );
        let (project, report) = onboard(&db, draft).unwrap();
        let app = &project.apps[0];
        assert!(app.sample.is_none());
        assert_eq!(app.port_key.as_deref(), Some("PORT"));
        assert_eq!(app.default_port, Some(3100));
        assert_eq!(report.imported, vec!["web"]);
        let get = |env: EnvName, k: &str| {
            db.env_get(app.id.unwrap(), env, k)
                .unwrap()
                .map(|v| v.value)
        };
        assert_eq!(get(EnvName::Local, "PORT").as_deref(), Some("3100"));
        assert_eq!(get(EnvName::Local, "API_KEY").as_deref(), Some("sk-live"));
        // The other envs have the same keys, all blank.
        for env in [EnvName::Dev, EnvName::Qa, EnvName::Prod] {
            assert_eq!(get(env, "PORT").as_deref(), Some(""), "{env}");
            assert_eq!(get(env, "API_KEY").as_deref(), Some(""), "{env}");
            assert_eq!(get(env, "DB_URL").as_deref(), Some(""), "{env}");
        }
        assert!(
            report.notes.iter().any(|n| n.contains("blank")),
            "{:?}",
            report.notes
        );
    }

    #[test]
    fn rescan_adds_new_apps_disabled_and_keeps_values() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(dir.path()).unwrap();
        let cfg = Config::default();
        // Copy a fixture so we can add an app to it.
        let work = tempfile::tempdir().unwrap();
        let root = work.path().join("repo");
        copy_dir(&fixture("node-single"), &root);
        let draft = detect::scan(&root, &cfg).unwrap();
        let (project, _) = onboard(&db, draft).unwrap();
        let web = &project.apps[0];
        db.env_set_value(web.id.unwrap(), EnvName::Qa, "PORT", "3999")
            .unwrap();

        std::fs::create_dir_all(root.join("e2e")).unwrap();
        std::fs::write(root.join("e2e/locustfile.py"), "").unwrap();
        let stored = db.get_project(&project.slug).unwrap().unwrap();
        let report = rescan(&db, &cfg, &stored).unwrap();
        assert_eq!(report.apps, 2);
        assert!(report.notes.iter().any(|n| n.contains("new app added")));
        let again = db.get_project(&project.slug).unwrap().unwrap();
        let l = again.apps.iter().find(|a| a.app_id == "locust").unwrap();
        assert!(!l.enabled);
        assert_eq!(
            db.env_get(web.id.unwrap(), EnvName::Qa, "PORT")
                .unwrap()
                .unwrap()
                .value,
            "3999"
        );
    }

    fn copy_dir(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap().flatten() {
            let p = e.path();
            let dest = to.join(e.file_name());
            if p.is_dir() {
                copy_dir(&p, &dest);
            } else {
                std::fs::copy(&p, &dest).unwrap();
            }
        }
    }
}
