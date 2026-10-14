//! The launch picker (the Run tab before a run): apps, env, mode;
//! pre-flight; start.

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
    model::{EnvName, Mode},
    tui::{
        app::{KeyOutcome, View},
        event::UiSender,
        msg::Msg,
        theme::Theme,
        widgets::plain,
        workspace::Shared,
    },
};

use super::{empty_hint, with_notice};

pub struct LaunchView {
    ws: Shared,
    #[allow(dead_code)]
    tx: UiSender<Msg>,
    /// Which project the selection belongs to.
    for_slug: Option<String>,
    selected: Vec<bool>,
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
            for_slug: None,
            selected: Vec::new(),
            cursor: 0,
            env: EnvName::Local,
            mode: Mode::Run,
            checked: None,
        }
    }

    /// Reset the selection when the project changed.
    fn sync(&mut self) {
        let ws = self.ws.borrow();
        let Some(p) = ws.project() else {
            self.for_slug = None;
            self.selected.clear();
            return;
        };
        if self.for_slug.as_deref() != Some(&p.slug) || self.selected.len() != p.apps.len() {
            self.for_slug = Some(p.slug.clone());
            self.selected = p.apps.iter().map(|a| a.enabled).collect();
            self.cursor = 0;
            self.checked = None;
        }
    }

    fn app_ids(&self) -> Vec<String> {
        let ws = self.ws.borrow();
        let Some(p) = ws.project() else {
            return Vec::new();
        };
        p.apps
            .iter()
            .zip(&self.selected)
            .filter(|(_, on)| **on)
            .map(|(a, _)| a.app_id.clone())
            .collect()
    }

    fn preflight(&mut self) {
        let ids = self.app_ids();
        let mut ws = self.ws.borrow_mut();
        let Some(p) = ws.project().cloned() else {
            return;
        };
        if ids.is_empty() {
            ws.error("no apps selected");
            return;
        }
        let cfg = ws.cfg.clone();
        match plan::build(&ws.db, &cfg, &p, self.env, self.mode, &ids, &ports::is_free) {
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
            ("Space", "select"),
            ("a", "all/none"),
            ("1-4", "env"),
            ("m", "mode"),
            ("J/K", "project"),
            ("Enter", "pre-flight / start"),
            ("!", "start despite warnings"),
        ]
    }

    fn render(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        self.sync();
        let ws = self.ws.borrow();
        let area = with_notice(f, area, &ws, theme);
        let Some(p) = ws.project() else {
            empty_hint(f, area, "no projects yet — press a to add one", theme);
            return;
        };
        let [left, right] =
            Layout::horizontal([Constraint::Percentage(45), Constraint::Percentage(55)])
                .areas(area);
        let items: Vec<ListItem> = p
            .apps
            .iter()
            .zip(&self.selected)
            .map(|(a, on)| {
                ListItem::new(Line::from(vec![
                    Span::styled(
                        if *on { "[x] " } else { "[ ] " },
                        Style::default().fg(if *on { theme.ok } else { theme.muted }),
                    ),
                    Span::styled(
                        format!("{:<18}", a.app_id),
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

        let mut lines = vec![
            Line::from(vec![
                Span::styled("env   ", Style::default().fg(theme.muted)),
                Span::from(
                    EnvName::ALL
                        .iter()
                        .enumerate()
                        .map(|(i, e)| {
                            if *e == self.env {
                                format!("[{} {}]", i + 1, e)
                            } else {
                                format!(" {} {} ", i + 1, e)
                            }
                        })
                        .collect::<Vec<_>>()
                        .join(" "),
                ),
            ]),
            Line::from(vec![
                Span::styled("mode  ", Style::default().fg(theme.muted)),
                Span::styled(
                    self.mode.to_string(),
                    Style::default().add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    "  (m cycles run → debug → test)",
                    Style::default().fg(theme.muted),
                ),
            ]),
            Line::from(""),
        ];
        match &self.checked {
            None => lines.push(Line::from(Span::styled(
                "Enter runs pre-flight on the selected apps",
                Style::default().fg(theme.muted),
            ))),
            Some((plan, findings)) => {
                lines.push(Line::from(Span::styled(
                    format!(
                        "plan: {} app(s), {} {}",
                        plan.apps.len(),
                        plan.env,
                        plan.mode
                    ),
                    Style::default().add_modifier(Modifier::BOLD),
                )));
                for a in &plan.apps {
                    lines.push(Line::from(vec![
                        Span::styled(format!("  {:<16}", a.app_id), Style::default()),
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
        let n = self.selected.len();
        match key.code {
            KeyCode::Char('j') | KeyCode::Down if n > 0 => {
                self.cursor = (self.cursor + 1).min(n - 1)
            }
            KeyCode::Char('k') | KeyCode::Up => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Char(' ') if n > 0 => {
                self.selected[self.cursor] = !self.selected[self.cursor];
                self.checked = None;
            }
            KeyCode::Char('a') => {
                let all = self.selected.iter().all(|s| *s);
                self.selected.iter_mut().for_each(|s| *s = !all);
                self.checked = None;
            }
            KeyCode::Char(c @ '1'..='4') => {
                self.env = EnvName::ALL[(c as u8 - b'1') as usize];
                self.checked = None;
            }
            KeyCode::Char('m') => {
                self.mode = match self.mode {
                    Mode::Run => Mode::Debug,
                    Mode::Debug => Mode::Test,
                    Mode::Test => Mode::Run,
                };
                self.checked = None;
            }
            KeyCode::Char('J') => {
                let mut ws = self.ws.borrow_mut();
                let i = ws.sel_project + 1;
                ws.select_project(i);
            }
            KeyCode::Char('K') => {
                let mut ws = self.ws.borrow_mut();
                let i = ws.sel_project.saturating_sub(1);
                ws.select_project(i);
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
