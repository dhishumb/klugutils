//! Tab 2, **run**: runners and debuggers, one screen in three sections
//! (Tab steps through them):
//!
//! - **Profiles** at the top: the run profiles ([`ProfilesView`],
//!   hosted as it is): name, env, mode, apps. Enter starts one, `b`
//!   debugs it, Space cycles its env and `m` its mode (saved with it),
//!   `a` / `e` / `d` new / rename / delete, `l` its apps.
//! - **Apps** of the selected project (the projects tab picks it, `p`
//!   here too), one row per program ([`crate::runnables::rows`]): Space
//!   cycles the env (the project's real ones: `local`, `dit`, `xq1` …),
//!   Enter runs, `b` debugs, `B` debugs waiting for an attach, `t` runs
//!   its test command. One key: the plan is checked and started at once;
//!   a pre-flight error refuses (said, and listed under the apps), a
//!   warning is said and starts all the same. Nothing about the app's
//!   own values is checked.
//! - **Running** at the bottom: the running set ([`RunningView`] over
//!   the one [`super::dashboard::DashboardView`], which alone folds run
//!   events into the workspace): `x` stops, `r` relaunches, `l` its log.
//!
//! `w` (profiles, apps) writes the attach entries of what is under the
//! cursor to `.vscode/launch.json` now, as the old picker's `w` did; a
//! debug run rewrites them with pids. Pluck starts runs by the CLI; this
//! tab is where the profiles it starts are kept.

use std::{cell::RefCell, collections::HashMap, rc::Rc};

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Paragraph},
};

use crate::{
    launch::{LaunchPlan, plan, ports, preflight},
    model::{DebugKind, Mode, Project},
    projenv,
    tui::{
        app::{KeyOutcome, SuspendJob, View},
        event::{LogLine, UiSender},
        msg::Msg,
        theme::Theme,
        widgets::{Picker, plain},
        workspace::{Shared, Workspace},
    },
};

use super::{
    RUN, dim_cursor, legend, nav,
    profiles::ProfilesView,
    projects::{
        Configs, DEBUG_KEY, DEBUG_WAIT_KEY, NotStarted, app_run, check, env_choice, findings_line,
        start_run, state_text,
    },
    running::{RunningView, live},
    step, with_notice, without_notice,
};

/// The three parts of the tab, top to bottom.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Profiles,
    Apps,
    Running,
}

impl Section {
    fn next(self) -> Self {
        match self {
            Section::Profiles => Section::Apps,
            Section::Apps => Section::Running,
            Section::Running => Section::Profiles,
        }
    }

    fn prev(self) -> Self {
        self.next().next()
    }
}

/// The Apps section's last pre-flight, listed under its rows.
struct Checked {
    slug: String,
    app_id: String,
    env: String,
    mode: Mode,
    plan: LaunchPlan,
    findings: Vec<preflight::Finding>,
}

pub struct RunArea {
    ws: Shared,
    tx: UiSender<Msg>,
    profiles: ProfilesView,
    running: RunningView,
    section: Section,
    /// The Apps section's row.
    row: usize,
    /// Slug → the env its apps run in.
    envs: HashMap<String, String>,
    configs: Configs,
    checked: Option<Checked>,
    pending: Option<Box<dyn View<Msg>>>,
    /// `p`'s answer: the project picked (an index into `ws.projects`).
    picked: Rc<RefCell<Option<usize>>>,
}

impl RunArea {
    pub fn new(ws: Shared, tx: UiSender<Msg>) -> Self {
        Self {
            profiles: ProfilesView::new(ws.clone(), tx.clone()),
            running: RunningView::new(ws.clone(), tx.clone()),
            ws,
            tx,
            section: Section::Profiles,
            row: 0,
            envs: HashMap::new(),
            configs: Configs::default(),
            checked: None,
            pending: None,
            picked: Rc::new(RefCell::new(None)),
        }
    }

    /// Which section has the keyboard.
    pub fn section(&self) -> Section {
        self.section
    }

    /// The plan the Apps section's last key built (started, or refused).
    pub fn checked_plan(&self) -> Option<&LaunchPlan> {
        self.checked.as_ref().map(|c| &c.plan)
    }

    /// The plan the profiles' last key built.
    pub fn profile_plan(&self) -> Option<&LaunchPlan> {
        self.profiles.checked_plan()
    }

    /// The env names `p`'s apps can run in, in the one env order.
    fn env_names(ws: &Workspace, p: &Project) -> Vec<String> {
        projenv::project_env_names(&ws.db, &ws.cfg, p)
    }

    /// The env `p`'s apps run in.
    pub fn env_of(&self, ws: &Workspace, p: &Project) -> String {
        let names = Self::env_names(ws, p);
        match self.envs.get(&p.slug) {
            Some(e) if names.contains(e) => e.clone(),
            _ => names.first().cloned().unwrap_or_else(|| "local".into()),
        }
    }

    fn cycle_env(&mut self) {
        let ws = self.ws.borrow();
        let Some(p) = ws.project().cloned() else {
            return;
        };
        let names = Self::env_names(&ws, &p);
        let cur = self.env_of(&ws, &p);
        drop(ws);
        let i = names.iter().position(|n| *n == cur).unwrap_or(0);
        if let Some(next) = names.get((i + 1) % names.len().max(1)) {
            self.envs.insert(p.slug.clone(), next.clone());
        }
    }

    /// Enter / `b` / `B` / `t` on an Apps row: check the plan for that
    /// app in the section's env and start it, in one key. An error
    /// refuses; a warning is said and the app starts.
    fn launch(&mut self, i: usize, mode: Mode, wait: bool) -> KeyOutcome<Msg> {
        let ws = self.ws.borrow();
        let Some(p) = ws.project().cloned() else {
            return KeyOutcome::Consumed;
        };
        let Some(r) = self.configs.runnables(&p).get(i).cloned() else {
            return KeyOutcome::Consumed;
        };
        let idx = if mode == Mode::Debug { r.debug } else { r.run };
        let app_id = p.apps[idx].app_id.clone();
        let env = self.env_of(&ws, &p);
        let (env_name, db_env) = env_choice(&ws, &p, &env);
        let checked = check(
            &ws,
            &[(p.slug.clone(), vec![app_id.clone()])],
            env_name,
            mode,
            plan::Opts {
                db_env,
                debug_wait: wait && mode == Mode::Debug,
                ..plan::Opts::default()
            },
        );
        drop(ws);
        let (plan, findings) = match checked {
            Ok(c) => c,
            Err(e) => {
                self.checked = None;
                self.ws.borrow_mut().error(format!("{app_id}: {e:#}"));
                return KeyOutcome::Consumed;
            }
        };
        let said = findings_line(&findings);
        let refused = preflight::has_errors(&findings);
        self.checked = Some(Checked {
            slug: p.slug.clone(),
            app_id: app_id.clone(),
            env: env.clone(),
            mode,
            plan: plan.clone(),
            findings,
        });
        if refused {
            let why = said.map(|(_, t)| t).unwrap_or_default();
            self.ws
                .borrow_mut()
                .error(format!("{app_id} is not started: {why}"));
            return KeyOutcome::Consumed;
        }
        let warn = said
            .map(|(_, t)| format!(" — warning: {t}"))
            .unwrap_or_default();
        let mut ws = self.ws.borrow_mut();
        match start_run(&mut ws, plan) {
            Ok(n) => {
                ws.notice(format!("launching {n} app(s) ({env}, {mode}){warn}"));
                drop(ws);
                self.section = Section::Running;
            }
            Err(NotStarted::Active) => {
                ws.error("a run is active — stop it first (x in the running set below)")
            }
            Err(NotStarted::NoEngine) => ws.error("the launch engine is not running"),
        }
        KeyOutcome::Consumed
    }

    /// `w`: the attach entries for `apps` (`(slug, app ids)`) in `env`,
    /// written now (no pids: lldb entries ask the editor to pick the
    /// process), so the editor is set up before a debug run.
    fn write_attach(&mut self, apps: Vec<(String, Vec<String>)>, env: &str) {
        let mut ws = self.ws.borrow_mut();
        let projects: Vec<Project> = apps
            .iter()
            .filter_map(|(s, _)| ws.projects.iter().find(|p| p.slug == *s).cloned())
            .collect();
        let sel: Vec<(&Project, Vec<String>)> = projects
            .iter()
            .filter_map(|p| {
                let ids: Vec<String> = apps
                    .iter()
                    .filter(|(s, _)| *s == p.slug)
                    .flat_map(|(_, ids)| ids.iter())
                    .filter(|id| {
                        p.apps
                            .iter()
                            .any(|a| &a.app_id == *id && a.debug_kind != DebugKind::None)
                    })
                    .cloned()
                    .collect();
                (!ids.is_empty()).then_some((p, ids))
            })
            .collect();
        if sel.is_empty() {
            ws.error("nothing here has a debug kind (an app's debugger fields, projects tab)");
            return;
        }
        let refs: Vec<&Project> = sel.iter().map(|(p, _)| *p).collect();
        let (env_name, db_env) = projenv::env_choice(&ws.db, &ws.cfg, &refs, env);
        let sel: Vec<(&Project, &[String])> =
            sel.iter().map(|(p, ids)| (*p, ids.as_slice())).collect();
        let n: usize = sel.iter().map(|(_, ids)| ids.len()).sum();
        let cfg = ws.cfg.clone();
        let opts = plan::Opts {
            db_env,
            ..plan::Opts::default()
        };
        let result = plan::build_many_opts(
            &ws.db,
            &cfg,
            &sel,
            env_name,
            Mode::Debug,
            &opts,
            &ports::is_free,
        )
        .and_then(|plan| {
            crate::debug::launch_json::write(
                &plan,
                &HashMap::new(),
                ws.db.root(),
                cfg.rust_launch_fallback,
            )
        });
        match result {
            Ok(path) => ws.notice(format!(
                "wrote {n} attach entr{} to {}",
                if n == 1 { "y" } else { "ies" },
                path.display()
            )),
            Err(e) => ws.error(e.to_string()),
        }
    }

    /// `w` on the profiles: the selected profile's apps.
    fn write_profile_attach(&mut self) {
        let Some((p, env)) = self.profiles.selected() else {
            return;
        };
        let mut apps: Vec<(String, Vec<String>)> = Vec::new();
        for (slug, app) in &p.apps {
            match apps.iter_mut().find(|(s, _)| s == slug) {
                Some((_, ids)) => ids.push(app.clone()),
                None => apps.push((slug.clone(), vec![app.clone()])),
            }
        }
        self.write_attach(apps, &env);
    }

    /// `w` on an Apps row: that row's debug app.
    fn write_app_attach(&mut self, i: usize) {
        let ws = self.ws.borrow();
        let Some(p) = ws.project().cloned() else {
            return;
        };
        let env = self.env_of(&ws, &p);
        drop(ws);
        let Some(r) = self.configs.runnables(&p).get(i).cloned() else {
            return;
        };
        let app = p.apps[r.debug].app_id.clone();
        self.write_attach(vec![(p.slug.clone(), vec![app])], &env);
    }

    /// `p`: which project's apps the section lists.
    fn pick_project(&mut self) -> KeyOutcome<Msg> {
        let ws = self.ws.borrow();
        let items: Vec<String> = ws
            .projects
            .iter()
            .map(|p| format!("{}  ({} app(s))", p.slug, p.apps.len()))
            .collect();
        drop(ws);
        let cell = self.picked.clone();
        KeyOutcome::Overlay(Box::new(
            Picker::new(
                "apps of which project?",
                items,
                Vec::new(),
                self.tx.clone(),
                move |v| {
                    if let Some(i) = v.and_then(|v| v.first().copied()) {
                        *cell.borrow_mut() = Some(i);
                    }
                    None
                },
            )
            .single(),
        ))
    }

    fn apps_key(&mut self, key: KeyEvent) -> KeyOutcome<Msg> {
        let n = {
            let ws = self.ws.borrow();
            ws.project()
                .map(|p| self.configs.runnables(p).len())
                .unwrap_or(0)
        };
        if let Some(nv) = nav(&key) {
            if let Some(r) = step(self.row, n, nv) {
                self.row = r;
            }
            return KeyOutcome::Consumed;
        }
        let row = (self.row < n).then_some(self.row);
        match (key.code, row) {
            (KeyCode::Char(' '), _) => self.cycle_env(),
            (KeyCode::Char('p'), _) => return self.pick_project(),
            (KeyCode::Enter, Some(i)) => return self.launch(i, Mode::Run, false),
            (KeyCode::Char(DEBUG_KEY), Some(i)) => return self.launch(i, Mode::Debug, false),
            (KeyCode::Char(DEBUG_WAIT_KEY), Some(i)) => return self.launch(i, Mode::Debug, true),
            (KeyCode::Char('t'), Some(i)) => return self.launch(i, Mode::Test, false),
            (KeyCode::Char('w'), Some(i)) => self.write_app_attach(i),
            _ => return KeyOutcome::Pass,
        }
        KeyOutcome::Consumed
    }

    fn render_apps(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let focused = self.section == Section::Apps;
        let muted = Style::default().fg(theme.muted);
        let ws = self.ws.borrow();
        let Some(p) = ws.project().cloned() else {
            let block = Block::bordered().title(" apps ").border_style(muted);
            let inner = block.inner(area);
            f.render_widget(block, area);
            f.render_widget(
                Paragraph::new(Span::styled(
                    "no projects yet — the projects tab (1) adds one",
                    muted,
                )),
                inner,
            );
            return;
        };
        let env = self.env_of(&ws, &p);
        let names = Self::env_names(&ws, &p);
        let mut title = vec![
            Span::raw(" apps of "),
            Span::styled(
                p.slug.clone(),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("  env "),
        ];
        for n in &names {
            if *n == env {
                title.push(Span::styled(
                    format!("[{n}]"),
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ));
            } else {
                title.push(Span::styled(format!(" {n} "), muted));
            }
        }
        title.push(Span::raw(" "));
        let block = Block::bordered()
            .title(Line::from(title))
            .border_style(Style::default().fg(if focused { theme.accent } else { theme.muted }));
        let inner = block.inner(area);
        f.render_widget(block, area);
        let width = inner.width as usize;
        let rows = self.configs.runnables(&p);
        let cur = self.row.min(rows.len().saturating_sub(1));
        let mut lines: Vec<Line> = Vec::new();
        if rows.is_empty() {
            lines.push(Line::from(Span::styled(
                "  nothing to run here: the projects tab (1) rescans (r) or onboards (o) it",
                muted,
            )));
        }
        let reading = self.configs.of(&p).is_none();
        let id_w = p
            .apps
            .iter()
            .map(|a| crate::tui::text::width(&a.app_id))
            .max()
            .unwrap_or(0)
            .clamp(6, 18);
        for (i, r) in rows.iter().enumerate() {
            let a = &p.apps[r.run];
            let state = app_run(&ws, &p.slug, &a.app_id)
                .or_else(|| app_run(&ws, &p.slug, &p.apps[r.debug].app_id))
                .map(state_text)
                .unwrap_or_else(|| ("·", "stopped".into(), theme.muted));
            // The port Enter's app uses; on a folder + launch.json row
            // whose config is set to another port, that one too, marked
            // `b` (never a port the key would not use).
            let port = match (a.default_port, p.apps[r.debug].default_port) {
                (rp, Some(dp)) if r.debug != r.run && rp != Some(dp) => format!(
                    "{} b:{dp}",
                    rp.map(|p| format!(":{p}")).unwrap_or_else(|| "-".into()),
                ),
                (rp, _) => rp.map(|p| format!(":{p}")).unwrap_or_default(),
            };
            let sel = if focused && i == cur {
                Style::default().bg(theme.selection)
            } else {
                Style::default()
            };
            let task = if a.role == crate::model::AppRole::Task {
                "  [task]"
            } else {
                ""
            };
            let parts = vec![
                (
                    format!(
                        "  {:<id_w$} {:<7} {:<11} ",
                        crate::tui::text::truncate(&a.app_id, id_w),
                        a.kind.to_string(),
                        port,
                    ),
                    Style::default(),
                ),
                (
                    format!("{} {:<9} ", state.0, state.1),
                    Style::default().fg(state.2),
                ),
                (format!("{}{task}", r.label()), muted),
            ];
            lines.push(fit(parts, width).style(sel));
        }
        // Each folder + launch.json row: what each key runs, on which
        // port (the running set shows the one it got).
        for r in rows.iter().filter(|r| r.debug != r.run) {
            let Some(with) = &r.debugs_with else {
                continue;
            };
            let on = |i: usize| {
                p.apps[i]
                    .default_port
                    .map(|p| format!(" :{p}"))
                    .unwrap_or_default()
            };
            lines.push(Line::from(Span::styled(
                crate::tui::text::truncate(
                    &format!(
                        "  {}: Enter runs{} (folder); {DEBUG_KEY} debugs{} via \"{with}\"",
                        p.apps[r.run].app_id,
                        on(r.run),
                        on(r.debug),
                    ),
                    width,
                ),
                muted,
            )));
        }
        if reading {
            lines.push(Line::from(Span::styled(
                "  reading .vscode/launch.json …",
                muted,
            )));
        }
        if let Some(c) = self.checked.as_ref().filter(|c| c.slug == p.slug)
            && !c.findings.is_empty()
        {
            lines.push(Line::from(Span::styled(
                format!("  pre-flight for {} ({}, {}):", c.app_id, c.env, c.mode),
                muted,
            )));
            for x in &c.findings {
                let (tag, color) = match x.level {
                    preflight::Level::Error => ("error", theme.error),
                    preflight::Level::Warn => ("warn ", theme.warn),
                    preflight::Level::Info => ("info ", theme.muted),
                };
                for (j, l) in super::wrap_words(&x.text, width.saturating_sub(10))
                    .into_iter()
                    .enumerate()
                {
                    lines.push(Line::from(vec![
                        Span::styled(
                            if j == 0 {
                                format!("    {tag} ")
                            } else {
                                "          ".into()
                            },
                            Style::default().fg(color),
                        ),
                        Span::raw(l),
                    ]));
                }
            }
        }
        drop(ws);
        let scroll = (cur as u16).saturating_sub(inner.height.saturating_sub(1));
        f.render_widget(Paragraph::new(lines).scroll((scroll, 0)), inner);
    }

    fn render_running(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        if self.ws.borrow().run.is_none() {
            let muted = Style::default().fg(theme.muted);
            let block = Block::bordered()
                .title(" running ")
                .border_style(Style::default().fg(if self.section == Section::Running {
                    theme.accent
                } else {
                    theme.muted
                }));
            let inner = block.inner(area);
            f.render_widget(block, area);
            f.render_widget(
                Paragraph::new(Span::styled(
                    "nothing running — Enter on a profile or an app above starts it here",
                    muted,
                )),
                inner,
            );
            return;
        }
        let ws = self.ws.clone();
        without_notice(&ws, || self.running.render(f, area, theme));
    }

    /// The legend's keys for the section with the keyboard.
    fn legend_keys(&self) -> Vec<(&'static str, &'static str)> {
        match self.section {
            Section::Profiles if self.profiles.on_apps() => vec![
                ("Enter", "run app"),
                ("b", "debug app"),
                ("a", "add apps"),
                ("d", "remove"),
                ("h", "back"),
                ("Tab", "section"),
            ],
            Section::Profiles => vec![
                ("Enter", "start"),
                ("b", "debug"),
                ("Space", "env"),
                ("m", "mode"),
                ("a", "new"),
                ("e", "rename"),
                ("d", "delete"),
                ("l", "its apps"),
                ("w", "launch.json"),
                ("Tab", "section"),
            ],
            Section::Apps => vec![
                ("Enter", "run"),
                ("b", "debug"),
                ("Space", "env"),
                ("p", "project"),
                ("B", "debug, wait"),
                ("t", "test"),
                ("w", "launch.json"),
                ("Tab", "section"),
            ],
            Section::Running => vec![
                ("x", "stop"),
                ("r", "relaunch"),
                ("l", "log"),
                ("y", "copy log"),
                ("o", "editor"),
                ("C", "attach config"),
                ("Tab", "section"),
            ],
        }
    }
}

impl View<Msg> for RunArea {
    fn title(&self) -> &str {
        "run"
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        let mut h = match self.section {
            Section::Profiles => {
                let mut h = self.profiles.hints();
                if !self.profiles.on_apps() {
                    h.push(("w", "write its apps' attach entries to .vscode/launch.json"));
                }
                h
            }
            Section::Apps => vec![
                ("j/k", "app"),
                ("Space", "next env (the project's real ones)"),
                ("Enter", "run it"),
                ("b", "debug it (b = break: starts under its debugger)"),
                (
                    "B",
                    "debug, waiting for your editor to attach first (VS Code: early breakpoints)",
                ),
                ("t", "run its test command"),
                ("p", "the apps of another project"),
                ("w", "write its attach entry to .vscode/launch.json"),
            ],
            Section::Running => self.running.hints(),
        };
        if !self.captures_input() {
            h.push(("Tab", "next section: profiles, apps, running"));
        }
        h
    }

    fn captures_input(&self) -> bool {
        match self.section {
            Section::Running => self.running.captures_input(),
            _ => false,
        }
    }

    fn quit_guard(&self) -> Option<String> {
        self.running.quit_guard()
    }

    fn render(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let n = live(&self.ws.borrow());
        let slug = self
            .ws
            .borrow()
            .project()
            .map(|p| format!("apps of {}", p.slug))
            .unwrap_or_else(|| "apps".into());
        let running = format!("running ({n})");
        let place = [
            ("run", true),
            ("profiles", self.section == Section::Profiles),
            (slug.as_str(), self.section == Section::Apps),
            (running.as_str(), self.section == Section::Running),
        ];
        let keys = self.legend_keys();
        let area = legend(f, area, &place, &keys, theme);
        let area = {
            let ws = self.ws.borrow();
            with_notice(f, area, &ws, theme)
        };
        let has_run = self.ws.borrow().run.is_some();
        let run_h = if has_run {
            // With the keyboard on it, the running set takes most of the
            // tab (its log and a failure's last lines); else two fifths.
            let share = if self.section == Section::Running {
                3
            } else {
                2
            };
            (area.height * share / 5)
                .max(8)
                .min(area.height.saturating_sub(8))
        } else {
            3
        };
        let rest = area.height.saturating_sub(run_h);
        let prof_h = (rest / 2).max(4);
        let [top, mid, bottom] = Layout::vertical([
            Constraint::Length(prof_h),
            Constraint::Min(4),
            Constraint::Length(run_h),
        ])
        .areas(area);
        let ws = self.ws.clone();
        without_notice(&ws, || self.profiles.render(f, top, theme));
        self.render_apps(f, mid, theme);
        self.render_running(f, bottom, theme);
        if self.section != Section::Profiles {
            dim_cursor(f, top, theme);
        }
        if self.section != Section::Running {
            dim_cursor(f, bottom, theme);
        }
    }

    fn on_key(&mut self, key: KeyEvent) -> KeyOutcome<Msg> {
        if matches!(key.code, KeyCode::Tab | KeyCode::BackTab) && !self.captures_input() {
            self.section = if key.code == KeyCode::Tab {
                self.section.next()
            } else {
                self.section.prev()
            };
            return KeyOutcome::Consumed;
        }
        let out = match self.section {
            Section::Profiles => {
                let out = self.profiles.on_key(key);
                if matches!(out, KeyOutcome::Pass)
                    && plain(&key)
                    && key.code == KeyCode::Char('w')
                    && !self.profiles.on_apps()
                {
                    self.write_profile_attach();
                    return KeyOutcome::Consumed;
                }
                out
            }
            Section::Apps => {
                if !plain(&key) {
                    return KeyOutcome::Pass;
                }
                self.apps_key(key)
            }
            Section::Running => self.running.on_key(key),
        };
        // A start lands on the running set, in this tab.
        if matches!(out, KeyOutcome::Goto(i) if i == RUN) {
            self.section = Section::Running;
            return KeyOutcome::Consumed;
        }
        out
    }

    fn on_paste(&mut self, s: &str) -> bool {
        self.section == Section::Running && self.running.on_paste(s)
    }

    fn on_log(&mut self, line: &LogLine) -> bool {
        self.running.on_log(line)
    }

    fn on_tick(&mut self) {
        self.running.on_tick();
    }

    fn poll(&mut self) -> bool {
        let mut draw = self.profiles.poll() | self.running.poll() | self.configs.poll();
        if let Some(p) = self.ws.borrow().project().cloned() {
            self.configs.want(&p);
        }
        if let Some(i) = self.picked.borrow_mut().take() {
            self.ws.borrow_mut().select_project(i);
            self.row = 0;
            self.section = Section::Apps;
            draw = true;
        }
        draw
    }

    fn on_msg(&mut self, msg: &Msg) -> bool {
        let mut draw = self.profiles.on_msg(msg) | self.running.on_msg(msg);
        if matches!(msg, Msg::Reload) {
            self.configs.clear();
            draw = true;
        }
        draw
    }

    fn take_overlay(&mut self) -> Option<Box<dyn View<Msg>>> {
        self.pending
            .take()
            .or_else(|| self.profiles.take_overlay())
            .or_else(|| self.running.take_overlay())
    }

    fn take_suspend(&mut self) -> Option<SuspendJob<Msg>> {
        self.running.take_suspend()
    }

    fn take_goto(&mut self) -> Option<usize> {
        match self.running.take_goto() {
            Some(i) if i == RUN => {
                self.section = Section::Running;
                None
            }
            other => other,
        }
    }
}

/// `parts` on one line of at most `width` columns, each cut where the
/// line ends (an ellipsis on the last one shown).
fn fit(parts: Vec<(String, Style)>, width: usize) -> Line<'static> {
    let mut left = width;
    let mut spans = Vec::new();
    for (text, style) in parts {
        if left == 0 {
            break;
        }
        let t = crate::tui::text::truncate(&text, left);
        left = left.saturating_sub(crate::tui::text::width(&t));
        spans.push(Span::styled(t, style));
    }
    Line::from(spans)
}
