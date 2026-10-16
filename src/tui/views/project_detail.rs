//! Apps tab: the selected project's apps and the selected app's
//! commands (its debugger fields live on the Debug tab).

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Cell, Paragraph, Row, Table, TableState},
};

use crate::{
    model::{App, AppKind, AppRole, DebugKind, shell_join, shell_split},
    tui::{
        app::{KeyOutcome, View},
        event::UiSender,
        msg::{Msg, PromptId},
        theme::Theme,
        widgets::{Prompt, plain},
        workspace::Shared,
    },
};

use super::{Nav, empty_hint, nav, step, with_notice};

/// The editable fields, in display order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Field {
    Name,
    Dir,
    Kind,
    Role,
    Enabled,
    Sample,
    EnvTarget,
    PortKey,
    DefaultPort,
    Run,
    Test,
    Debug,
    DebugPre,
    DebugKind,
    DebugProgram,
    RequiredKeys,
}

/// Every editable field; `PromptId::AppField(i)` indexes this. The
/// Apps tab shows the first [`APP_FIELDS`], the Debug tab the rest.
pub(crate) const FIELDS: [Field; 16] = [
    Field::Name,
    Field::Dir,
    Field::Kind,
    Field::Role,
    Field::Enabled,
    Field::Sample,
    Field::EnvTarget,
    Field::PortKey,
    Field::DefaultPort,
    Field::Run,
    Field::Test,
    Field::RequiredKeys,
    Field::Debug,
    Field::DebugPre,
    Field::DebugKind,
    Field::DebugProgram,
];

/// How many of [`FIELDS`] the Apps tab shows.
pub(crate) const APP_FIELDS: usize = 12;

impl Field {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Field::Name => "name",
            Field::Dir => "dir",
            Field::Kind => "kind",
            Field::Role => "role",
            Field::Enabled => "enabled",
            Field::Sample => "sample",
            Field::EnvTarget => "env target",
            Field::PortKey => "port key",
            Field::DefaultPort => "default port",
            Field::Run => "run",
            Field::Test => "test",
            Field::Debug => "debug",
            Field::DebugPre => "debug pre",
            Field::DebugKind => "debug kind",
            Field::DebugProgram => "debug program",
            Field::RequiredKeys => "required keys",
        }
    }

    pub(crate) fn get(self, a: &App) -> String {
        match self {
            Field::Name => a.name.clone(),
            Field::Dir => a.dir.display().to_string(),
            Field::Kind => a.kind.to_string(),
            Field::Role => a.role.to_string(),
            Field::Enabled => a.enabled.to_string(),
            Field::Sample => a
                .sample
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            Field::EnvTarget => a.env_target.display().to_string(),
            Field::PortKey => a.port_key.clone().unwrap_or_default(),
            Field::DefaultPort => a.default_port.map(|p| p.to_string()).unwrap_or_default(),
            Field::Run => shell_join(&a.run),
            Field::Test => shell_join(&a.test),
            Field::Debug => shell_join(&a.debug),
            Field::DebugPre => shell_join(&a.debug_pre),
            Field::DebugKind => a.debug_kind.to_string(),
            Field::DebugProgram => a.debug_program.clone().unwrap_or_default(),
            Field::RequiredKeys => a.required_keys.join(" "),
        }
    }

    /// Apply a typed value; an error names what was wrong.
    pub(crate) fn set(self, a: &mut App, v: &str) -> Result<(), String> {
        let v = v.trim();
        let opt = |s: &str| (!s.is_empty()).then(|| s.to_string());
        match self {
            Field::Name => a.name = v.to_string(),
            Field::Dir => a.dir = if v.is_empty() { ".".into() } else { v.into() },
            Field::Kind => a.kind = v.parse::<AppKind>()?,
            Field::Role => a.role = v.parse::<AppRole>()?,
            Field::Enabled => a.enabled = matches!(v, "true" | "yes" | "1" | "on"),
            Field::Sample => a.sample = opt(v).map(Into::into),
            Field::EnvTarget => {
                a.env_target = if v.is_empty() {
                    ".env".into()
                } else {
                    v.into()
                }
            }
            Field::PortKey => a.port_key = opt(v),
            Field::DefaultPort => {
                a.default_port = if v.is_empty() {
                    None
                } else {
                    Some(v.parse::<u16>().map_err(|e| format!("port: {e}"))?)
                }
            }
            Field::Run => a.run = shell_split(v),
            Field::Test => a.test = shell_split(v),
            Field::Debug => a.debug = shell_split(v),
            Field::DebugPre => a.debug_pre = shell_split(v),
            Field::DebugKind => a.debug_kind = v.parse::<DebugKind>()?,
            Field::DebugProgram => a.debug_program = opt(v),
            Field::RequiredKeys => {
                a.required_keys = v
                    .split([' ', ','])
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .collect()
            }
        }
        Ok(())
    }

    pub(crate) fn hint(self) -> &'static str {
        match self {
            Field::Kind => "node | python | rust | locust | custom",
            Field::Role => "service (opens a port) | task (exits 0)",
            Field::Enabled => "true | false",
            Field::Run | Field::Test | Field::Debug | Field::DebugPre => {
                "argv; placeholders {port} {debug_port} {env} {app_dir} {root} {target_dir}; leading KEY=value sets env"
            }
            Field::DebugKind => "node | debugpy | lldb | none",
            Field::RequiredKeys => "space-separated keys that must not be blank at launch",
            _ => "",
        }
    }
}

pub struct ProjectView {
    ws: Shared,
    tx: UiSender<Msg>,
    field: usize,
    /// `true`: the keyboard is on the fields pane (`l` from the table).
    fields_pane: bool,
}

impl ProjectView {
    pub fn new(ws: Shared, tx: UiSender<Msg>) -> Self {
        Self {
            ws,
            tx,
            field: 0,
            fields_pane: false,
        }
    }

    fn update_app(&mut self, f: impl FnOnce(&mut App) -> Result<(), String>) {
        let mut ws = self.ws.borrow_mut();
        let Some(mut app) = ws.app().cloned() else {
            return;
        };
        if let Err(e) = f(&mut app) {
            ws.error(e);
            return;
        }
        match ws.db.update_app(&app) {
            Ok(()) => {
                let _ = ws.reload();
                ws.notice(format!("saved {}", app.app_id));
                drop(ws);
                self.tx.app(Msg::Reload);
            }
            Err(e) => ws.error(e.to_string()),
        }
    }
}

impl View<Msg> for ProjectView {
    fn title(&self) -> &str {
        "apps"
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        if self.fields_pane {
            return vec![
                ("j/k", "field"),
                ("e / Enter", "edit field"),
                ("h", "back to the apps"),
            ];
        }
        vec![
            ("j/k", "app"),
            ("l", "its fields"),
            ("Enter", "env grid"),
            ("e", "edit field"),
            ("Space", "enable / disable"),
            ("v", "service / task"),
            ("r", "re-sync sample"),
        ]
    }

    fn render(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let ws = self.ws.borrow();
        let area = with_notice(f, area, &ws, theme);
        let Some(p) = ws.project() else {
            empty_hint(f, area, "no projects yet — press a to add one", theme);
            return;
        };
        let apps_h = (p.apps.len() as u16 + 3).min(area.height / 2).max(4);
        let [top, bottom] =
            Layout::vertical([Constraint::Length(apps_h), Constraint::Min(3)]).areas(area);
        let rows: Vec<Row> = p
            .apps
            .iter()
            .map(|a| {
                let dim = Style::default().fg(theme.muted);
                let base = if a.enabled { Style::default() } else { dim };
                Row::new(vec![
                    Cell::from(if a.enabled { "on" } else { "off" }).style(base),
                    Cell::from(a.app_id.clone()).style(base.add_modifier(Modifier::BOLD)),
                    Cell::from(a.kind.to_string()).style(base),
                    Cell::from(a.role.to_string()).style(base),
                    Cell::from(a.dir.display().to_string()).style(base),
                    Cell::from(match (&a.port_key, a.default_port) {
                        (Some(k), Some(v)) => format!("{k}={v}"),
                        (Some(k), None) => k.clone(),
                        _ => "-".into(),
                    })
                    .style(base),
                    Cell::from(shell_join(&a.run)).style(base),
                ])
            })
            .collect();
        let header = Row::new(["", "app", "kind", "role", "dir", "port", "run"]).style(
            Style::default()
                .fg(theme.muted)
                .add_modifier(Modifier::BOLD),
        );
        let table = Table::new(
            rows,
            [
                Constraint::Length(3),
                Constraint::Length(18),
                Constraint::Length(7),
                Constraint::Length(8),
                Constraint::Length(20),
                Constraint::Length(18),
                Constraint::Min(10),
            ],
        )
        .header(header)
        .row_highlight_style(if self.fields_pane {
            Style::default().fg(theme.accent)
        } else {
            Style::default().bg(theme.selection)
        })
        .block(
            Block::bordered()
                .title(format!(" {} — {} ", p.slug, p.root.display()))
                .border_style(Style::default().fg(theme.muted)),
        );
        let mut st = TableState::default().with_selected(Some(ws.sel_app));
        f.render_stateful_widget(table, top, &mut st);

        let Some(a) = ws.app() else {
            return;
        };
        let block = Block::bordered()
            .title(format!(" {} ", a.app_id))
            .border_style(Style::default().fg(if self.fields_pane {
                theme.accent
            } else {
                theme.muted
            }));
        let inner = block.inner(bottom);
        f.render_widget(block, bottom);
        let lines: Vec<Line> = FIELDS[..APP_FIELDS]
            .iter()
            .enumerate()
            .map(|(i, fld)| {
                let sel = i == self.field;
                let style = if sel && self.fields_pane {
                    Style::default().bg(theme.selection)
                } else if sel {
                    Style::default().fg(theme.accent)
                } else {
                    Style::default()
                };
                Line::from(vec![
                    Span::styled(format!("{:>14}  ", fld.label()), style.fg(theme.muted)),
                    Span::styled(fld.get(a), style),
                ])
            })
            .collect();
        let scroll = self
            .field
            .saturating_sub(inner.height.saturating_sub(1) as usize) as u16;
        f.render_widget(Paragraph::new(lines).scroll((scroll, 0)), inner);
    }

    fn on_key(&mut self, key: KeyEvent) -> KeyOutcome<Msg> {
        if !plain(&key) {
            return KeyOutcome::Pass;
        }
        if let Some(nv) = nav(&key) {
            match (nv, self.fields_pane) {
                (Nav::Right, false) => self.fields_pane = self.ws.borrow().app().is_some(),
                (Nav::Right, true) => {}
                (Nav::Left, true) => self.fields_pane = false,
                (Nav::Left, false) => return KeyOutcome::Pass,
                (nv, true) => {
                    if let Some(f) = step(self.field, APP_FIELDS, nv) {
                        self.field = f;
                    }
                }
                (nv, false) => {
                    let mut ws = self.ws.borrow_mut();
                    let n = ws.project().map(|p| p.apps.len()).unwrap_or(0);
                    if let Some(i) = step(ws.sel_app, n, nv) {
                        ws.select_app(i);
                    }
                }
            }
            return KeyOutcome::Consumed;
        }
        match key.code {
            KeyCode::Enter if !self.fields_pane => {
                if self.ws.borrow().app().is_some() {
                    KeyOutcome::Goto(super::ENV)
                } else {
                    KeyOutcome::Consumed
                }
            }
            KeyCode::Char('v') => {
                self.update_app(|a| {
                    a.role = match a.role {
                        AppRole::Service => AppRole::Task,
                        AppRole::Task => AppRole::Service,
                    };
                    Ok(())
                });
                KeyOutcome::Consumed
            }
            KeyCode::Char(' ') => {
                self.update_app(|a| {
                    a.enabled = !a.enabled;
                    Ok(())
                });
                KeyOutcome::Consumed
            }
            KeyCode::Char('r') => {
                let mut ws = self.ws.borrow_mut();
                let Some((root, app)) = ws.project().map(|p| p.root.clone()).zip(ws.app().cloned())
                else {
                    return KeyOutcome::Consumed;
                };
                let Some(sample) = &app.sample else {
                    ws.error(format!("{} has no sample", app.app_id));
                    return KeyOutcome::Consumed;
                };
                match std::fs::read_to_string(root.join(sample))
                    .map_err(|e| e.to_string())
                    .and_then(|t| {
                        crate::envops::resync(&ws.db, &app, &t).map_err(|e| e.to_string())
                    }) {
                    Ok(c) => ws.notice(format!(
                        "{}: re-synced from {}: {} added, {} refreshed",
                        app.app_id,
                        sample.display(),
                        c.added,
                        c.refreshed
                    )),
                    Err(e) => ws.error(e),
                }
                drop(ws);
                self.tx.app(Msg::Reload);
                KeyOutcome::Consumed
            }
            KeyCode::Char('e') | KeyCode::Enter => {
                let fld = FIELDS[self.field];
                let Some(app) = self.ws.borrow().app().cloned() else {
                    return KeyOutcome::Consumed;
                };
                let i = self.field;
                let tx = self.tx.clone();
                KeyOutcome::Overlay(Box::new(
                    Prompt::new(
                        format!("{}: {}", app.app_id, fld.label()),
                        fld.get(&app),
                        tx,
                        move |v| Some(Msg::Prompt(PromptId::AppField(i), v)),
                    )
                    .hint(fld.hint()),
                ))
            }
            _ => KeyOutcome::Pass,
        }
    }

    fn on_msg(&mut self, msg: &Msg) -> bool {
        match msg {
            Msg::Prompt(PromptId::AppField(i), Some(v)) => {
                let fld = FIELDS[*i];
                let v = v.clone();
                self.update_app(move |a| fld.set(a, &v));
                true
            }
            Msg::Reload => true,
            _ => false,
        }
    }
}
