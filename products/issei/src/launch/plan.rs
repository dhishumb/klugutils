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

use super::{debugcmd, ports};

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
    /// The user's login shell's environment where it differs from
    /// issei's own ([`super::shellenv`]): applied first, `env` over it.
    /// Never written anywhere (it holds the user's secrets).
    pub base: super::shellenv::Layer,
    /// Overlaid on the parent environment (and on `base`).
    pub env: Vec<(String, String)>,
    /// Where each key of `env` came from, in words (`imported: gitops`,
    /// `command`, `issei: venv`): what `issei env diff` says.
    pub origins: std::collections::BTreeMap<String, String>,
    /// Taken out of the parent environment first (a Python app in a
    /// venv runs without `PYTHONHOME`, as `bin/activate` does).
    pub env_unset: Vec<String>,
    /// The Python venv the commands run in, when one was found or set
    /// (`argv` and `pre` are spawned through [`AppLaunch::exec_argv`]).
    pub venv: Option<super::venv::Venv>,
    /// Absolute path of the `.env` written for this app.
    pub env_target: PathBuf,
    /// Where the values came from when the project takes its env from
    /// the store (onboarded with gitops): `local = dit with SVC_HOST,
    /// SVC_PORT local + 2 secrets`. `None` = the app's own env values.
    pub env_source: Option<String>,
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
    /// Things pre-flight should surface as warnings (Issei's own
    /// business: never about the app's values, which go to the app as
    /// stored; 6.1.0).
    pub warnings: Vec<String>,
    /// Things pre-flight should surface as errors (a venv setting that
    /// names no venv).
    pub errors: Vec<String>,
    /// Things pre-flight should say without asking for a look (debugpy
    /// fetched by uv for the run).
    pub notes: Vec<String>,
    /// How this app runs: the plan's mode, or debug for an app named
    /// by `--debug-apps`.
    pub mode: Mode,
    /// A debugged app waits for its debugger before its first line
    /// (`--debug-wait`): its port may open long after the ready
    /// timeout, which then does not fail the launch.
    pub debug_wait: bool,
    /// The keys of its env that are secret (marked so in the store, or
    /// named like one): their values are masked wherever the app's own
    /// output is shown back (a failure's tail).
    pub secret_keys: Vec<String>,
    /// In debug mode, the file the program starts in (absolute), when
    /// its command names one that is there: `debug_ready`'s `entry`, what
    /// Kludge opens first (6.0.0).
    pub entry: Option<PathBuf>,
    /// In debug mode under debugpy, the Rust extension the program
    /// loads (7.4.0, [`super::native`], under the app's *native debug*
    /// setting): its `debug_ready` names it with the Python pid, and
    /// launch.json gets an lldb entry for that pid. `None` otherwise.
    pub native: Option<super::native::Native>,
}

impl AppLaunch {
    /// The values of its secret keys in this launch's env (none blank):
    /// what [`super::state::mask_secrets`] hides.
    pub fn secret_values(&self) -> Vec<String> {
        self.env
            .iter()
            .chain(self.base.set.iter())
            .filter(|(k, v)| {
                !v.is_empty()
                    && (self.secret_keys.contains(k) || crate::envfile::is_secret_pair(k, v))
            })
            .map(|(_, v)| v.clone())
            .collect()
    }

    /// The debug adapter that attaches to this app in this run: its
    /// debug kind when it runs in debug mode, else none.
    pub fn adapter(&self) -> Option<DebugKind> {
        (self.mode == Mode::Debug && self.debug_kind != DebugKind::None).then_some(self.debug_kind)
    }

    /// What to spawn for one of the app's commands: the argv itself, or
    /// wrapped in the venv's `bin/activate` (see [`super::venv`]).
    pub fn exec_argv(&self, argv: &[String]) -> Vec<String> {
        match &self.venv {
            Some(v) => v.wrap(argv),
            None => argv.to_vec(),
        }
    }

    /// The PATH the app's commands are looked up on: its env's, else the
    /// login shell's, else issei's own.
    pub fn path(&self) -> Option<String> {
        self.env
            .iter()
            .find(|(k, _)| k == "PATH")
            .map(|(_, v)| v.clone())
            .or_else(|| self.base.path().map(str::to_string))
            .or_else(|| std::env::var("PATH").ok())
    }

    /// What [`super::child::spawn`] is given: the pairs to set over
    /// issei's own (`base`'s, then `env`'s, which win) and the keys to
    /// take out first (`base`'s and the app's own `env_unset`, which
    /// also keeps a `base` value of that key out).
    pub fn spawn_env(&self) -> (Vec<(String, String)>, Vec<String>) {
        let set = self
            .base
            .set
            .iter()
            .filter(|(k, _)| !self.env_unset.contains(k))
            .chain(self.env.iter())
            .cloned()
            .collect();
        let mut unset = self.base.unset.clone();
        unset.extend(self.env_unset.iter().cloned());
        (set, unset)
    }

    /// The environment the app's process gets, given issei's own
    /// (`ours`): `base` then `env` over it, the unset keys out. What
    /// `issei env diff` compares; [`super::child::spawn`] does the same.
    pub fn process_env(
        &self,
        ours: impl Iterator<Item = (String, String)>,
    ) -> std::collections::BTreeMap<String, String> {
        let mut m: std::collections::BTreeMap<String, String> = ours.collect();
        for k in &self.base.unset {
            m.remove(k);
        }
        for (k, v) in &self.base.set {
            m.insert(k.clone(), v.clone());
        }
        for k in &self.env_unset {
            m.remove(k);
        }
        for (k, v) in &self.env {
            m.insert(k.clone(), v.clone());
        }
        m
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
    /// The launch's mode; an app's own is [`AppLaunch::mode`] (a run
    /// with `--debug-apps` is `run` with some apps in debug).
    pub mode: Mode,
    pub apps: Vec<AppLaunch>,
    /// Start the apps one at a time in plan order, each once the one
    /// before it is up (a service) or done (a task): a run profile.
    pub ordered: bool,
    /// The store env the launch uses, by its real name (`--db-env`, or
    /// a gitops project's `xq1` chosen as `--env`), when not one of
    /// the four; [`LaunchPlan::env_label`] is what labels show.
    pub db_env: Option<String>,
}

impl LaunchPlan {
    /// Apps that must open a port.
    pub fn services(&self) -> impl Iterator<Item = &AppLaunch> {
        self.apps.iter().filter(|a| a.role == AppRole::Service)
    }

    /// The env as a launch shows it: the launch's env, or for an app
    /// whose project takes its env from the store, that environment
    /// marked so (`local (store)`); several joined with ` + `.
    pub fn env_label(&self) -> String {
        let mut names: Vec<String> = Vec::new();
        for a in &self.apps {
            let n = match &a.env_source {
                Some(s) => format!("{} (store)", s.split_whitespace().next().unwrap_or("")),
                None => self.env.to_string(),
            };
            if !names.contains(&n) {
                names.push(n);
            }
        }
        if names.is_empty() {
            self.env.to_string()
        } else {
            names.join(" + ")
        }
    }

    /// The env's name for the attach entries (`issei: api (xq1)`): the
    /// store env by its real name, else the launch's env.
    pub fn env_name(&self) -> String {
        self.db_env.clone().unwrap_or_else(|| self.env.to_string())
    }

    /// Whether any app runs in debug mode.
    pub fn debugs(&self) -> bool {
        self.apps.iter().any(|a| a.mode == Mode::Debug)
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
    let opts = Opts {
        policy,
        ..Opts::default()
    };
    build_many_opts(db, cfg, selection, env, mode, &opts, is_free)
}

/// What a launch asks for beyond its apps, env and mode.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Opts {
    /// `--env-policy`: over the apps' own and the setting.
    pub policy: Option<EnvPolicy>,
    /// `--debug-apps`: these apps (ids as the plan names them) run in
    /// debug mode, the rest in the launch's mode.
    pub debug_apps: Vec<String>,
    /// `--debug-wait`: a debugged app waits for its debugger before its
    /// first line.
    pub debug_wait: bool,
    /// A run profile's apps, `(slug, app)`, in the order they start:
    /// the plan keeps it (projects interleaved as given) and starts
    /// them one after another ([`LaunchPlan::ordered`]).
    pub order: Option<Vec<(String, String)>>,
    /// `--db-env`: the store environment (`dit`, `pac`, `local`, …) an
    /// onboarded project's apps take their env from, over the one the
    /// launch's env maps to.
    pub db_env: Option<String>,
    /// The base environment under every app's own values: the login
    /// shell's ([`super::shellenv::base`]); default = issei's own.
    pub base: super::shellenv::Base,
}

/// [`build_many`] with every launch option.
pub fn build_many_opts(
    db: &Db,
    cfg: &Config,
    selection: &[(&Project, &[String])],
    env: EnvName,
    mode: Mode,
    opts: &Opts,
    is_free: &dyn Fn(u16) -> bool,
) -> anyhow::Result<LaunchPlan> {
    if selection.is_empty() {
        anyhow::bail!("no apps selected");
    }
    let multi = selection.len() > 1;
    let mut launches = Vec::new();
    for (project, app_ids) in selection {
        for id in app_ids.iter() {
            if !project.apps.iter().any(|a| a.app_id == *id) {
                anyhow::bail!("no app `{id}` in {}", project.slug);
            }
        }
        // Named apps in the order named; else every enabled one.
        let selected: Vec<&App> = if app_ids.is_empty() {
            project.apps.iter().filter(|a| a.enabled).collect()
        } else {
            let mut seen = HashSet::new();
            app_ids
                .iter()
                .filter(|id| seen.insert(id.as_str()))
                .filter_map(|id| project.apps.iter().find(|a| &a.app_id == id))
                .collect()
        };
        if selected.is_empty() {
            anyhow::bail!("no apps selected in {}", project.slug);
        }
        for app in &selected {
            let id = if multi {
                format!("{}/{}", project.slug, app.app_id)
            } else {
                app.app_id.clone()
            };
            let app_mode = if opts.debug_apps.contains(&id) {
                Mode::Debug
            } else {
                mode
            };
            let mut l = build_app(db, cfg, project, app, env, app_mode, opts)?;
            l.app_id = id;
            launches.push(l);
        }
    }
    if let Some(name) = &opts.db_env
        && !launches.iter().any(|l| l.env_source.is_some())
    {
        anyhow::bail!(
            "--db-env {name}: no project in this launch takes its env from the store (issei onboard <path> --gitops <folder>)"
        );
    }
    if let Some(order) = &opts.order {
        let pos = |l: &AppLaunch| {
            let bare = l
                .app_id
                .strip_prefix(&format!("{}/", l.project_slug))
                .unwrap_or(&l.app_id);
            order
                .iter()
                .position(|(s, a)| *s == l.project_slug && a == bare)
                .unwrap_or(usize::MAX)
        };
        // Stable: apps the order does not name keep their place after it.
        launches.sort_by_key(|l| pos(l));
    }
    // Where the base environment came from: said once per launch.
    if let (Some(n), Some(l)) = (&opts.base.note, launches.first_mut()) {
        l.notes.insert(0, n.clone());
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
        ordered: opts.order.is_some(),
        db_env: opts.db_env.clone(),
    };

    // Service ports first, so debug ports avoid them.
    let mut taken: HashSet<u16> = HashSet::new();
    for l in &launches {
        if let Some(p) = l.port {
            taken.insert(p);
        }
    }
    for l in &mut launches {
        if l.mode != Mode::Debug {
            continue;
        }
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
    opts: &Opts,
) -> anyhow::Result<AppLaunch> {
    let policy = opts.policy;
    let id = app
        .id
        .ok_or_else(|| anyhow::anyhow!("app {} is not stored", app.app_id))?;
    // An onboarded project with gitops envs: the store's environment
    // (gitops values, secrets, `local` derived from dev); else the app's
    // own env values, as always.
    // 6.1.0, the owner's rule: "it should not police the app startup it
    // should just copy over what it finds in env. the app will give the
    // error." The values go to the app as stored: a blank one is unset
    // (as it always was), a secret with no value is not in the env, a
    // path is passed as it is. Nothing here reads which keys the app
    // marks required, and nothing about the values is a finding.
    let (vars, env_source, meta) =
        match crate::projenv::for_launch(db, cfg, project, app, env, opts.db_env.as_deref())? {
            Some(r) => (r.vars, Some(r.label), r.meta),
            None => (db.env_list(id, env)?, None, Default::default()),
        };
    let layer = &opts.base.layer;
    // The PATH the app would have without a value of its own: the login
    // shell's, else issei's own.
    let own_path = layer
        .path()
        .map(str::to_string)
        .or_else(|| std::env::var("PATH").ok());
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

    let mut warnings = Vec::new();
    let mut errors = Vec::new();
    let mut notes = Vec::new();
    let role = if mode == Mode::Test {
        AppRole::Task
    } else {
        app.role
    };
    // The adapter: the app's debug kind, else what its debug command
    // speaks; a debug command derived from a Python run command is
    // debugpy's.
    let mut debug_kind = app.debug_kind;
    let (pre, mut argv) = match mode {
        Mode::Run => (None, app.run.clone()),
        Mode::Test => (None, app.test.clone()),
        Mode::Debug => {
            let pre = (!app.debug_pre.is_empty()).then(|| app.debug_pre.clone());
            if app.debug.is_empty() {
                match debugcmd::derive_debugpy(&app.run) {
                    Some(d) => {
                        debug_kind = DebugKind::Debugpy;
                        (pre, d)
                    }
                    // Never a debug run without the debugger.
                    None => {
                        errors.push(format!(
                            "no debug command for {}; set one: issei app set {} {} --debug '<cmd>'",
                            app.app_id, project.slug, app.app_id
                        ));
                        (pre, app.run.clone())
                    }
                }
            } else {
                if debug_kind == DebugKind::None {
                    debug_kind = debugcmd::infer_kind(&app.debug);
                }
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
    let mut env_policy = policy
        .or(app.env_policy)
        .unwrap_or_else(|| cfg.env_policy_value());
    // The store's env stands in for the project's .env: never merged.
    if env_source.is_some() && env_policy != EnvPolicy::Replace {
        notes.push(format!(
            "env policy {env_policy} not applied: the env comes from the store, the app's own .env is not read"
        ));
        env_policy = EnvPolicy::Replace;
    }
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
    let mut from_command: Vec<String> = Vec::new();
    while let Some(first) = argv.first() {
        let Some((k, v)) = first.split_once('=') else {
            break;
        };
        if k.is_empty() || !crate::envfile::is_valid_key(k) {
            break;
        }
        env_pairs.retain(|(key, _)| key != k);
        env_pairs.push((k.to_string(), v.to_string()));
        from_command.push(k.to_string());
        argv.remove(0);
    }
    // The *launch PATH* setting stands in for ours when set (an issei
    // run by a daemon sees only the system PATH); a node app gets its
    // `node_modules/.bin` dirs in front either way.
    let launch_path = cfg.launch_path_value();
    if app.kind == AppKind::Node {
        let path = launch_path
            .clone()
            .or_else(|| own_path.clone())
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
    // `uv run` never syncs: every command of the app, pre-steps too.
    // Before the venv check below, which reads the command as it runs.
    debugcmd::no_sync(&mut argv);
    let pre = pre.map(|mut p| {
        debugcmd::no_sync(&mut p);
        p
    });
    let (venv, venv_failed) = match super::venv::resolve(app, &cwd, &project.root) {
        Ok(v) => (v, false),
        Err(e) => {
            errors.push(e);
            (None, true)
        }
    };
    match &venv {
        Some(v) => {
            let base = env_pairs
                .iter()
                .find(|(k, _)| k == "PATH")
                .map(|(_, p)| p.clone())
                .or(launch_path.clone())
                .or_else(|| own_path.clone())
                .unwrap_or_default();
            v.apply(&mut env_pairs, &mut env_unset, &base);
        }
        // A `uv run` that syncs makes and uses the project's venv
        // itself: the old warning, the app starts. One with `--no-sync`
        // (and Issei gives every `uv run` that, above) makes an empty
        // venv and dies on its first import: the error below.
        None if !venv_failed
            && app.venv != crate::model::VenvSetting::Off
            && (app.kind == AppKind::Python || super::venv::looks_python(&argv))
            && debugcmd::uv_syncs(&argv) =>
        {
            warnings.push(super::venv::no_venv(&project.slug, &app.app_id));
        }
        // Anything else would run whatever `python` is on PATH and die
        // on its first import: a pre-flight error, nothing starts
        // (`venv = off` never gets here).
        None if !venv_failed
            && app.venv != crate::model::VenvSetting::Off
            && (app.kind == AppKind::Python || super::venv::looks_python(&argv)) =>
        {
            errors.push(super::venv::no_venv_error(
                &project.slug,
                &app.app_id,
                &cwd,
                &project.root,
                &super::venv::sync_dir(&cwd, &project.root),
            ));
        }
        None => {}
    }

    // debugpy: frozen modules off; the venv's own debugpy when it has
    // one (no uv overlay, no index); else uv fetches it for the run.
    if mode == Mode::Debug && debugcmd::runs_debugpy(&argv) {
        debugcmd::frozen_off(&mut argv);
        let has = venv
            .as_ref()
            .is_some_and(|v| super::venv::has_package(&v.path, "debugpy"));
        if has {
            debugcmd::drop_uv_prefix(&mut argv);
        } else {
            // A `uv run` can fetch debugpy for the run: derived or not
            // (6.0.0: a stored `uv run` debug command too).
            if debugcmd::is_uv_run(&argv) && !debugcmd::uv_with_debugpy(&argv) {
                let at = if argv.get(2).is_some_and(|t| t == "--no-sync") {
                    3
                } else {
                    2
                };
                argv.splice(at..at, ["--with".to_string(), "debugpy".to_string()]);
            }
            let where_ = match &venv {
                Some(v) => format!("the venv {}", v.path.display()),
                None => "the app's venv (none found)".into(),
            };
            if debugcmd::uv_with_debugpy(&argv) {
                notes.push(format!(
                    "debugpy is not in {where_}: uv fetches it for the run (needs index access); to have it there: uv add --dev debugpy"
                ));
            } else if venv.is_some() {
                // 6.0.0: certain to fail, so refused before anything
                // starts (it was a warning).
                errors.push(format!(
                    "{}/{}: debugpy is not in {where_} and this command cannot fetch it, so `python -m debugpy` would fail at once; uv add --dev debugpy (or pip install debugpy into that venv), then debug again",
                    project.slug, app.app_id
                ));
            }
        }
    }
    // `--debug-wait`: debugpy waits for the client, node breaks on the
    // first line; lldb attaches by pid, so nothing waits.
    let debug_wait = opts.debug_wait && mode == Mode::Debug;
    if debug_wait {
        match debug_kind {
            DebugKind::Debugpy => debugcmd::wait_for_client(&mut argv),
            DebugKind::Node => {
                for t in &mut argv {
                    *t = debugcmd::inspect_brk(t);
                }
                for (k, v) in &mut env_pairs {
                    if k == "NODE_OPTIONS" {
                        *v = debugcmd::inspect_brk(v);
                    }
                }
            }
            DebugKind::Lldb => warnings.push(
                "--debug-wait: lldb attaches by pid after the start, so the app does not wait"
                    .into(),
            ),
            DebugKind::None => {}
        }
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
    // The file a debugger's editor opens first (`debug_ready`'s
    // `entry`), when the command names one that is there.
    let entry = (mode == Mode::Debug)
        .then(|| {
            debug_program
                .clone()
                .filter(|p| p.is_file())
                .or_else(|| crate::runnables::entry_file(&cwd, &argv))
        })
        .flatten();

    // A debugpy app that loads a Rust extension (or whose setting is
    // `on`): read once here, from the files only.
    let native = (mode == Mode::Debug && debug_kind == DebugKind::Debugpy)
        .then(|| {
            super::native::with_setting(
                app.native_debug,
                venv.as_ref().map(|v| v.path.as_path()),
                &app_dir,
                &project.root,
            )
        })
        .flatten();

    let ready = match (role, port) {
        (AppRole::Service, Some(p)) => ReadyCheck::Tcp(p),
        (AppRole::Service, None) => ReadyCheck::Tcp(0),
        (AppRole::Task, _) => ReadyCheck::Exit0,
    };
    let _ = cfg;
    // Where each value came from, for `issei env diff`.
    let origins = env_pairs
        .iter()
        .map(|(k, _)| {
            let from_vars = vars.iter().any(|v| &v.key == k && !v.value.is_empty());
            let why = if from_command.contains(k) {
                "command".to_string()
            } else if (k == "PATH" || k == "VIRTUAL_ENV") && venv.is_some() {
                "issei: venv".to_string()
            } else if k == "PATH" && app.kind == AppKind::Node {
                "issei: node_modules/.bin".to_string()
            } else if k == "PATH" && launch_path.is_some() && !from_vars {
                "issei: launch PATH setting".to_string()
            } else if from_vars {
                match meta.get(k) {
                    Some(m) => format!("imported: {}", m.origin.label()),
                    None if env_source.is_some() => "imported".to_string(),
                    None => "imported: issei env".to_string(),
                }
            } else if store_pairs.iter().any(|(s, _)| s == k) {
                "issei: port".to_string()
            } else {
                "app's env file".to_string()
            };
            (k.clone(), why)
        })
        .collect();
    let secret_keys: Vec<String> = vars
        .iter()
        .filter(|v| v.secret || crate::envfile::is_secret_pair(&v.key, &v.value))
        .map(|v| v.key.clone())
        .collect();
    Ok(AppLaunch {
        app_id: app.app_id.clone(),
        project_slug: project.slug.clone(),
        root: project.root.clone(),
        kind: app.kind,
        role,
        pre,
        argv,
        cwd,
        base: layer.clone(),
        env: env_pairs,
        origins,
        env_unset,
        venv,
        env_target,
        env_source,
        env_text,
        env_policy,
        env_kept: merged.kept,
        port,
        debug_port: None,
        ready,
        debug_kind,
        debug_program,
        warnings,
        errors,
        notes,
        mode,
        debug_wait: debug_wait && matches!(debug_kind, DebugKind::Debugpy | DebugKind::Node),
        secret_keys,
        entry,
        native,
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
        // No venv: the error for the app that runs Python only. Its
        // `uv run` goes `--no-sync` (it would make an empty venv), so
        // it is refused like `python …`.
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
        assert_eq!(&a.argv[..3], ["uv", "run", "--no-sync"]);
        assert!(a.warnings.is_empty(), "{:?}", a.warnings);
        assert_eq!(a.errors.len(), 1, "{:?}", a.errors);
        assert!(
            a.errors[0].starts_with("python app: no venv found for")
                && a.errors[0].contains("run `uv sync` in")
                && a.errors[0].contains(&format!("issei app set {} {} --venv", p.slug, a.app_id)),
            "{}",
            a.errors[0]
        );
        assert!(
            plan.apps[1].warnings.is_empty() && plan.apps[1].errors.is_empty(),
            "{:?}",
            plan.apps[1]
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
        // 6.1.0: a required key left blank is unset, as any blank value,
        // and nothing at launch is said about it: the app starts.
        assert!(!a.env.iter().any(|(k, _)| k == "API_KEY"), "{:?}", a.env);
        let found = super::super::preflight::check(&plan, &|_| true);
        assert!(
            !found.iter().any(|f| f.text.contains("API_KEY")),
            "{found:?}"
        );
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

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    fn opts_build(db: &Db, p: &Project, mode: Mode, opts: &Opts) -> LaunchPlan {
        let sel: Vec<(&Project, &[String])> = vec![(p, &[][..])];
        build_many_opts(
            db,
            &Config::default(),
            &sel,
            EnvName::Local,
            mode,
            opts,
            &|_| true,
        )
        .unwrap()
    }

    #[test]
    fn uv_never_syncs_and_debugpy_runs_with_frozen_modules_off() {
        // No venv: uv fetches debugpy for the run, and pre-flight says so.
        let (_d, db, p) = stored("py-uv-fastapi");
        let run = opts_build(&db, &p, Mode::Run, &Opts::default());
        assert_eq!(
            run.apps[0].argv[..4],
            s(&["uv", "run", "--no-sync", "uvicorn"])
        );
        assert!(run.apps[0].notes.is_empty());
        let stored_run = &p.apps[0].run;
        assert_eq!(
            &stored_run[..3],
            &s(&["uv", "run", "uvicorn"]),
            "the store is untouched"
        );
        let dbg = opts_build(&db, &p, Mode::Debug, &Opts::default());
        let a = &dbg.apps[0];
        assert_eq!(
            a.argv[..10],
            s(&[
                "uv",
                "run",
                "--no-sync",
                "--with",
                "debugpy",
                "python",
                "-Xfrozen_modules=off",
                "-m",
                "debugpy",
                "--listen"
            ])
        );
        assert_eq!(a.argv[10], "127.0.0.1:5678");
        assert_eq!(
            (a.mode, a.adapter()),
            (Mode::Debug, Some(DebugKind::Debugpy))
        );
        assert_eq!(a.notes.len(), 1, "{:?}", a.notes);
        assert!(
            a.notes[0].contains("uv fetches it for the run (needs index access)")
                && a.notes[0].contains("uv add --dev debugpy"),
            "{}",
            a.notes[0]
        );
        // The venv has debugpy: no uv, no index; its own python.
        let (_d, db, p) = stored("py-uv-debugpy");
        let a = opts_build(&db, &p, Mode::Debug, &Opts::default())
            .apps
            .remove(0);
        assert!(a.venv.is_some());
        assert_eq!(
            a.argv[..6],
            s(&[
                "python",
                "-Xfrozen_modules=off",
                "-m",
                "debugpy",
                "--listen",
                "127.0.0.1:5678"
            ])
        );
        assert_eq!(a.argv[6..8], s(&["-m", "uvicorn"]));
        assert!(a.notes.is_empty() && a.warnings.is_empty(), "{a:?}");
        // `--debug-wait`: debugpy waits for the client.
        let a = opts_build(
            &db,
            &p,
            Mode::Debug,
            &Opts {
                debug_wait: true,
                ..Opts::default()
            },
        )
        .apps
        .remove(0);
        assert_eq!(a.argv[5..7], s(&["127.0.0.1:5678", "--wait-for-client"]));
        assert!(a.debug_wait);
        // A run is never asked to wait.
        let a = opts_build(
            &db,
            &p,
            Mode::Run,
            &Opts {
                debug_wait: true,
                ..Opts::default()
            },
        )
        .apps
        .remove(0);
        assert!(!a.debug_wait && !a.argv.contains(&"--wait-for-client".to_string()));
    }

    #[test]
    fn a_python_run_command_gives_the_debug_command_and_nothing_else_is_an_error() {
        let (_d, db, mut p) = stored("py-uv-debugpy");
        let mut tool = App::new("tool", ".", AppKind::Custom);
        tool.role = AppRole::Task;
        tool.run = s(&["python", "server.py", "--port", "1"]);
        db.insert_app(p.id.unwrap(), &mut tool).unwrap();
        let mut uvt = App::new("uvt", ".", AppKind::Custom);
        uvt.role = AppRole::Task;
        uvt.run = s(&["uv", "run", "streamlit", "run", "ui.py"]);
        db.insert_app(p.id.unwrap(), &mut uvt).unwrap();
        let mut sh = App::new("sh", ".", AppKind::Custom);
        sh.role = AppRole::Task;
        sh.run = s(&["sh", "-c", "true"]);
        db.insert_app(p.id.unwrap(), &mut sh).unwrap();
        p = db.get_project(&p.slug).unwrap().unwrap();
        let plan = opts_build(&db, &p, Mode::Debug, &Opts::default());
        let get = |id: &str| plan.apps.iter().find(|a| a.app_id == id).unwrap();
        let tool = get("tool");
        assert_eq!(tool.adapter(), Some(DebugKind::Debugpy), "{tool:?}");
        let port = tool
            .debug_port
            .expect("a port for a derived debugpy")
            .to_string();
        assert_eq!(
            tool.argv,
            s(&[
                "python",
                "-Xfrozen_modules=off",
                "-m",
                "debugpy",
                "--listen",
                &format!("127.0.0.1:{port}"),
                "server.py",
                "--port",
                "1"
            ])
        );
        assert!(
            tool.errors.is_empty() && tool.warnings.is_empty(),
            "{tool:?}"
        );
        // A `uv run` prefix stays (never syncing); the venv has debugpy,
        // so uv is not asked for it.
        let uvt = get("uvt");
        assert_eq!(
            uvt.argv[..7],
            s(&[
                "uv",
                "run",
                "--no-sync",
                "python",
                "-Xfrozen_modules=off",
                "-m",
                "debugpy"
            ])
        );
        assert_eq!(uvt.argv[9..12], s(&["-m", "streamlit", "run"]));
        assert!(uvt.notes.is_empty(), "{:?}", uvt.notes);
        let sh = get("sh");
        assert_eq!(
            sh.errors,
            vec![format!(
                "no debug command for sh; set one: issei app set {} sh --debug '<cmd>'",
                p.slug
            )]
        );
        assert_eq!(sh.adapter(), None);
        // Without debugpy in the venv, a derived `uv run` asks uv for it.
        let t = tempfile::tempdir().unwrap();
        let mut q = Project {
            id: None,
            slug: "q".into(),
            name: "q".into(),
            root: t.path().to_path_buf(),
            apps: Vec::new(),
            added_at: String::new(),
        };
        let mut a = App::new("a", ".", AppKind::Custom);
        a.role = AppRole::Task;
        a.venv = crate::model::VenvSetting::Off;
        a.run = s(&["uv", "run", "python", "x.py"]);
        q.apps.push(a);
        db.insert_project(&mut q).unwrap();
        let q = db.get_project("q").unwrap().unwrap();
        let a = opts_build(&db, &q, Mode::Debug, &Opts::default())
            .apps
            .remove(0);
        assert_eq!(
            a.argv[..6],
            s(&["uv", "run", "--no-sync", "--with", "debugpy", "python"])
        );
        assert_eq!(a.notes.len(), 1, "{:?}", a.notes);
    }

    #[test]
    fn debug_apps_mix_modes_and_a_profile_s_order_is_kept() {
        let (_d, db, p) = stored("node-pnpm-mono");
        let opts = Opts {
            debug_apps: vec!["web".into()],
            debug_wait: true,
            ..Opts::default()
        };
        let plan = opts_build(&db, &p, Mode::Run, &opts);
        let api = plan.apps.iter().find(|a| a.app_id == "api").unwrap();
        let web = plan.apps.iter().find(|a| a.app_id == "web").unwrap();
        assert_eq!(
            (api.mode, api.adapter(), api.debug_port),
            (Mode::Run, None, None)
        );
        assert!(
            !api.argv.iter().any(|t| t.contains("inspect"))
                && !api.env.iter().any(|(k, _)| k == "NODE_OPTIONS"),
            "{api:?}"
        );
        assert_eq!(
            (web.mode, web.adapter()),
            (Mode::Debug, Some(DebugKind::Node))
        );
        assert_eq!(web.debug_port, Some(9229));
        assert!(plan.debugs() && !plan.ordered);
        // `--debug-wait`: node breaks on the first line, in NODE_OPTIONS too.
        assert!(
            web.env
                .iter()
                .any(|(k, v)| k == "NODE_OPTIONS" && v == "--inspect-brk=127.0.0.1:9229"),
            "{:?}",
            web.env
        );
        // A profile's order, across projects, interleaved as given.
        let cfg = Config::default();
        let draft = detect::scan(&detect::fixture("node-single"), &cfg).unwrap();
        let (single, _) = onboard::onboard(&db, draft).unwrap();
        let single = db.get_project(&single.slug).unwrap().unwrap();
        let order = vec![
            (p.slug.clone(), "web".to_string()),
            (single.slug.clone(), "web".to_string()),
            (p.slug.clone(), "api".to_string()),
        ];
        let web_ids = ["web".to_string()];
        let mono_ids = ["api".to_string(), "web".to_string()];
        let sel: Vec<(&Project, &[String])> = vec![(&p, &mono_ids[..]), (&single, &web_ids[..])];
        let plan = build_many_opts(
            &db,
            &cfg,
            &sel,
            EnvName::Local,
            Mode::Run,
            &Opts {
                order: Some(order),
                ..Opts::default()
            },
            &|_| true,
        )
        .unwrap();
        let ids: Vec<&str> = plan.apps.iter().map(|a| a.app_id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                format!("{}/web", p.slug),
                format!("{}/web", single.slug),
                format!("{}/api", p.slug)
            ]
        );
        assert!(plan.ordered);
    }
}
