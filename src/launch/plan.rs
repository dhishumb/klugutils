//! From stored apps to concrete commands.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use crate::{
    config::Config,
    db::Db,
    envfile::render_vars,
    model::{App, AppKind, AppRole, DebugKind, EnvName, EnvPolicy, Mode, Project},
};

use super::ports;

/// How an app counts as up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadyCheck {
    /// A TCP connect to this port on loopback succeeds.
    Tcp(u16),
    /// The process exits with status 0.
    Exit0,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppLaunch {
    /// Unique within the plan: `<slug>/<app>` when several projects
    /// launch together, the bare app id otherwise.
    pub app_id: String,
    /// The project the app belongs to, and its root.
    pub project_slug: String,
    pub root: PathBuf,
    pub kind: AppKind,
    pub role: AppRole,
    /// Must exit 0 before `argv` is started (e.g. `cargo build`).
    pub pre: Option<Vec<String>>,
    pub argv: Vec<String>,
    pub cwd: PathBuf,
    /// Overlaid on the parent environment.
    pub env: Vec<(String, String)>,
    /// Taken out of the parent environment first (a Python app in a
    /// venv runs without `PYTHONHOME`, as `bin/activate` does).
    pub env_unset: Vec<String>,
    /// The Python venv the commands run in, when one was found or set
    /// (`argv` and `pre` are spawned through [`AppLaunch::exec_argv`]).
    pub venv: Option<super::venv::Venv>,
    /// Absolute path of the `.env` written for this app.
    pub env_target: PathBuf,
    pub env_text: String,
    /// What was done with the app's own file to get `env_text`.
    pub env_policy: EnvPolicy,
    /// Keys of the app's own file kept with their own value (0 under
    /// `replace`, or when there was no file).
    pub env_kept: usize,
    pub port: Option<u16>,
    pub debug_port: Option<u16>,
    pub ready: ReadyCheck,
    pub debug_kind: DebugKind,
    pub debug_program: Option<PathBuf>,
    /// Keys the app marks required that are blank in this env.
    pub blank_required: Vec<String>,
    /// Things pre-flight should surface as warnings.
    pub warnings: Vec<String>,
    /// Things pre-flight should surface as errors (a venv setting that
    /// names no venv).
    pub errors: Vec<String>,
}

impl AppLaunch {
    /// What to spawn for one of the app's commands: the argv itself, or
    /// wrapped in the venv's `bin/activate` (see [`super::venv`]).
    pub fn exec_argv(&self, argv: &[String]) -> Vec<String> {
        match &self.venv {
            Some(v) => v.wrap(argv),
            None => argv.to_vec(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchPlan {
    /// The project's slug, or `a+b+c` when several launch together.
    pub project_slug: String,
    /// The project's row; `None` when the plan spans projects.
    pub project_id: Option<i64>,
    /// The first project's root (every app carries its own).
    pub root: PathBuf,
    pub env: EnvName,
    pub mode: Mode,
    pub apps: Vec<AppLaunch>,
}

impl LaunchPlan {
    /// Apps that must open a port.
    pub fn services(&self) -> impl Iterator<Item = &AppLaunch> {
        self.apps.iter().filter(|a| a.role == AppRole::Service)
    }

    /// The distinct projects in the plan, `(slug, root)`, in plan order.
    pub fn projects(&self) -> Vec<(String, PathBuf)> {
        let mut out: Vec<(String, PathBuf)> = Vec::new();
        for a in &self.apps {
            if !out.iter().any(|(s, _)| *s == a.project_slug) {
                out.push((a.project_slug.clone(), a.root.clone()));
            }
        }
        out
    }
}

/// Build the plan for one project's `app_ids` (every enabled app when
/// empty). `is_free` decides debug-port allocation; pass
/// [`ports::is_free`] outside tests.
pub fn build(
    db: &Db,
    cfg: &Config,
    project: &Project,
    env: EnvName,
    mode: Mode,
    app_ids: &[String],
    is_free: &dyn Fn(u16) -> bool,
) -> anyhow::Result<LaunchPlan> {
    build_many(db, cfg, &[(project, app_ids)], env, mode, is_free)
}

/// One plan for several projects at once: their apps start together,
/// share the port checks and the debug-port pool, and go down together.
/// App ids are prefixed `<slug>/` when there is more than one project.
pub fn build_many(
    db: &Db,
    cfg: &Config,
    selection: &[(&Project, &[String])],
    env: EnvName,
    mode: Mode,
    is_free: &dyn Fn(u16) -> bool,
) -> anyhow::Result<LaunchPlan> {
    build_many_with(db, cfg, selection, env, mode, None, is_free)
}

/// [`build_many`] with an env policy for every app of the launch
/// (`issei launch --env-policy`), over the apps' own and the setting.
pub fn build_many_with(
    db: &Db,
    cfg: &Config,
    selection: &[(&Project, &[String])],
    env: EnvName,
    mode: Mode,
    policy: Option<EnvPolicy>,
    is_free: &dyn Fn(u16) -> bool,
) -> anyhow::Result<LaunchPlan> {
    if selection.is_empty() {
        anyhow::bail!("no apps selected");
    }
    let multi = selection.len() > 1;
    let mut launches = Vec::new();
    for (project, app_ids) in selection {
        let selected: Vec<&App> = project
            .apps
            .iter()
            .filter(|a| {
                if app_ids.is_empty() {
                    a.enabled
                } else {
                    app_ids.contains(&a.app_id)
                }
            })
            .collect();
        if selected.is_empty() {
            anyhow::bail!("no apps selected in {}", project.slug);
        }
        for id in app_ids.iter() {
            if !project.apps.iter().any(|a| a.app_id == *id) {
                anyhow::bail!("no app `{id}` in {}", project.slug);
            }
        }
        for app in &selected {
            let mut l = build_app(db, cfg, project, app, env, mode, policy)?;
            if multi {
                l.app_id = format!("{}/{}", project.slug, l.app_id);
            }
            launches.push(l);
        }
    }

    let first = selection[0].0;
    let mut plan = LaunchPlan {
        project_slug: selection
            .iter()
            .map(|(p, _)| p.slug.as_str())
            .collect::<Vec<_>>()
            .join("+"),
        project_id: if multi { None } else { first.id },
        root: first.root.clone(),
        env,
        mode,
        apps: Vec::new(),
    };

    // Service ports first, so debug ports avoid them.
    let mut taken: HashSet<u16> = HashSet::new();
    for l in &launches {
        if let Some(p) = l.port {
            taken.insert(p);
        }
    }
    if mode == Mode::Debug {
        for l in &mut launches {
            let base = match l.debug_kind {
                DebugKind::Node => cfg.ports.node_debug_base,
                DebugKind::Debugpy => cfg.ports.python_debug_base,
                _ => continue,
            };
            match ports::allocate(base, cfg.ports.debug_span, &mut taken, is_free) {
                Some(p) => {
                    l.debug_port = Some(p);
                    let p = p.to_string();
                    for t in &mut l.argv {
                        *t = t.replace("{debug_port}", &p);
                    }
                    for (_, v) in &mut l.env {
                        *v = v.replace("{debug_port}", &p);
                    }
                }
                None => l.warnings.push(format!(
                    "no free debug port in {base}..{}",
                    base.saturating_add(cfg.ports.debug_span)
                )),
            }
        }
    }
    plan.apps = launches;
    Ok(plan)
}

fn build_app(
    db: &Db,
    cfg: &Config,
    project: &Project,
    app: &App,
    env: EnvName,
    mode: Mode,
    policy: Option<EnvPolicy>,
) -> anyhow::Result<AppLaunch> {
    let id = app
        .id
        .ok_or_else(|| anyhow::anyhow!("app {} is not stored", app.app_id))?;
    let vars = db.env_list(id, env)?;
    let app_dir = project.root.join(&app.dir);
    let cwd = if app.dir.as_os_str() == "." {
        project.root.clone()
    } else {
        app_dir.clone()
    };
    let env_target = project.root.join(&app.env_target);

    let port: Option<u16> = app
        .port_key
        .as_ref()
        .and_then(|k| vars.iter().find(|v| &v.key == k))
        .and_then(|v| v.value.trim().parse().ok())
        .or(app.default_port);

    let blank_required: Vec<String> = app
        .required_keys
        .iter()
        .filter(|k| {
            // The port key is satisfied by default_port.
            if Some(*k) == app.port_key.as_ref() && port.is_some() {
                return false;
            }
            vars.iter()
                .find(|v| &v.key == *k)
                .is_none_or(|v| v.value.trim().is_empty())
        })
        .cloned()
        .collect();

    let mut warnings = Vec::new();
    let role = if mode == Mode::Test {
        AppRole::Task
    } else {
        app.role
    };
    let (pre, mut argv) = match mode {
        Mode::Run => (None, app.run.clone()),
        Mode::Test => (None, app.test.clone()),
        Mode::Debug => {
            let pre = (!app.debug_pre.is_empty()).then(|| app.debug_pre.clone());
            if app.debug.is_empty() {
                warnings.push("no debug command; running the normal command".into());
                (pre, app.run.clone())
            } else {
                (pre, app.debug.clone())
            }
        }
    };
    if argv.first().is_some_and(|t| t.starts_with("NODE_OPTIONS=")) && mode == Mode::Debug {
        warnings.push(
            "inspector via NODE_OPTIONS: the package manager may claim the port first; set a direct `node --inspect …` debug command if attach fails"
                .into(),
        );
    }

    // Values: non-blank vars, plus the resolved port.
    let mut store_pairs: Vec<(String, String)> = vars
        .iter()
        .filter(|v| !v.value.is_empty())
        .map(|v| (v.key.clone(), v.value.clone()))
        .collect();
    if let (Some(k), Some(p)) = (&app.port_key, port)
        && !store_pairs.iter().any(|(key, _)| key == k)
    {
        store_pairs.push((k.clone(), p.to_string()));
    }
    // The app's own file, under the policy: the flag, else the app's,
    // else the setting.
    let env_policy = policy
        .or(app.env_policy)
        .unwrap_or_else(|| cfg.env_policy_value());
    let own = match env_policy {
        EnvPolicy::Replace => None,
        _ => std::fs::read_to_string(&env_target).ok(),
    };
    let merged = merge(env_policy, own.as_deref(), &store_pairs);
    let mut env_pairs: Vec<(String, String)> = merged.pairs;
    let env_text = match merged.text {
        Some(t) => t,
        // Replace, or no file of the app's own: issei's text alone,
        // comments and all.
        None => {
            let text = render_vars(
                &vars
                    .iter()
                    .filter(|v| !v.value.is_empty())
                    .cloned()
                    .collect::<Vec<_>>(),
            );
            match (&app.port_key, port) {
                (Some(k), Some(p)) if !vars.iter().any(|v| &v.key == k && !v.value.is_empty()) => {
                    format!("{text}{k}={p}\n")
                }
                _ => text,
            }
        }
    };
    // Leading KEY=value tokens are env, like `env`.
    while let Some(first) = argv.first() {
        let Some((k, v)) = first.split_once('=') else {
            break;
        };
        if k.is_empty() || !crate::envfile::is_valid_key(k) {
            break;
        }
        env_pairs.retain(|(key, _)| key != k);
        env_pairs.push((k.to_string(), v.to_string()));
        argv.remove(0);
    }
    // The *launch PATH* setting stands in for ours when set (an issei
    // run by a daemon sees only the system PATH); a node app gets its
    // `node_modules/.bin` dirs in front either way.
    let launch_path = cfg.launch_path_value();
    if app.kind == AppKind::Node {
        let path = launch_path
            .clone()
            .or_else(|| std::env::var("PATH").ok())
            .unwrap_or_default();
        let bins = format!(
            "{}:{}:{path}",
            app_dir.join("node_modules/.bin").display(),
            project.root.join("node_modules/.bin").display()
        );
        env_pairs.retain(|(k, _)| k != "PATH");
        env_pairs.push(("PATH".into(), bins));
    } else if let Some(path) = launch_path.clone()
        && !env_pairs.iter().any(|(k, _)| k == "PATH")
    {
        env_pairs.push(("PATH".into(), path));
    }
    // The venv (any app kind: a hand-written command is as likely to
    // be `python …`), from the app's setting or a look from the
    // command's dir up to the root; applied to every command of the
    // app. An app that runs Python with none gets a warning before the
    // import error would come.
    let mut env_unset = Vec::new();
    let mut errors = Vec::new();
    let venv = match super::venv::resolve(app, &cwd, &project.root) {
        Ok(v) => v,
        Err(e) => {
            errors.push(e);
            None
        }
    };
    match &venv {
        Some(v) => {
            let base = env_pairs
                .iter()
                .find(|(k, _)| k == "PATH")
                .map(|(_, p)| p.clone())
                .or(launch_path)
                .or_else(|| std::env::var("PATH").ok())
                .unwrap_or_default();
            v.apply(&mut env_pairs, &mut env_unset, &base);
        }
        None if errors.is_empty()
            && app.venv != crate::model::VenvSetting::Off
            && (app.kind == AppKind::Python || super::venv::looks_python(&argv)) =>
        {
            warnings.push(super::venv::no_venv(&project.slug, &app.app_id));
        }
        None => {}
    }

    let target_dir = crate::detect::rust::target_dir(&project.root, &app_dir);
    let expand = |s: &str| -> String {
        s.replace("{port}", &port.map(|p| p.to_string()).unwrap_or_default())
            .replace("{env}", env.as_str())
            .replace("{app_dir}", &app_dir.display().to_string())
            .replace("{root}", &project.root.display().to_string())
            .replace("{target_dir}", &target_dir.display().to_string())
    };
    let argv: Vec<String> = argv.iter().map(|t| expand(t)).collect();
    let pre = pre.map(|p| p.iter().map(|t| expand(t)).collect());
    let env_pairs: Vec<(String, String)> = env_pairs
        .into_iter()
        .map(|(k, v)| (k, expand(&v)))
        .collect();
    let debug_program = app.debug_program.as_ref().map(|p| PathBuf::from(expand(p)));

    let ready = match (role, port) {
        (AppRole::Service, Some(p)) => ReadyCheck::Tcp(p),
        (AppRole::Service, None) => ReadyCheck::Tcp(0),
        (AppRole::Task, _) => ReadyCheck::Exit0,
    };
    let _ = cfg;
    Ok(AppLaunch {
        app_id: app.app_id.clone(),
        project_slug: project.slug.clone(),
        root: project.root.clone(),
        kind: app.kind,
        role,
        pre,
        argv,
        cwd,
        env: env_pairs,
        env_unset,
        venv,
        env_target,
        env_text,
        env_policy,
        env_kept: merged.kept,
        port,
        debug_port: None,
        ready,
        debug_kind: app.debug_kind,
        debug_program,
        blank_required,
        warnings,
        errors,
    })
}

/// What [`merge`] makes of an app's own env file and the store's pairs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Merged {
    /// The file to write; `None` = issei's own text (replace, or no
    /// file to merge with).
    pub text: Option<String>,
    /// The pairs the app's process gets: the file's non-blank pairs
    /// with the store's winners over them (store order, so the
    /// placeholders expanded later land on the same values).
    pub pairs: Vec<(String, String)>,
    /// The file's keys kept with their own value.
    pub kept: usize,
}

/// Apply an env policy: `own` is the app's own file (`None` = there is
/// none), `store` the store's non-blank pairs. Under `replace` the
/// store is all there is; under `issei-wins` the file is kept line for
/// line with the store's keys set over it; under `project-wins` the
/// file's non-blank keys stay and the store fills the rest. The file's
/// own lines (comments, blank lines, its other keys) are preserved by
/// [`EnvDoc`](crate::envfile::EnvDoc).
pub fn merge(policy: EnvPolicy, own: Option<&str>, store: &[(String, String)]) -> Merged {
    let own = match policy {
        EnvPolicy::Replace => None,
        _ => own,
    };
    let Some(own) = own else {
        return Merged {
            text: None,
            pairs: store.to_vec(),
            kept: 0,
        };
    };
    let mut doc = crate::envfile::EnvDoc::parse(own);
    let wins = |k: &str| match policy {
        EnvPolicy::ProjectWins => doc.get(k).is_none_or(|v| v.trim().is_empty()),
        _ => true,
    };
    let won: Vec<(String, String)> = store.iter().filter(|(k, _)| wins(k)).cloned().collect();
    let mut pairs: Vec<(String, String)> = doc
        .pairs()
        .into_iter()
        .filter(|(k, v)| !v.is_empty() && !won.iter().any(|(w, _)| w == k))
        .collect();
    let kept = pairs.len();
    pairs.extend(won.iter().cloned());
    for (k, v) in &won {
        doc.upsert(k, v);
    }
    Merged {
        text: Some(doc.render()),
        pairs,
        kept,
    }
}

pub fn program_of(argv: &[String]) -> Option<&str> {
    argv.first().map(String::as_str)
}

/// Whether `program` can be found: an absolute/relative path that
/// exists, or a name on PATH (`path` entries first).
pub fn program_exists(program: &str, cwd: &Path, extra_path: Option<&str>) -> bool {
    if program.contains('/') {
        let p = if Path::new(program).is_absolute() {
            PathBuf::from(program)
        } else {
            cwd.join(program)
        };
        return p.is_file();
    }
    if let Some(extra) = extra_path
        && which::which_in(program, Some(extra), cwd).is_ok()
    {
        return true;
    }
    which::which(program).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{detect, model::EnvVar, onboard};

    fn stored(fixture: &str) -> (tempfile::TempDir, Db, Project) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(dir.path()).unwrap();
        let draft = detect::scan(&detect::fixture(fixture), &Config::default()).unwrap();
        let (p, _) = onboard::onboard(&db, draft).unwrap();
        let p = db.get_project(&p.slug).unwrap().unwrap();
        (dir, db, p)
    }

    #[test]
    fn several_projects_make_one_plan_with_prefixed_ids_and_distinct_debug_ports() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(dir.path()).unwrap();
        let cfg = Config::default();
        let mut projects = Vec::new();
        for f in ["node-single", "node-pnpm-mono"] {
            let draft = detect::scan(&detect::fixture(f), &cfg).unwrap();
            let (p, _) = onboard::onboard(&db, draft).unwrap();
            projects.push(db.get_project(&p.slug).unwrap().unwrap());
        }
        let none: Vec<String> = Vec::new();
        let selection: Vec<(&Project, &[String])> =
            projects.iter().map(|p| (p, &none[..])).collect();
        let plan = build_many(&db, &cfg, &selection, EnvName::Local, Mode::Debug, &|_| {
            true
        })
        .unwrap();
        assert_eq!(plan.project_slug, "node-single+node-pnpm-mono");
        assert!(plan.project_id.is_none());
        let ids: Vec<&str> = plan.apps.iter().map(|a| a.app_id.as_str()).collect();
        assert!(ids.contains(&"node-single/web"), "{ids:?}");
        assert!(ids.iter().all(|i| i.contains('/')), "{ids:?}");
        assert_eq!(plan.projects().len(), 2);
        assert!(plan.apps.iter().all(|a| {
            a.root
                == projects
                    .iter()
                    .find(|p| p.slug == a.project_slug)
                    .unwrap()
                    .root
        }));
        let mut debug: Vec<u16> = plan.apps.iter().filter_map(|a| a.debug_port).collect();
        let n = debug.len();
        debug.sort();
        debug.dedup();
        assert_eq!(debug.len(), n, "debug ports are shared across the projects");
        // One project is the same as before.
        let single = build(
            &db,
            &cfg,
            &projects[0],
            EnvName::Local,
            Mode::Run,
            &[],
            &|_| true,
        )
        .unwrap();
        assert_eq!(single.apps[0].app_id, "web");
        assert_eq!(single.project_id, projects[0].id);
    }

    #[test]
    fn env_policy_merges_the_app_s_own_file_or_replaces_it() {
        let own = "# theirs\nONLY_THEIRS=a\nSHARED=theirs\nBLANK=\n\nPORT=1\n";
        let store = vec![
            ("SHARED".to_string(), "ours".to_string()),
            ("BLANK".to_string(), "filled".to_string()),
            ("ONLY_OURS".to_string(), "b".to_string()),
            ("PORT".to_string(), "8000".to_string()),
        ];
        // Replace never looks at the file.
        let m = merge(EnvPolicy::Replace, Some(own), &store);
        assert_eq!(
            m,
            Merged {
                text: None,
                pairs: store.clone(),
                kept: 0
            }
        );
        // No file of its own: every policy is replace.
        let m = merge(EnvPolicy::IsseiWins, None, &store);
        assert_eq!(
            m,
            Merged {
                text: None,
                pairs: store.clone(),
                kept: 0
            }
        );
        // issei wins: the file's shape stays, ours over it.
        let m = merge(EnvPolicy::IsseiWins, Some(own), &store);
        assert_eq!(
            m.text.as_deref(),
            Some("# theirs\nONLY_THEIRS=a\nSHARED=ours\nBLANK=filled\n\nPORT=8000\nONLY_OURS=b\n")
        );
        assert_eq!(m.kept, 1);
        assert_eq!(
            m.pairs,
            vec![
                ("ONLY_THEIRS".to_string(), "a".to_string()),
                ("SHARED".into(), "ours".into()),
                ("BLANK".into(), "filled".into()),
                ("ONLY_OURS".into(), "b".into()),
                ("PORT".into(), "8000".into()),
            ]
        );
        // project wins: its non-blank keys stay; blank counts as unset.
        let m = merge(EnvPolicy::ProjectWins, Some(own), &store);
        assert_eq!(
            m.text.as_deref(),
            Some("# theirs\nONLY_THEIRS=a\nSHARED=theirs\nBLANK=filled\n\nPORT=1\nONLY_OURS=b\n")
        );
        assert_eq!(m.kept, 3);
        assert_eq!(
            m.pairs,
            vec![
                ("ONLY_THEIRS".to_string(), "a".to_string()),
                ("SHARED".into(), "theirs".into()),
                ("PORT".into(), "1".into()),
                ("BLANK".into(), "filled".into()),
                ("ONLY_OURS".into(), "b".into()),
            ]
        );
    }

    #[test]
    fn the_launch_policy_beats_the_app_s_which_beats_the_setting() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(dir.path()).unwrap();
        let repo = tempfile::tempdir().unwrap();
        std::fs::write(repo.path().join(".env"), "THEIRS=1\nPORT=1\n").unwrap();
        let mut app = crate::model::App::new("svc", ".", crate::model::AppKind::Custom);
        app.port_key = Some("PORT".into());
        app.default_port = Some(8000);
        app.run = vec!["true".into()];
        let mut p = Project {
            id: None,
            slug: "p".into(),
            name: "p".into(),
            root: repo.path().to_path_buf(),
            apps: vec![app],
            added_at: String::new(),
        };
        db.insert_project(&mut p).unwrap();
        let p = db.get_project("p").unwrap().unwrap();
        let mut cfg = Config::default();
        let one = |cfg: &Config, over: Option<EnvPolicy>| {
            let sel: Vec<(&Project, &[String])> = vec![(&p, &[][..])];
            let plan = build_many_with(&db, cfg, &sel, EnvName::Local, Mode::Run, over, &|_| true)
                .unwrap();
            plan.apps.into_iter().next().unwrap()
        };
        // The setting's default: replace.
        let a = one(&cfg, None);
        assert_eq!((a.env_policy, a.env_kept), (EnvPolicy::Replace, 0));
        assert_eq!(a.env_text, "PORT=8000\n");
        assert!(!a.env.iter().any(|(k, _)| k == "THEIRS"));
        // The setting.
        cfg.env_policy = "project-wins".into();
        let a = one(&cfg, None);
        assert_eq!((a.env_policy, a.env_kept), (EnvPolicy::ProjectWins, 2));
        assert_eq!(a.env_text, "THEIRS=1\nPORT=1\n");
        assert!(a.env.iter().any(|(k, v)| k == "PORT" && v == "1"));
        // The app's own over the setting.
        let mut app = p.apps[0].clone();
        app.env_policy = Some(EnvPolicy::IsseiWins);
        db.update_app(&app).unwrap();
        let p = db.get_project("p").unwrap().unwrap();
        let one = |cfg: &Config, over: Option<EnvPolicy>| {
            let sel: Vec<(&Project, &[String])> = vec![(&p, &[][..])];
            let plan = build_many_with(&db, cfg, &sel, EnvName::Local, Mode::Run, over, &|_| true)
                .unwrap();
            plan.apps.into_iter().next().unwrap()
        };
        let a = one(&cfg, None);
        assert_eq!((a.env_policy, a.env_kept), (EnvPolicy::IsseiWins, 1));
        assert_eq!(a.env_text, "THEIRS=1\nPORT=8000\n");
        assert!(a.env.iter().any(|(k, v)| k == "THEIRS" && v == "1"));
        assert!(a.env.iter().any(|(k, v)| k == "PORT" && v == "8000"));
        // The launch's flag over both.
        let a = one(&cfg, Some(EnvPolicy::Replace));
        assert_eq!((a.env_policy, a.env_kept), (EnvPolicy::Replace, 0));
        assert_eq!(a.env_text, "PORT=8000\n");
        assert_eq!(
            std::fs::read_to_string(repo.path().join(".env")).unwrap(),
            "THEIRS=1\nPORT=1\n",
            "planning touches nothing"
        );
    }

    #[test]
    fn run_plan_resolves_port_env_and_placeholders() {
        let (_d, db, p) = stored("py-uv-fastapi");
        let cfg = Config::default();
        let plan = build(&db, &cfg, &p, EnvName::Local, Mode::Run, &[], &|_| true).unwrap();
        assert_eq!(plan.apps.len(), 1);
        let a = &plan.apps[0];
        assert_eq!(a.port, Some(8000));
        assert_eq!(a.ready, ReadyCheck::Tcp(8000));
        assert!(a.argv.contains(&"8000".to_string()), "{:?}", a.argv);
        assert!(a.env.iter().any(|(k, v)| k == "PORT" && v == "8000"));
        assert!(a.env.iter().any(|(k, v)| k == "LOG_LEVEL" && v == "info"));
        assert!(
            !a.env.iter().any(|(k, _)| k == "SECRET_KEY"),
            "blank is not exported"
        );
        assert!(a.env_text.contains("PORT=8000\n"));
        assert!(!a.env_text.contains("SECRET_KEY"));
        assert!(a.blank_required.is_empty());
        assert_eq!(a.cwd, p.root);
        assert_eq!(a.env_target, p.root.join(".env"));
    }

    #[test]
    fn an_app_runs_in_its_venv_or_pre_flight_says_there_is_none() {
        use crate::launch::venv::{How, Source};
        use crate::model::{App, VenvSetting};
        // uv's `.venv` and a pip-style `venv`: VIRTUAL_ENV, its bin
        // first on PATH, PYTHONHOME taken out, for every command.
        for (fixture, venv) in [("py-uv-venv", ".venv"), ("py-pip-venv", "venv")] {
            let (_d, db, p) = stored(fixture);
            let cfg = Config::default();
            let venv_dir = p.root.join(venv);
            for mode in [Mode::Run, Mode::Test, Mode::Debug] {
                let plan = build(&db, &cfg, &p, EnvName::Local, mode, &[], &|_| true).unwrap();
                let a = &plan.apps[0];
                assert_eq!(a.kind, AppKind::Python);
                let v = a
                    .venv
                    .as_ref()
                    .unwrap_or_else(|| panic!("{fixture} {mode}"));
                assert_eq!(v.path, venv_dir);
                assert_eq!(v.source, Source::Found(p.root.clone()));
                assert_eq!(v.how, How::Env);
                let env = |k: &str| {
                    a.env
                        .iter()
                        .find(|(key, _)| key == k)
                        .map(|(_, v)| v.clone())
                };
                assert_eq!(
                    env("VIRTUAL_ENV").as_deref(),
                    Some(venv_dir.display().to_string().as_str())
                );
                let path = env("PATH").unwrap();
                assert!(
                    path.starts_with(&format!("{}:", venv_dir.join("bin").display())),
                    "{fixture} {mode}: {path}"
                );
                assert_eq!(a.env_unset, vec!["PYTHONHOME".to_string()]);
                assert_eq!(a.exec_argv(&a.argv), a.argv, "no shell with pyvenv.cfg");
                assert!(a.warnings.is_empty() && a.errors.is_empty(), "{a:?}");
            }
        }
        // An app in a subfolder, `venv/` one level up at the root; a
        // custom-command app in the same project gets it too.
        let (_d, db, mut p) = stored("py-sub-venv");
        let mut tool = App::new("tool", ".", AppKind::Custom);
        tool.role = crate::model::AppRole::Task;
        tool.run = vec!["python".into(), "-m".into(), "tool".into()];
        db.insert_app(p.id.unwrap(), &mut tool).unwrap();
        let mut other = App::new("other", ".", AppKind::Custom);
        other.role = crate::model::AppRole::Task;
        other.run = vec!["sh".into(), "-c".into(), "true".into()];
        db.insert_app(p.id.unwrap(), &mut other).unwrap();
        p = db.get_project(&p.slug).unwrap().unwrap();
        let plan = build(
            &db,
            &Config::default(),
            &p,
            EnvName::Local,
            Mode::Run,
            &[],
            &|_| true,
        )
        .unwrap();
        for a in &plan.apps {
            let v = a.venv.as_ref().unwrap_or_else(|| panic!("{}", a.app_id));
            assert_eq!(v.path, p.root.join("venv"), "{}", a.app_id);
            assert_eq!(v.source, Source::Found(p.root.clone()), "{}", a.app_id);
        }
        assert_eq!(plan.apps[0].cwd, p.root.join("svc"));
        // No venv: the warning for the app that runs Python only.
        let (_d, db, mut p) = stored("py-uv-fastapi");
        let mut other = App::new("other", ".", AppKind::Custom);
        other.role = crate::model::AppRole::Task;
        other.run = vec!["sh".into(), "-c".into(), "true".into()];
        db.insert_app(p.id.unwrap(), &mut other).unwrap();
        p = db.get_project(&p.slug).unwrap().unwrap();
        let plan = build(
            &db,
            &Config::default(),
            &p,
            EnvName::Local,
            Mode::Run,
            &[],
            &|_| true,
        )
        .unwrap();
        let a = &plan.apps[0];
        assert!(a.venv.is_none() && a.env_unset.is_empty());
        assert!(!a.env.iter().any(|(k, _)| k == "VIRTUAL_ENV"));
        assert_eq!(a.warnings.len(), 1, "{:?}", a.warnings);
        assert!(
            a.warnings[0].starts_with("python app: no venv found")
                && a.warnings[0].contains(&format!("issei app set {} {} --venv", p.slug, a.app_id)),
            "{}",
            a.warnings[0]
        );
        assert!(
            plan.apps[1].warnings.is_empty(),
            "{:?}",
            plan.apps[1].warnings
        );
        // The setting: a path wins over the look, off turns it off, a
        // wrong path is a pre-flight error.
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join("envs/x/bin")).unwrap();
        std::fs::write(t.path().join("envs/x/bin/python"), "").unwrap();
        std::fs::write(t.path().join("envs/x/pyvenv.cfg"), "").unwrap();
        let mut a0 = p.apps[0].clone();
        a0.venv = VenvSetting::Path(t.path().join("envs/x").display().to_string());
        db.update_app(&a0).unwrap();
        let p = db.get_project(&p.slug).unwrap().unwrap();
        assert_eq!(p.apps[0].venv, a0.venv, "stored and read back");
        let plan = build(
            &db,
            &Config::default(),
            &p,
            EnvName::Local,
            Mode::Run,
            &[],
            &|_| true,
        )
        .unwrap();
        let v = plan.apps[0].venv.as_ref().unwrap();
        assert_eq!(
            (v.path.clone(), v.source.clone()),
            (t.path().join("envs/x"), Source::Set)
        );
        let mut a0 = p.apps[0].clone();
        a0.venv = VenvSetting::Off;
        db.update_app(&a0).unwrap();
        let p = db.get_project(&p.slug).unwrap().unwrap();
        let plan = build(
            &db,
            &Config::default(),
            &p,
            EnvName::Local,
            Mode::Run,
            &[],
            &|_| true,
        )
        .unwrap();
        assert!(plan.apps[0].venv.is_none() && plan.apps[0].warnings.is_empty());
        let mut a0 = p.apps[0].clone();
        a0.venv = VenvSetting::Path("nowhere".into());
        db.update_app(&a0).unwrap();
        let p = db.get_project(&p.slug).unwrap().unwrap();
        let plan = build(
            &db,
            &Config::default(),
            &p,
            EnvName::Local,
            Mode::Run,
            &[],
            &|_| true,
        )
        .unwrap();
        assert!(plan.apps[0].venv.is_none());
        assert_eq!(plan.apps[0].errors.len(), 1, "{:?}", plan.apps[0].errors);
        assert!(plan.apps[0].errors[0].contains("is not a venv"));
    }

    #[test]
    fn default_port_fills_a_blank_port_and_required_blanks_are_listed() {
        let (_d, db, p) = stored("node-single");
        let web = &p.apps[0];
        let id = web.id.unwrap();
        db.env_set_value(id, EnvName::Dev, "PORT", "").unwrap();
        let mut app = web.clone();
        app.required_keys.push("API_KEY".into());
        db.update_app(&app).unwrap();
        let p = db.get_project(&p.slug).unwrap().unwrap();
        let plan = build(
            &db,
            &Config::default(),
            &p,
            EnvName::Dev,
            Mode::Run,
            &[],
            &|_| true,
        )
        .unwrap();
        let a = &plan.apps[0];
        assert_eq!(a.port, Some(3000), "default_port");
        assert!(a.env.iter().any(|(k, v)| k == "PORT" && v == "3000"));
        assert!(a.env_text.ends_with("PORT=3000\n"), "{}", a.env_text);
        assert_eq!(a.blank_required, vec!["API_KEY"]);
        assert!(
            a.env
                .iter()
                .any(|(k, v)| k == "PATH" && v.contains("node_modules/.bin"))
        );
    }

    #[test]
    fn test_mode_forces_task_and_debug_mode_allocates_ports() {
        let (_d, db, p) = stored("node-pnpm-mono");
        let cfg = Config::default();
        let plan = build(&db, &cfg, &p, EnvName::Local, Mode::Test, &[], &|_| true).unwrap();
        assert!(
            plan.apps
                .iter()
                .all(|a| a.role == AppRole::Task && a.ready == ReadyCheck::Exit0)
        );
        let api = plan.apps.iter().find(|a| a.app_id == "api").unwrap();
        assert_eq!(api.argv, vec!["pnpm", "test"]);

        let busy = |p: u16| p != 9229;
        let plan = build(&db, &cfg, &p, EnvName::Local, Mode::Debug, &[], &busy).unwrap();
        let api = plan.apps.iter().find(|a| a.app_id == "api").unwrap();
        assert_eq!(api.debug_port, Some(9230), "9229 busy");
        assert!(api.argv.iter().any(|t| t == "--inspect=127.0.0.1:9230"));
        let web = plan.apps.iter().find(|a| a.app_id == "web").unwrap();
        assert_eq!(web.debug_port, Some(9231));
        assert_eq!(web.argv, vec!["pnpm", "run", "dev"]);
        assert!(
            web.env
                .iter()
                .any(|(k, v)| k == "NODE_OPTIONS" && v == "--inspect=127.0.0.1:9231")
        );
        assert!(!web.warnings.is_empty());
    }

    #[test]
    fn rust_debug_has_pre_and_target_dir() {
        let (_d, db, p) = stored("rust-ws");
        let plan = build(
            &db,
            &Config::default(),
            &p,
            EnvName::Local,
            Mode::Debug,
            &["gateway".into()],
            &|_| true,
        )
        .unwrap();
        let g = &plan.apps[0];
        assert_eq!(g.pre.as_deref().unwrap()[..2], ["cargo", "build"]);
        assert!(g.argv[0].ends_with("/debug/gateway"), "{:?}", g.argv);
        assert!(g.argv[0].starts_with('/'));
        assert_eq!(
            g.debug_program.as_ref().unwrap().display().to_string(),
            g.argv[0]
        );
        assert_eq!(g.debug_port, None);
        assert_eq!(g.port, Some(8080));
    }

    #[test]
    fn selection_errors_and_env_token_prefix() {
        let (_d, db, p) = stored("node-single");
        assert!(
            build(
                &db,
                &Config::default(),
                &p,
                EnvName::Local,
                Mode::Run,
                &["nope".into()],
                &|_| true
            )
            .is_err()
        );
        let mut app = p.apps[0].clone();
        app.run = vec!["FOO=bar".into(), "node".into(), "x.js".into()];
        db.update_app(&app).unwrap();
        db.env_upsert(
            app.id.unwrap(),
            EnvName::Local,
            &EnvVar::new("FOO", "from-env"),
        )
        .unwrap();
        let p = db.get_project(&p.slug).unwrap().unwrap();
        let plan = build(
            &db,
            &Config::default(),
            &p,
            EnvName::Local,
            Mode::Run,
            &[],
            &|_| true,
        )
        .unwrap();
        let a = &plan.apps[0];
        assert_eq!(a.argv, vec!["node", "x.js"]);
        assert_eq!(a.env.iter().filter(|(k, _)| k == "FOO").count(), 1);
        assert!(
            a.env.iter().any(|(k, v)| k == "FOO" && v == "bar"),
            "argv token wins"
        );
    }
}
