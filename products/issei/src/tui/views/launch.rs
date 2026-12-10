//! The launch picker (the Run tab before a run): the apps of every
//! project in one list, env, mode; pre-flight; start. Apps from several
//! projects start as one set and go down as one. A checked set with
//! its env and mode can be saved as a run profile (`p`), listed above
//! the projects: Space or Enter on one loads it, `d` deletes it. The
//! order apps are checked in is the set's order (the number beside
//! each); `p` keeps it, and a loaded profile, unchanged, starts in it,
//! each app once the one before is up.

use std::collections::HashMap;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, List, ListItem, ListState, Paragraph, Wrap},
};

use crate::{
    launch::{LaunchPlan, RunState, plan, ports, preflight},
    model::{DebugKind, EnvName, Mode, Profile, Project},
    tui::{
        app::{KeyOutcome, View},
        event::UiSender,
        msg::{ConfirmId, Msg, PromptId},
        theme::Theme,
        widgets::{Confirm, Prompt, plain},
        workspace::Shared,
    },
};

use super::{Nav, empty_hint, nav, step, with_notice};

/// One row of the picker: the env and the mode first (Space cycles
/// them), the saved profiles (Space loads one), then every project
/// with its apps (Space checks them).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    Env,
    Mode,
    Profile(usize),
    Project(usize),
    App(usize, usize),
}

pub struct LaunchView {
    ws: Shared,
    tx: UiSender<Msg>,
    /// The saved run profiles, read from the store on the first render
    /// and after every change.
    profiles: Vec<Profile>,
    profiles_loaded: bool,
    /// The profile the checked set came from, until it is changed.
    loaded: Option<String>,
    /// `(project slug, app id)` pairs that are checked, in the order
    /// they were checked (a loaded profile's own order): the set's
    /// order, shown beside each app, kept by `p`; keyed, so a reload or
    /// a rename does not lose them.
    selected: Vec<(String, String)>,
    /// The first sync checks the selected project's enabled apps.
    seeded: bool,
    /// The project the cursor last followed from the sidebar.
    followed: Option<String>,
    cursor: usize,
    /// The env by its real name (6.0.0): one of the checked projects'
    /// (`local`, `dit`, `xq1`, `prod` for a gitops project; the four
    /// envs otherwise).
    env: String,
    mode: Mode,
    checked: Option<(LaunchPlan, Vec<preflight::Finding>)>,
}

/// What each part of the picker is, one line above the pre-flight.
pub const LEGEND: &str =
    "env, mode · profiles you saved (p) · apps: Space checks, 1 2 3 = start order";

/// The widest an app id is shown in a row before it is cut with `…`.
const ID_MAX: usize = 24;

impl LaunchView {
    pub fn new(ws: Shared, tx: UiSender<Msg>) -> Self {
        Self {
            ws,
            tx,
            profiles: Vec::new(),
            profiles_loaded: false,
            loaded: None,
            selected: Vec::new(),
            seeded: false,
            followed: None,
            cursor: 0,
            env: "local".to_string(),
            mode: Mode::Run,
            checked: None,
        }
    }

    /// The projects the env applies to: those with a checked app, else
    /// the one the sidebar is on, else every project.
    fn env_projects(&self) -> Vec<Project> {
        let ws = self.ws.borrow();
        let checked: Vec<Project> = ws
            .projects
            .iter()
            .filter(|p| self.selected.iter().any(|(s, _)| *s == p.slug))
            .cloned()
            .collect();
        if !checked.is_empty() {
            return checked;
        }
        match ws.project() {
            Some(p) => vec![p.clone()],
            None => ws.projects.clone(),
        }
    }

    /// The env names Space cycles: the env projects' real ones, in the
    /// one env order.
    fn env_names(&self) -> Vec<String> {
        let projects = self.env_projects();
        let refs: Vec<&Project> = projects.iter().collect();
        let ws = self.ws.borrow();
        crate::projenv::launch_env_names(&ws.db, &ws.cfg, &refs)
    }

    /// What the plan gets for the env: the four-env name and the store
    /// env (`--db-env`) when it is none of theirs.
    fn env_choice(&self, projects: &[&Project]) -> (EnvName, Option<String>) {
        let ws = self.ws.borrow();
        crate::projenv::env_choice(&ws.db, &ws.cfg, projects, &self.env)
    }

    /// Env, mode, the profiles, then every project with its apps, top
    /// to bottom.
    fn rows(&self) -> Vec<Row> {
        let ws = self.ws.borrow();
        let mut rows = vec![Row::Env, Row::Mode];
        rows.extend((0..self.profiles.len()).map(Row::Profile));
        for (pi, p) in ws.projects.iter().enumerate() {
            rows.push(Row::Project(pi));
            rows.extend((0..p.apps.len()).map(|ai| Row::App(pi, ai)));
        }
        rows
    }

    /// Seed the selection once, and follow the sidebar's project with
    /// the cursor.
    fn sync(&mut self) {
        if !self.profiles_loaded {
            self.profiles_loaded = true;
            // The user's own profiles (saved, or a default one they
            // changed): the one-app defaults made for every app are not
            // listed (6.0.0; `issei launch --profile` still takes them).
            self.profiles = self
                .ws
                .borrow()
                .db
                .list_profiles()
                .unwrap_or_default()
                .into_iter()
                .filter(|p| !p.default)
                .collect();
        }
        let ws = self.ws.borrow();
        let Some(p) = ws.project() else {
            return;
        };
        if !self.seeded {
            self.seeded = true;
            for a in p.apps.iter().filter(|a| a.enabled) {
                self.selected.push((p.slug.clone(), a.app_id.clone()));
            }
        }
        if self.followed.as_deref() != Some(&p.slug) {
            self.followed = Some(p.slug.clone());
            let want = Row::Project(ws.sel_project);
            drop(ws);
            if let Some(i) = self.rows().iter().position(|r| *r == want) {
                self.cursor = i;
            }
        }
    }

    fn is_on(&self, p: &Project, ai: usize) -> bool {
        self.position(p, ai).is_some()
    }

    /// Where the app is in the checked set's order (0-based).
    fn position(&self, p: &Project, ai: usize) -> Option<usize> {
        let id = &p.apps[ai].app_id;
        self.selected
            .iter()
            .position(|(s, a)| *s == p.slug && a == id)
    }

    fn is_on_any(&self, p: &Project) -> bool {
        (0..p.apps.len()).any(|ai| self.is_on(p, ai))
    }

    /// Check `k` (last in the order) unless it is checked.
    fn check(&mut self, k: (String, String)) {
        if !self.selected.contains(&k) {
            self.selected.push(k);
        }
    }

    fn set(&mut self, p: &Project, ai: usize, on: bool) {
        let k = (p.slug.clone(), p.apps[ai].app_id.clone());
        if on {
            self.check(k);
        } else {
            self.selected.retain(|x| *x != k);
        }
    }

    fn toggle_row(&mut self, row: Row) {
        let ws = self.ws.borrow();
        match row {
            Row::Env => {
                drop(ws);
                let names = self.env_names();
                self.env = match names.iter().position(|e| *e == self.env) {
                    Some(i) => names[(i + 1) % names.len()].clone(),
                    None => names.first().cloned().unwrap_or_else(|| "local".into()),
                };
                self.checked = None;
            }
            Row::Mode => {
                drop(ws);
                self.mode = match self.mode {
                    Mode::Run => Mode::Debug,
                    Mode::Debug => Mode::Test,
                    Mode::Test => Mode::Run,
                };
                self.checked = None;
            }
            Row::App(pi, ai) => {
                let p = ws.projects[pi].clone();
                drop(ws);
                let on = self.is_on(&p, ai);
                self.set(&p, ai, !on);
                self.loaded = None;
            }
            Row::Project(pi) => {
                let p = ws.projects[pi].clone();
                drop(ws);
                let all = (0..p.apps.len()).all(|ai| self.is_on(&p, ai));
                for ai in 0..p.apps.len() {
                    self.set(&p, ai, !all);
                }
                self.loaded = None;
            }
            Row::Profile(i) => {
                drop(ws);
                self.load_profile(i);
            }
        }
        self.checked = None;
    }

    /// Check exactly the profile's apps and take its env and mode;
    /// apps that are gone are named.
    fn load_profile(&mut self, i: usize) {
        let Some(p) = self.profiles.get(i).cloned() else {
            return;
        };
        let mut ws = self.ws.borrow_mut();
        self.selected.clear();
        let mut missing = Vec::new();
        for (slug, app) in &p.apps {
            let found = ws
                .projects
                .iter()
                .any(|pr| &pr.slug == slug && pr.apps.iter().any(|a| &a.app_id == app));
            if found {
                if !self.selected.contains(&(slug.clone(), app.clone())) {
                    self.selected.push((slug.clone(), app.clone()));
                }
            } else {
                missing.push(format!("{slug}/{app}"));
            }
        }
        // Its env by the name its projects give it (a profile stored as
        // `dev` shows as a gitops project's `dit`).
        let projects: Vec<&Project> = ws
            .projects
            .iter()
            .filter(|pr| p.apps.iter().any(|(s, _)| *s == pr.slug))
            .collect();
        self.env =
            crate::projenv::env_label(&ws.db, &ws.cfg, &projects, p.env, p.db_env.as_deref());
        self.mode = p.mode;
        self.checked = None;
        self.loaded = Some(p.name.clone());
        if missing.is_empty() {
            ws.notice(format!(
                "profile {}: {} app(s), {} {} — Enter pre-flights, then starts",
                p.name,
                self.selected.len(),
                self.env,
                p.mode
            ));
        } else {
            ws.notice(format!(
                "profile {}: {} of {} apps found; missing {}",
                p.name,
                self.selected.len(),
                p.apps.len(),
                missing.join(", ")
            ));
        }
    }

    /// `p`: ask for a name, then save the checked set under it.
    fn save_profile_prompt(&self) -> KeyOutcome<Msg> {
        if self.selection().is_empty() {
            self.ws
                .borrow_mut()
                .error("no apps checked (Space checks one, or a whole project)");
            return KeyOutcome::Consumed;
        }
        let tx = self.tx.clone();
        let seed = self.loaded.clone().unwrap_or_default();
        KeyOutcome::Overlay(Box::new(
            Prompt::new("save the checked set as a profile: name", &seed, tx, |v| {
                Some(Msg::Prompt(PromptId::ProfileName, v))
            })
            .hint("same name = replaced; Space on a profile row loads it, d deletes it"),
        ))
    }

    fn save_profile(&mut self, name: &str) {
        let apps = self.order();
        let mut profile = Profile {
            id: None,
            name: name.trim().to_string(),
            env: EnvName::Local,
            db_env: None,
            mode: self.mode,
            apps,
            created_at: String::new(),
            default: false,
        };
        // Stored by its real name (6.0.0): it comes back as `xq1`.
        profile.set_env_name(&self.env);
        let mut ws = self.ws.borrow_mut();
        match ws.db.save_profile(&mut profile) {
            Ok(()) => {
                ws.notice(format!(
                    "profile {} saved: {} app(s), {} {}",
                    profile.name,
                    profile.apps.len(),
                    profile.env_name(),
                    profile.mode
                ));
                self.loaded = Some(profile.name);
                self.profiles_loaded = false;
            }
            Err(e) => ws.error(e.to_string()),
        }
    }

    /// The checked apps that are still there, `(slug, app)`, in the
    /// set's order.
    fn order(&self) -> Vec<(String, String)> {
        let ws = self.ws.borrow();
        self.selected
            .iter()
            .filter(|(s, a)| {
                ws.projects
                    .iter()
                    .any(|p| p.slug == *s && p.apps.iter().any(|x| x.app_id == *a))
            })
            .cloned()
            .collect()
    }

    /// The checked apps per project, projects and apps in the set's
    /// order (projects with nothing checked left out).
    fn selection(&self) -> Vec<(Project, Vec<String>)> {
        let order = self.order();
        let ws = self.ws.borrow();
        let mut out: Vec<(Project, Vec<String>)> = Vec::new();
        for (slug, app) in order {
            match out.iter_mut().find(|(p, _)| p.slug == slug) {
                Some((_, ids)) => ids.push(app),
                None => {
                    if let Some(p) = ws.projects.iter().find(|p| p.slug == slug) {
                        out.push((p.clone(), vec![app]));
                    }
                }
            }
        }
        out
    }

    fn preflight(&mut self) {
        let selection = self.selection();
        // A loaded profile, unchanged, starts in its order, each app
        // once the one before it is up; a hand-checked set all at once.
        let order = self.loaded.is_some().then(|| self.order());
        // The env by its real name: a gitops project's `xq1` is its
        // store env (`--db-env`), as the project-first page does.
        let refs: Vec<&Project> = selection.iter().map(|(p, _)| p).collect();
        let (env, db_env) = self.env_choice(&refs);
        let mut ws = self.ws.borrow_mut();
        if selection.is_empty() {
            ws.error("no apps selected (Space checks one, or a whole project)");
            return;
        }
        let cfg = ws.cfg.clone();
        let sel: Vec<(&Project, &[String])> = selection
            .iter()
            .map(|(p, ids)| (p, ids.as_slice()))
            .collect();
        let opts = plan::Opts {
            order,
            db_env,
            ..plan::Opts::default()
        };
        match plan::build_many_opts(&ws.db, &cfg, &sel, env, self.mode, &opts, &ports::is_free) {
            Ok(plan) => {
                let findings = preflight::check(&plan, &ports::is_free);
                let errors = findings
                    .iter()
                    .filter(|f| f.level == preflight::Level::Error)
                    .count();
                if errors > 0 {
                    ws.notice(format!(
                        "pre-flight: {errors} error(s) — fix them, then Enter again"
                    ));
                } else if findings.is_empty() {
                    ws.notice("pre-flight clean — Enter to start");
                } else {
                    ws.notice(format!(
                        "pre-flight: {} warning(s) — Enter to start anyway",
                        findings.len()
                    ));
                }
                self.checked = Some((plan, findings));
            }
            Err(e) => ws.error(e.to_string()),
        }
    }

    /// `w`: the attach entries for the checked apps, written now (no
    /// pids: lldb entries ask the editor to pick the process), so the
    /// editor is set up before a debug run; the run rewrites them.
    fn write_launch_json(&mut self) {
        let selection = self.selection();
        let refs: Vec<&Project> = selection.iter().map(|(p, _)| p).collect();
        let (env, db_env) = self.env_choice(&refs);
        let mut ws = self.ws.borrow_mut();
        let sel: Vec<(&Project, Vec<String>)> = selection
            .iter()
            .map(|(p, ids)| {
                let ids = ids
                    .iter()
                    .filter(|id| {
                        p.apps
                            .iter()
                            .any(|a| &a.app_id == *id && a.debug_kind != DebugKind::None)
                    })
                    .cloned()
                    .collect::<Vec<_>>();
                (p, ids)
            })
            .filter(|(_, ids)| !ids.is_empty())
            .collect();
        if sel.is_empty() {
            ws.error("no checked app has a debug kind (the Apps tab's debugger fields)");
            return;
        }
        let sel: Vec<(&Project, &[String])> =
            sel.iter().map(|(p, ids)| (*p, ids.as_slice())).collect();
        let n: usize = sel.iter().map(|(_, ids)| ids.len()).sum();
        let cfg = ws.cfg.clone();
        let opts = plan::Opts {
            db_env,
            ..plan::Opts::default()
        };
        let result =
            plan::build_many_opts(&ws.db, &cfg, &sel, env, Mode::Debug, &opts, &ports::is_free)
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
                "wrote {n} entr{} to {}",
                if n == 1 { "y" } else { "ies" },
                path.display()
            )),
            Err(e) => ws.error(e.to_string()),
        }
    }

    fn start(&mut self) -> KeyOutcome<Msg> {
        let Some((plan, findings)) = self.checked.take() else {
            return KeyOutcome::Consumed;
        };
        if preflight::has_errors(&findings) {
            self.checked = Some((plan, findings));
            self.ws.borrow_mut().error("pre-flight has errors");
            return KeyOutcome::Consumed;
        }
        let mut ws = self.ws.borrow_mut();
        let n = match start_run(&mut ws, plan) {
            Ok(n) => n,
            Err(NotStarted::Active) => {
                ws.error("a run is active — stop it in the Run view first");
                return KeyOutcome::Consumed;
            }
            Err(NotStarted::NoEngine) => {
                ws.error("the launch engine is not running");
                return KeyOutcome::Consumed;
            }
        };
        ws.notice(format!(
            "launching {n} app(s) ({}, {})",
            self.env, self.mode
        ));
        KeyOutcome::Goto(super::RUN)
    }

    /// The plan the last pre-flight built (what Enter starts next).
    pub fn checked_plan(&self) -> Option<&LaunchPlan> {
        self.checked.as_ref().map(|(p, _)| p)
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

/// Hand `plan` to the launch engine and make it the workspace's run
/// (the Run tab's start, and the project-first layout's): how many apps
/// it starts.
pub(crate) fn start_run(
    ws: &mut crate::tui::workspace::Workspace,
    plan: LaunchPlan,
) -> Result<usize, NotStarted> {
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

impl View<Msg> for LaunchView {
    fn title(&self) -> &str {
        "launch"
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("Space", "check / cycle / load profile"),
            ("a", "all / none"),
            ("Enter", "pre-flight, then start"),
            ("!", "start despite warnings"),
            ("p", "save as profile"),
            ("d", "delete profile"),
            ("w", "write launch.json"),
        ]
    }

    fn render(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        self.sync();
        let ws = self.ws.borrow();
        let area = with_notice(f, area, &ws, theme);
        if ws.projects.is_empty() {
            empty_hint(f, area, "no projects yet — press a to add one", theme);
            return;
        }
        let [left, right] =
            Layout::horizontal([Constraint::Percentage(45), Constraint::Percentage(55)])
                .areas(area);
        drop(ws);
        let env_names = self.env_names();
        let ws = self.ws.borrow();
        // The app id column: as wide as the longest shown, cut at
        // ID_MAX with `…`, then a gap before every other column.
        let id_w = ws
            .projects
            .iter()
            .flat_map(|p| p.apps.iter())
            .map(|a| crate::tui::text::width(&a.app_id).min(ID_MAX))
            .max()
            .unwrap_or(0);
        // Start-order numbers only when the set really starts in order
        // (a loaded profile, unchanged); a hand-checked set starts all
        // at once.
        let ordered = self.loaded.is_some();
        let items: Vec<ListItem> = self
            .rows()
            .iter()
            .map(|row| match *row {
                Row::Env => ListItem::new(Line::from(vec![
                    Span::styled("env   ", Style::default().fg(theme.muted)),
                    Span::styled(
                        self.env.clone(),
                        Style::default().add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!("   Space cycles {}", env_names.join(" → ")),
                        Style::default().fg(theme.muted),
                    ),
                ])),
                Row::Mode => ListItem::new(Line::from(vec![
                    Span::styled("mode  ", Style::default().fg(theme.muted)),
                    Span::styled(
                        self.mode.to_string(),
                        Style::default().add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        "   Space cycles run → debug → test",
                        Style::default().fg(theme.muted),
                    ),
                ])),
                Row::Profile(i) => {
                    let p = &self.profiles[i];
                    let on = self.loaded.as_deref() == Some(p.name.as_str());
                    ListItem::new(Line::from(vec![
                        Span::styled(
                            if on { "▸ " } else { "  " },
                            Style::default().fg(theme.accent),
                        ),
                        Span::styled(
                            format!("{:<16}", crate::tui::text::truncate(&p.name, 16)),
                            Style::default()
                                .fg(theme.accent)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(
                            format!(
                                "  {:<6} {:<6} {} app(s)",
                                p.env_name(),
                                p.mode.to_string(),
                                p.apps.len()
                            ),
                            Style::default().fg(theme.muted),
                        ),
                    ]))
                }
                Row::Project(pi) => {
                    let p = &ws.projects[pi];
                    let on = (0..p.apps.len()).filter(|ai| self.is_on(p, *ai)).count();
                    ListItem::new(Line::from(vec![
                        Span::styled(
                            if on == p.apps.len() && on > 0 {
                                "[x] "
                            } else if on > 0 {
                                "[-] "
                            } else {
                                "[ ] "
                            },
                            Style::default().fg(if on > 0 { theme.ok } else { theme.muted }),
                        ),
                        Span::styled(
                            p.slug.clone(),
                            Style::default()
                                .fg(theme.accent)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(
                            format!("  {on} of {}", p.apps.len()),
                            Style::default().fg(theme.muted),
                        ),
                    ]))
                }
                Row::App(pi, ai) => {
                    let p = &ws.projects[pi];
                    let a = &p.apps[ai];
                    let at = self.position(p, ai);
                    let on = at.is_some();
                    let id = crate::tui::text::truncate(&a.app_id, ID_MAX);
                    let pad = id_w.saturating_sub(crate::tui::text::width(&id));
                    ListItem::new(Line::from(vec![
                        // The set's start order, only when it starts in
                        // order.
                        Span::styled(
                            match at {
                                Some(i) if ordered && i < 99 => format!("{:>2}", i + 1),
                                _ => "  ".to_string(),
                            },
                            Style::default().fg(theme.muted),
                        ),
                        Span::styled(
                            if on { "[x] " } else { "[ ] " },
                            Style::default().fg(if on { theme.ok } else { theme.muted }),
                        ),
                        Span::styled(
                            format!("{id}{}  ", " ".repeat(pad)),
                            Style::default().add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(
                            format!("{:<7} {:<8} ", a.kind.to_string(), a.role.to_string()),
                            Style::default().fg(theme.muted),
                        ),
                        Span::raw(match (&a.port_key, a.default_port) {
                            (Some(k), Some(v)) => format!("{k}={v}"),
                            (Some(k), None) => k.clone(),
                            _ => String::new(),
                        }),
                        Span::styled(
                            if a.enabled { "" } else { "  (disabled)" },
                            Style::default().fg(theme.muted),
                        ),
                    ]))
                }
            })
            .collect();
        let mut st = ListState::default().with_selected(Some(self.cursor));
        f.render_stateful_widget(
            List::new(items)
                .highlight_style(Style::default().bg(theme.selection))
                .block(
                    Block::bordered()
                        .title(match &self.loaded {
                            Some(n) => format!(" pick apps — profile {n} "),
                            None if self.profiles.is_empty() => {
                                " pick apps (p saves the set as a profile) ".to_string()
                            }
                            None => " pick apps ".to_string(),
                        })
                        .border_style(Style::default().fg(theme.muted)),
                ),
            left,
            &mut st,
        );

        let mut lines = vec![
            Line::from(Span::styled(LEGEND, Style::default().fg(theme.muted))),
            Line::from(""),
        ];
        if self.mode == Mode::Debug {
            let roots: Vec<String> = ws
                .projects
                .iter()
                .filter(|p| self.is_on_any(p))
                .map(|p| p.root.join(".vscode/launch.json").display().to_string())
                .collect();
            lines.push(Line::from(Span::styled(
                "debug: apps start with their debugger listening; attach from the editor",
                Style::default().fg(theme.muted),
            )));
            for r in roots {
                lines.push(Line::from(Span::styled(
                    format!("  {r}"),
                    Style::default().fg(theme.muted),
                )));
            }
            lines.push(Line::from(Span::styled(
                "  w writes the attach entries now; a debug run rewrites them with pids",
                Style::default().fg(theme.muted),
            )));
            lines.push(Line::from(""));
        }
        match &self.checked {
            None => lines.push(Line::from(Span::styled(
                "Enter runs pre-flight on the checked apps",
                Style::default().fg(theme.muted),
            ))),
            Some((plan, findings)) => {
                let projects = plan.projects();
                lines.push(Line::from(Span::styled(
                    format!(
                        "plan: {} app(s), {} {}{}",
                        plan.apps.len(),
                        plan.env_label(),
                        plan.mode,
                        if projects.len() > 1 {
                            format!(" across {} projects", projects.len())
                        } else {
                            String::new()
                        }
                    ),
                    Style::default().add_modifier(Modifier::BOLD),
                )));
                let id_w = plan
                    .apps
                    .iter()
                    .map(|a| crate::tui::text::width(&a.app_id).min(ID_MAX))
                    .max()
                    .unwrap_or(0)
                    + 2;
                for a in &plan.apps {
                    let id = crate::tui::text::truncate(&a.app_id, ID_MAX);
                    let pad = id_w.saturating_sub(crate::tui::text::width(&id));
                    lines.push(Line::from(vec![
                        Span::styled(format!("  {id}{}", " ".repeat(pad)), Style::default()),
                        Span::styled(
                            format!(
                                "{}{} ",
                                a.port.map(|p| format!(":{p} ")).unwrap_or_default(),
                                a.debug_port.map(|p| format!("dbg:{p}")).unwrap_or_default()
                            ),
                            Style::default().fg(theme.muted),
                        ),
                        Span::styled(a.argv.join(" "), Style::default().fg(theme.muted)),
                    ]));
                }
                lines.push(Line::from(""));
                if findings.is_empty() {
                    lines.push(Line::from(Span::styled(
                        "pre-flight: clean",
                        Style::default().fg(theme.ok),
                    )));
                }
                let fw = findings
                    .iter()
                    .map(|x| {
                        crate::tui::text::width(x.app_id.as_deref().unwrap_or_default()).min(ID_MAX)
                    })
                    .max()
                    .unwrap_or(0);
                for x in findings {
                    let (tag, color) = match x.level {
                        preflight::Level::Error => ("error", theme.error),
                        preflight::Level::Warn => ("warn ", theme.warn),
                        preflight::Level::Info => ("info ", theme.muted),
                    };
                    let id =
                        crate::tui::text::truncate(x.app_id.as_deref().unwrap_or_default(), ID_MAX);
                    let pad = fw.saturating_sub(crate::tui::text::width(&id));
                    lines.push(Line::from(vec![
                        Span::styled(format!("{tag} "), Style::default().fg(color)),
                        Span::styled(
                            format!("{id}{}  ", " ".repeat(pad)),
                            Style::default().add_modifier(Modifier::BOLD),
                        ),
                        Span::raw(x.text.clone()),
                    ]));
                }
            }
        }
        f.render_widget(
            Paragraph::new(lines).wrap(Wrap { trim: false }).block(
                Block::bordered()
                    .title(" launch ")
                    .border_style(Style::default().fg(theme.muted)),
            ),
            right,
        );
    }

    fn on_key(&mut self, key: KeyEvent) -> KeyOutcome<Msg> {
        self.sync();
        if !plain(&key) {
            return KeyOutcome::Pass;
        }
        let rows = self.rows();
        let n = rows.len();
        if let Some(nv) = nav(&key) {
            return match nv {
                // Left leaves for the sidebar; Right has nothing to enter.
                Nav::Left | Nav::Right => KeyOutcome::Pass,
                nv => {
                    if let Some(c) = step(self.cursor, n, nv) {
                        self.cursor = c;
                    }
                    KeyOutcome::Consumed
                }
            };
        }
        match key.code {
            KeyCode::Char(' ') if n > 0 => {
                let row = rows[self.cursor.min(n - 1)];
                self.toggle_row(row);
            }
            KeyCode::Char('a') => {
                let ws = self.ws.borrow();
                let all: Vec<(String, String)> = ws
                    .projects
                    .iter()
                    .flat_map(|p| {
                        p.apps
                            .iter()
                            .map(move |a| (p.slug.clone(), a.app_id.clone()))
                    })
                    .collect();
                drop(ws);
                if all.iter().all(|k| self.selected.contains(k)) {
                    self.selected.clear();
                } else {
                    for k in all {
                        self.check(k);
                    }
                }
                self.loaded = None;
                self.checked = None;
            }
            KeyCode::Enter
                if n > 0
                    && matches!(
                        rows[self.cursor.min(n - 1)],
                        Row::Env | Row::Mode | Row::Profile(_)
                    ) =>
            {
                self.toggle_row(rows[self.cursor.min(n - 1)]);
            }
            KeyCode::Char('p') => return self.save_profile_prompt(),
            KeyCode::Char('d') if n > 0 => {
                let Row::Profile(i) = rows[self.cursor.min(n - 1)] else {
                    self.ws
                        .borrow_mut()
                        .notice("d deletes a profile: move onto one first");
                    return KeyOutcome::Consumed;
                };
                let name = self.profiles[i].name.clone();
                let tx = self.tx.clone();
                return KeyOutcome::Overlay(Box::new(Confirm::new(
                    "delete profile",
                    format!("Delete the run profile `{name}`? The apps and projects stay."),
                    true,
                    tx,
                    move |yes| Some(Msg::Confirm(ConfirmId::DeleteProfile(name.clone()), yes)),
                )));
            }
            KeyCode::Enter => {
                if self
                    .checked
                    .as_ref()
                    .is_some_and(|(_, f)| !preflight::has_errors(f))
                {
                    return self.start();
                }
                self.preflight();
            }
            KeyCode::Char('w') => self.write_launch_json(),
            KeyCode::Char('!') => {
                if self.checked.is_none() {
                    self.preflight();
                }
                return self.start();
            }
            _ => return KeyOutcome::Pass,
        }
        KeyOutcome::Consumed
    }

    fn on_msg(&mut self, msg: &Msg) -> bool {
        match msg {
            Msg::Reload => {
                self.checked = None;
                self.profiles_loaded = false;
                true
            }
            Msg::Prompt(PromptId::ProfileName, Some(name)) if !name.trim().is_empty() => {
                self.save_profile(name);
                true
            }
            Msg::Confirm(ConfirmId::DeleteProfile(name), true) => {
                {
                    let mut ws = self.ws.borrow_mut();
                    match ws.db.delete_profile(name) {
                        Ok(true) => ws.notice(format!("profile {name} deleted")),
                        Ok(false) => ws.notice(format!("no profile {name}")),
                        Err(e) => ws.error(e.to_string()),
                    }
                }
                if self.loaded.as_deref() == Some(name.as_str()) {
                    self.loaded = None;
                }
                self.profiles.retain(|p| &p.name != name);
                self.profiles_loaded = false;
                let n = self.rows().len();
                self.cursor = self.cursor.min(n.saturating_sub(1));
                true
            }
            _ => false,
        }
    }
}
