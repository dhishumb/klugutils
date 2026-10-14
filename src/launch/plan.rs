//! From stored apps to concrete commands.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use crate::{
    config::Config,
    db::Db,
    envfile::render_vars,
    model::{App, AppKind, AppRole, DebugKind, EnvName, Mode, Project},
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
    pub app_id: String,
    pub kind: AppKind,
    pub role: AppRole,
    /// Must exit 0 before `argv` is started (e.g. `cargo build`).
    pub pre: Option<Vec<String>>,
    pub argv: Vec<String>,
    pub cwd: PathBuf,
    /// Overlaid on the parent environment.
    pub env: Vec<(String, String)>,
    /// Absolute path of the `.env` written for this app.
    pub env_target: PathBuf,
    pub env_text: String,
    pub port: Option<u16>,
    pub debug_port: Option<u16>,
    pub ready: ReadyCheck,
    pub debug_kind: DebugKind,
    pub debug_program: Option<PathBuf>,
    /// Keys the app marks required that are blank in this env.
    pub blank_required: Vec<String>,
    /// Things pre-flight should surface as warnings.
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchPlan {
    pub project_slug: String,
    pub project_id: Option<i64>,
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
}

/// Build the plan for `app_ids` (every enabled app when empty).
/// `is_free` decides debug-port allocation; pass [`ports::is_free`]
/// outside tests.
pub fn build(
    db: &Db,
    cfg: &Config,
    project: &Project,
    env: EnvName,
    mode: Mode,
    app_ids: &[String],
    is_free: &dyn Fn(u16) -> bool,
) -> anyhow::Result<LaunchPlan> {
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
        anyhow::bail!("no apps selected");
    }
    for id in app_ids {
        if !project.apps.iter().any(|a| a.app_id == *id) {
            anyhow::bail!("no app `{id}` in {}", project.slug);
        }
    }

    let mut plan = LaunchPlan {
        project_slug: project.slug.clone(),
        project_id: project.id,
        root: project.root.clone(),
        env,
        mode,
        apps: Vec::new(),
    };

    // Service ports first, so debug ports avoid them.
    let mut taken: HashSet<u16> = HashSet::new();
    let mut launches = Vec::new();
    for app in &selected {
        let l = build_app(db, cfg, project, app, env, mode)?;
        if let Some(p) = l.port {
            taken.insert(p);
        }
        launches.push(l);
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
    let mut env_pairs: Vec<(String, String)> = vars
        .iter()
        .filter(|v| !v.value.is_empty())
        .map(|v| (v.key.clone(), v.value.clone()))
        .collect();
    if let (Some(k), Some(p)) = (&app.port_key, port)
        && !env_pairs.iter().any(|(key, _)| key == k)
    {
        env_pairs.push((k.clone(), p.to_string()));
    }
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
    if app.kind == AppKind::Node {
        let path = std::env::var("PATH").unwrap_or_default();
        let bins = format!(
            "{}:{}:{path}",
            app_dir.join("node_modules/.bin").display(),
            project.root.join("node_modules/.bin").display()
        );
        env_pairs.retain(|(k, _)| k != "PATH");
        env_pairs.push(("PATH".into(), bins));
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

    let env_text = render_vars(
        &vars
            .iter()
            .filter(|v| !v.value.is_empty())
            .cloned()
            .collect::<Vec<_>>(),
    );
    let env_text = match (&app.port_key, port) {
        (Some(k), Some(p)) if !vars.iter().any(|v| &v.key == k && !v.value.is_empty()) => {
            format!("{env_text}{k}={p}\n")
        }
        _ => env_text,
    };

    let ready = match (role, port) {
        (AppRole::Service, Some(p)) => ReadyCheck::Tcp(p),
        (AppRole::Service, None) => ReadyCheck::Tcp(0),
        (AppRole::Task, _) => ReadyCheck::Exit0,
    };
    let _ = cfg;
    Ok(AppLaunch {
        app_id: app.app_id.clone(),
        kind: app.kind,
        role,
        pre,
        argv,
        cwd,
        env: env_pairs,
        env_target,
        env_text,
        port,
        debug_port: None,
        ready,
        debug_kind: app.debug_kind,
        debug_program,
        blank_required,
        warnings,
    })
}

/// The program an argv runs, for `which`.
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
