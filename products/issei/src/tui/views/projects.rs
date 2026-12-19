//! What the projects and run tabs share: the launch configs of a
//! project read on a thread ([`Configs`]), the run state of an app, the
//! env a page's env name launches in, the plan check every launch in the
//! TUI goes through ([`check`]) and the start ([`start_run`]), and the
//! one-line summaries of a project's env and gitops.

use std::{
    collections::{HashMap, HashSet},
    sync::mpsc,
};

use crate::{
    detect::{make::Makefile, vscode::Candidate},
    launch::{AppRun, AppStatus, LaunchPlan, RunState, plan, ports, preflight},
    model::{EnvName, Mode, Project},
    projenv, runnables, storeenv,
    tui::{theme::Theme, workspace::Workspace},
};

/// The key that debugs the app under the cursor: `b` for *break* (the
/// app starts under its debugger, as Pluck's Shift+Enter starts it).
pub const DEBUG_KEY: char = 'b';

/// The same, but the app waits for a debugger to attach before its
/// first line (`--debug-wait`): for an editor you attach from (VS Code),
/// so an early breakpoint is not run past before you attach.
pub const DEBUG_WAIT_KEY: char = 'B';

/// A project's launch configs and its root Makefile (7.1.0), read on a
/// thread: `(slug, configs, makefile)`.
type ConfigsRead = (String, Vec<Candidate>, Option<Makefile>);

/// Each project's VS Code launch configs, read once on a thread when
/// first asked for (`.vscode/launch.json`, an app folder's, a root
/// `*.code-workspace`: [`crate::detect::vscode::read`], read only), and
/// on the same thread its root Makefile's targets (7.1.0,
/// [`crate::detect::make::read`]): the page draws, never reads a file.
pub(crate) struct Configs {
    read: HashMap<String, Vec<Candidate>>,
    makes: HashMap<String, Option<Makefile>>,
    reading: HashSet<String>,
    tx: mpsc::Sender<ConfigsRead>,
    rx: mpsc::Receiver<ConfigsRead>,
    /// When a page last drew from it (the age rule: a day undrawn, it is
    /// dropped and read again).
    used: std::cell::Cell<crate::sweep::Stamp>,
}

impl Default for Configs {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            read: HashMap::new(),
            makes: HashMap::new(),
            reading: HashSet::new(),
            tx,
            rx,
            used: std::cell::Cell::new(crate::sweep::Stamp::new(std::time::Instant::now())),
        }
    }
}

impl Configs {
    /// `p`'s configs, `None` while they are being read.
    pub(crate) fn of(&self, p: &Project) -> Option<&Vec<Candidate>> {
        self.touch();
        self.read.get(&p.slug)
    }

    fn touch(&self) {
        let mut s = self.used.get();
        s.touch(std::time::Instant::now());
        self.used.set(s);
    }

    /// The age rule: what no page drew for a day is dropped (read again
    /// when asked for). `true` when something went.
    pub(crate) fn sweep(&mut self, now: std::time::Instant) -> bool {
        if self.read.is_empty() || !self.used.get().stale(now) {
            return false;
        }
        self.clear();
        self.read.shrink_to_fit();
        self.makes.shrink_to_fit();
        true
    }

    /// `p`'s root Makefile: `None` while it is being read, `Some(None)`
    /// when it has none.
    pub(crate) fn make(&self, p: &Project) -> Option<&Option<Makefile>> {
        self.touch();
        self.makes.get(&p.slug)
    }

    /// Which launch config each stored app of `p` was made from (`None`
    /// while the configs are being read).
    pub(crate) fn origins(&self, p: &Project) -> Option<Vec<Option<String>>> {
        self.of(p).map(|c| runnables::origins(p, c))
    }

    /// The rows of `p`'s apps as one program each ([`runnables::rows`]).
    pub(crate) fn runnables(&self, p: &Project) -> Vec<runnables::Runnable> {
        let origins = self.origins(p);
        runnables::rows(p, origins.as_deref())
    }

    /// Read `p`'s configs on a thread, once.
    pub(crate) fn want(&mut self, p: &Project) {
        if self.read.contains_key(&p.slug) || self.reading.contains(&p.slug) {
            return;
        }
        self.reading.insert(p.slug.clone());
        let tx = self.tx.clone();
        let p = p.clone();
        std::thread::spawn(move || {
            let root = std::fs::canonicalize(&p.root).unwrap_or(p.root.clone());
            let (cands, _notes) = crate::detect::vscode::read(&root, &p.apps);
            let make = crate::detect::make::read(&p.root);
            let _ = tx.send((p.slug, cands, make));
        });
    }

    /// Adopt what the threads read; `true` when something came in.
    pub(crate) fn poll(&mut self) -> bool {
        let mut got = false;
        while let Ok((slug, cands, make)) = self.rx.try_recv() {
            self.reading.remove(&slug);
            self.makes.insert(slug.clone(), make);
            self.read.insert(slug, cands);
            got = true;
        }
        got
    }

    /// Read `slug`'s again next time (a rescan, an onboarding).
    pub(crate) fn forget(&mut self, slug: &str) {
        self.read.remove(slug);
        self.makes.remove(slug);
    }

    pub(crate) fn clear(&mut self) {
        self.read.clear();
        self.makes.clear();
    }
}

/// Why [`start_run`] started nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NotStarted {
    /// A run is active (one at a time).
    Active,
    /// No launch engine (tests, headless).
    NoEngine,
}

/// Hand `plan` to the launch engine and make it the workspace's run:
/// how many apps it starts.
pub(crate) fn start_run(ws: &mut Workspace, plan: LaunchPlan) -> Result<usize, NotStarted> {
    if ws.run.as_ref().is_some_and(|r| r.is_active()) {
        return Err(NotStarted::Active);
    }
    if ws.engine.is_none() {
        return Err(NotStarted::NoEngine);
    }
    let cfg = ws.cfg.clone();
    let mut state = RunState::new(
        plan.project_slug.clone(),
        plan.env,
        plan.mode,
        cfg.log_lines_per_app,
    );
    state.env_label = plan.env_label();
    ws.last_plan = Some(plan.clone());
    let n = plan.apps.len();
    if let Some(engine) = &ws.engine {
        engine.launch(plan, cfg);
    }
    ws.run = Some(state);
    Ok(n)
}

/// What a launch's pre-flight said, as one line for the notice: the
/// first error (nothing started), else the first warning (started all
/// the same: a warning never asks for a second key), else nothing.
pub(crate) fn findings_line(findings: &[preflight::Finding]) -> Option<(preflight::Level, String)> {
    let first = |l: preflight::Level| findings.iter().find(|f| f.level == l);
    let f = first(preflight::Level::Error).or_else(|| first(preflight::Level::Warn))?;
    let text = match &f.app_id {
        Some(a) if !f.text.contains(a.as_str()) => format!("{a}: {}", f.text),
        _ => f.text.clone(),
    };
    Some((f.level, text))
}

/// `slug` of every project with an app in the active run.
pub(crate) fn running_projects(ws: &Workspace) -> HashSet<String> {
    let mut out = HashSet::new();
    let (Some(run), Some(plan)) = (&ws.run, &ws.last_plan) else {
        return out;
    };
    if !run.is_active() {
        return out;
    }
    for a in &plan.apps {
        out.insert(a.project_slug.clone());
    }
    out
}

/// The run's state of `slug`'s app `app_id`, if it is in the last run.
pub(crate) fn app_run<'a>(ws: &'a Workspace, slug: &str, app_id: &str) -> Option<&'a AppRun> {
    let (run, plan) = (ws.run.as_ref()?, ws.last_plan.as_ref()?);
    let id = plan
        .apps
        .iter()
        .find(|a| {
            a.project_slug == slug && (a.app_id == app_id || a.app_id == format!("{slug}/{app_id}"))
        })?
        .app_id
        .clone();
    run.apps.iter().find(|a| a.app_id == id)
}

/// A run state as `(glyph, words, colour)`.
pub(crate) fn state_text(a: &AppRun) -> (&'static str, String, ratatui::style::Color) {
    let t = Theme::default();
    match &a.status {
        AppStatus::Pending => ("·", "waiting".into(), t.muted),
        AppStatus::Building => ("⚙", "building".into(), t.warn),
        AppStatus::Starting => ("…", "starting".into(), t.warn),
        AppStatus::Ready => ("●", "up".into(), t.ok),
        AppStatus::Done => ("✓", "done".into(), t.ok),
        AppStatus::Exited(_) => ("○", "exited".into(), t.muted),
        AppStatus::Failed(_) => ("✗", "failed".into(), t.error),
    }
}

/// The env the page's `env` name launches in: a store project's names
/// map to local / its dev / qa / prod env, any other stored name is that
/// store env (`--db-env`); other projects' names are the four envs.
pub(crate) fn env_choice(ws: &Workspace, p: &Project, env: &str) -> (EnvName, Option<String>) {
    if !storeenv::from_store(&ws.db, p) {
        return (env.parse().unwrap_or(EnvName::Local), None);
    }
    projenv::env_choice(&ws.db, &ws.cfg, &[p], env)
}

/// Build and pre-flight the plan for `sel` (`(slug, app ids)`), exactly
/// as every launch in the TUI does: the same [`plan::build_many_opts`], the same
/// [`preflight::check`].
pub(crate) fn check(
    ws: &Workspace,
    sel: &[(String, Vec<String>)],
    env: EnvName,
    mode: Mode,
    opts: plan::Opts,
) -> anyhow::Result<(LaunchPlan, Vec<preflight::Finding>)> {
    let mut picked: Vec<(&Project, &[String])> = Vec::new();
    for (slug, ids) in sel {
        let p = ws
            .projects
            .iter()
            .find(|p| p.slug == *slug)
            .ok_or_else(|| anyhow::anyhow!("no project `{slug}`"))?;
        picked.push((p, ids.as_slice()));
    }
    // The login shell's environment as the base: read at start on a
    // thread, never waited for here (a read still going is one line).
    let mut opts = opts;
    opts.base = crate::launch::shellenv::base(ws.cfg.shell_env, std::time::Duration::ZERO);
    let plan = plan::build_many_opts(&ws.db, &ws.cfg, &picked, env, mode, &opts, &ports::is_free)?;
    let findings = preflight::check(&plan, &ports::is_free);
    Ok((plan, findings))
}

/// `42 keys · 6 secrets · 3 missing for xq1`.
pub(crate) fn env_summary(ws: &Workspace, p: &Project, env: &str) -> String {
    if storeenv::from_store(&ws.db, p) {
        let g = storeenv::grid(&ws.db, &ws.cfg, p, None);
        let Some(col) = g.col(env) else {
            return format!("{} keys · {env} has none", g.keys.len());
        };
        let secrets = g.cells.iter().filter(|r| r[col].secret).count();
        let needs = g.cells.iter().filter(|r| r[col].needs_value).count();
        let missing = g
            .missing
            .iter()
            .find(|m| m.env == env)
            .map(|m| m.missing)
            .unwrap_or(0)
            .max(needs);
        return format!(
            "{} keys · {secrets} secret{} · {missing} missing for {env}",
            g.keys.len(),
            if secrets == 1 { "" } else { "s" }
        );
    }
    let Ok(e) = env.parse::<EnvName>() else {
        return String::new();
    };
    let mut keys: Vec<String> = Vec::new();
    let mut secrets = 0;
    let mut missing = 0;
    for a in &p.apps {
        let Some(id) = a.id else { continue };
        let vars = ws.db.env_list(id, e).unwrap_or_default();
        for v in &vars {
            if !keys.contains(&v.key) {
                keys.push(v.key.clone());
                if v.secret || crate::envfile::is_secret_key(&v.key) {
                    secrets += 1;
                }
            }
        }
        missing += a
            .required_keys
            .iter()
            .filter(|k| !vars.iter().any(|v| v.key == **k && !v.value.is_empty()))
            .count();
    }
    format!(
        "{} keys · {secrets} secret{} · {missing} missing for {env}",
        keys.len(),
        if secrets == 1 { "" } else { "s" }
    )
}

/// The Gitops section: where the envs come from, and what to press.
pub(crate) fn gitops_lines(ws: &Workspace, p: &Project) -> (String, String) {
    let o = p.id.and_then(|id| ws.db.onboarding(id).ok().flatten());
    match o {
        Some(o) if !o.library && o.gitops().is_some() => {
            let envs =
                p.id.and_then(|id| projenv::env_names(&ws.db, &ws.cfg, id).ok())
                    .unwrap_or_default();
            let read = o
                .refreshed_at
                .clone()
                .unwrap_or_else(|| o.onboarded_at.clone());
            (
                format!(
                    "{}\nenvs {} · last read {read}",
                    o.gitops_text().unwrap_or_default(),
                    if envs.is_empty() {
                        "no envs".into()
                    } else {
                        envs.join(", ")
                    }
                ),
                "Enter / r reads the gitops folder again (your edits are kept)".into(),
            )
        }
        Some(o) if o.library => (
            "a library: no envs of its own".into(),
            "o onboards it again".into(),
        ),
        _ => (
            "no gitops folder".into(),
            "o onboards it: library, GitHub, the gitops folder its envs come from".into(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    /// What no page drew from for a day goes; drawn within the day, it
    /// stays.
    #[test]
    fn launch_configs_undrawn_for_a_day_are_dropped() {
        let h = Duration::from_secs(3600);
        let t0 = Instant::now();
        let mut c = Configs::default();
        c.used.set(crate::sweep::Stamp::new(t0));
        c.read.insert("a".into(), Vec::new());
        c.makes.insert("a".into(), None);
        assert!(!c.sweep(t0 + 23 * h));
        let mut s = c.used.get();
        s.touch(t0 + 20 * h);
        c.used.set(s);
        assert!(!c.sweep(t0 + 30 * h), "drawn at 20 h");
        assert!(c.sweep(t0 + 45 * h));
        assert!(c.read.is_empty() && c.makes.is_empty());
    }
}
