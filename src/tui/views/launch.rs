//! The launch picker (the Run tab before a run): the apps of every
//! project in one list, env, mode; pre-flight; start. Apps from several
//! projects start as one set and go down as one.

use std::collections::{HashMap, HashSet};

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
    model::{DebugKind, EnvName, Mode, Project},
    tui::{
        app::{KeyOutcome, View},
        event::UiSender,
        msg::Msg,
        theme::Theme,
        widgets::plain,
        workspace::Shared,
    },
};

use super::{Nav, empty_hint, nav, step, with_notice};

/// One row of the picker: the env and the mode first (Space cycles
/// them), then every project with its apps (Space checks them).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    Env,
    Mode,
    Project(usize),
    App(usize, usize),
}

pub struct LaunchView {
    ws: Shared,
    #[allow(dead_code)]
    tx: UiSender<Msg>,
    /// `(project slug, app id)` pairs that are checked; keyed, so a
    /// reload or a rename does not lose them.
    selected: HashSet<(String, String)>,
    /// The first sync checks the selected project's enabled apps.
    seeded: bool,
    /// The project the cursor last followed from the sidebar.
    followed: Option<String>,
    cursor: usize,
    env: EnvName,
    mode: Mode,
    checked: Option<(LaunchPlan, Vec<preflight::Finding>)>,
}

impl LaunchView {
    pub fn new(ws: Shared, tx: UiSender<Msg>) -> Self {
        Self {
            ws,
            tx,
            selected: HashSet::new(),
            seeded: false,
            followed: None,
            cursor: 0,
            env: EnvName::Local,
            mode: Mode::Run,
            checked: None,
        }
    }

    /// Env, mode, then every project with its apps, top to bottom.
    fn rows(&self) -> Vec<Row> {
        let ws = self.ws.borrow();
        let mut rows = vec![Row::Env, Row::Mode];
        for (pi, p) in ws.projects.iter().enumerate() {
            rows.push(Row::Project(pi));
            rows.extend((0..p.apps.len()).map(|ai| Row::App(pi, ai)));
        }
        rows
    }

    /// Seed the selection once, and follow the sidebar's project with
    /// the cursor.
    fn sync(&mut self) {
        let ws = self.ws.borrow();
        let Some(p) = ws.project() else {
            return;
        };
        if !self.seeded {
            self.seeded = true;
            for a in p.apps.iter().filter(|a| a.enabled) {
                self.selected.insert((p.slug.clone(), a.app_id.clone()));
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
        self.selected
            .contains(&(p.slug.clone(), p.apps[ai].app_id.clone()))
    }

    fn is_on_any(&self, p: &Project) -> bool {
        (0..p.apps.len()).any(|ai| self.is_on(p, ai))
    }

    fn set(&mut self, p: &Project, ai: usize, on: bool) {
        let k = (p.slug.clone(), p.apps[ai].app_id.clone());
        if on {
            self.selected.insert(k);
        } else {
            self.selected.remove(&k);
        }
    }

    fn toggle_row(&mut self, row: Row) {
        let ws = self.ws.borrow();
        match row {
            Row::Env => {
                drop(ws);
                let i = EnvName::ALL
                    .iter()
                    .position(|e| *e == self.env)
                    .unwrap_or(0);
                self.env = EnvName::ALL[(i + 1) % EnvName::ALL.len()];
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
            }
            Row::Project(pi) => {
                let p = ws.projects[pi].clone();
                drop(ws);
                let all = (0..p.apps.len()).all(|ai| self.is_on(&p, ai));
                for ai in 0..p.apps.len() {
                    self.set(&p, ai, !all);
                }
            }
        }
        self.checked = None;
    }

    /// The checked apps per project, in project order (projects with
    /// nothing checked left out).
    fn selection(&self) -> Vec<(Project, Vec<String>)> {
        let ws = self.ws.borrow();
        ws.projects
            .iter()
            .filter_map(|p| {
                let ids: Vec<String> = p
                    .apps
                    .iter()
                    .filter(|a| self.selected.contains(&(p.slug.clone(), a.app_id.clone())))
                    .map(|a| a.app_id.clone())
                    .collect();
                (!ids.is_empty()).then(|| (p.clone(), ids))
            })
            .collect()
    }

    fn preflight(&mut self) {
        let selection = self.selection();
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
        match plan::build_many(&ws.db, &cfg, &sel, self.env, self.mode, &ports::is_free) {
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
        let result = plan::build_many(&ws.db, &cfg, &sel, self.env, Mode::Debug, &ports::is_free)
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
        if ws.run.as_ref().is_some_and(|r| r.is_active()) {
            ws.error("a run is active — stop it in the Run view first");
            return KeyOutcome::Consumed;
        }
        if ws.engine.is_none() {
            ws.error("the launch engine is not running");
            return KeyOutcome::Consumed;
        }
        let cfg = ws.cfg.clone();
        let state = RunState::new(
            plan.project_slug.clone(),
            plan.env,
            plan.mode,
            cfg.log_lines_per_app,
        );
        ws.last_plan = Some(plan.clone());
        let n = plan.apps.len();
        if let Some(engine) = &ws.engine {
            engine.launch(plan, cfg);
        }
        ws.run = Some(state);
        ws.notice(format!(
            "launching {n} app(s) ({}, {})",
            self.env, self.mode
        ));
        KeyOutcome::Goto(super::RUN)
    }
}

impl View<Msg> for LaunchView {
    fn title(&self) -> &str {
        "launch"
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("Space", "check / cycle"),
            ("a", "all / none"),
            ("Enter", "pre-flight, then start"),
            ("!", "start despite warnings"),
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
        let items: Vec<ListItem> = self
            .rows()
            .iter()
            .map(|row| match *row {
                Row::Env => ListItem::new(Line::from(vec![
                    Span::styled("env   ", Style::default().fg(theme.muted)),
                    Span::styled(
                        self.env.to_string(),
                        Style::default().add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        "   Space cycles local → dev → qa → prod",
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
                    let on = self.is_on(p, ai);
                    ListItem::new(Line::from(vec![
                        Span::raw("  "),
                        Span::styled(
                            if on { "[x] " } else { "[ ] " },
                            Style::default().fg(if on { theme.ok } else { theme.muted }),
                        ),
                        Span::styled(
                            format!("{:<16}", a.app_id),
                            Style::default().add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(
                            format!("{:<8}{:<8}", a.kind.to_string(), a.role.to_string()),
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
                        .title(" pick apps ")
                        .border_style(Style::default().fg(theme.muted)),
                ),
            left,
            &mut st,
        );

        let mut lines = Vec::new();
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
                        plan.env,
                        plan.mode,
                        if projects.len() > 1 {
                            format!(" across {} projects", projects.len())
                        } else {
                            String::new()
                        }
                    ),
                    Style::default().add_modifier(Modifier::BOLD),
                )));
                let id_w = plan.apps.iter().map(|a| a.app_id.len()).max().unwrap_or(0) + 2;
                for a in &plan.apps {
                    lines.push(Line::from(vec![
                        Span::styled(format!("  {:<id_w$}", a.app_id), Style::default()),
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
                for x in findings {
                    let (tag, color) = match x.level {
                        preflight::Level::Error => ("error", theme.error),
                        preflight::Level::Warn => ("warn ", theme.warn),
                    };
                    lines.push(Line::from(vec![
                        Span::styled(format!("{tag} "), Style::default().fg(color)),
                        Span::styled(
                            format!("{:<12}", x.app_id.clone().unwrap_or_default()),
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
                    self.selected.extend(all);
                }
                self.checked = None;
            }
            KeyCode::Enter
                if n > 0 && matches!(rows[self.cursor.min(n - 1)], Row::Env | Row::Mode) =>
            {
                self.toggle_row(rows[self.cursor.min(n - 1)]);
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
        if matches!(msg, Msg::Reload) {
            self.checked = None;
            return true;
        }
        false
    }
}
