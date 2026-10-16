//! Debug tab: everything about attaching a debugger to the selected
//! project, in one place — the editor, the debug ports, the selected
//! app's debugger fields, and the `launch.json` entries issei writes
//! (`w` writes them now, before any run, so the editor is set up in
//! advance; a debug run rewrites them with live pids).

use std::collections::HashMap;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Paragraph},
};

use crate::{
    launch::{plan, ports},
    model::{DebugKind, EnvName, Mode},
    tui::{
        app::{KeyOutcome, View},
        event::UiSender,
        msg::{Msg, PromptId},
        theme::Theme,
        widgets::{Prompt, plain},
        workspace::Shared,
    },
};

use super::{
    empty_hint, open_editor,
    project_detail::{APP_FIELDS, FIELDS as APP_FIELD_LIST},
    settings::{FIELDS as SETTING_LIST, Kind, bool_of, field_index},
    with_notice,
};

/// A line of the tab; `Setting`, `AppField` and `Env` take the cursor.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Row {
    Header(&'static str),
    Setting(usize),
    AppField(usize),
    /// The env the launch.json entries are for; Enter cycles it.
    Env,
    Info(String),
    Blank,
}

const EDITOR_SETTINGS: &[&str] = &[
    "editor command",
    "editor args",
    "open editor on debug",
    "editor is a terminal app",
];
const PORT_SETTINGS: &[&str] = &[
    "node debug port base",
    "python debug port base",
    "debug port span",
    "rust launch fallback",
];

pub struct DebugView {
    ws: Shared,
    tx: UiSender<Msg>,
    /// Index into the editable rows.
    cursor: usize,
    /// The env the launch.json preview (and `w`) is for.
    env: EnvName,
}

impl DebugView {
    pub fn new(ws: Shared, tx: UiSender<Msg>) -> Self {
        Self {
            ws,
            tx,
            cursor: 0,
            env: EnvName::Local,
        }
    }

    fn rows(&self) -> Vec<Row> {
        let ws = self.ws.borrow();
        let mut rows = vec![Row::Header("editor")];
        rows.extend(EDITOR_SETTINGS.iter().map(|l| Row::Setting(field_index(l))));
        rows.push(Row::Blank);
        rows.push(Row::Header("debug ports"));
        rows.extend(PORT_SETTINGS.iter().map(|l| Row::Setting(field_index(l))));
        rows.push(Row::Blank);
        if let Some(a) = ws.app() {
            rows.push(Row::Header("app"));
            rows.push(Row::Info(format!("{}  ({}, {})", a.app_id, a.kind, a.role)));
            rows.extend((APP_FIELDS..APP_FIELD_LIST.len()).map(Row::AppField));
            rows.push(Row::Blank);
        }
        if let Some(p) = ws.project() {
            rows.push(Row::Header("launch.json"));
            rows.push(Row::Info(format!(
                "{}  (w writes it now)",
                p.root.join(".vscode/launch.json").display()
            )));
            rows.push(Row::Env);
            let mut names = Vec::new();
            for a in p.apps.iter().filter(|a| a.enabled) {
                let what = match a.debug_kind {
                    DebugKind::Node => "node attach by port",
                    DebugKind::Debugpy => "debugpy attach by port",
                    DebugKind::Lldb => "lldb attach by pid",
                    DebugKind::None => continue,
                };
                names.push(a.app_id.clone());
                rows.push(Row::Info(format!(
                    "  {}{} ({})   {what}",
                    crate::debug::launch_json::PREFIX,
                    a.app_id,
                    self.env
                )));
            }
            if names.len() > 1 {
                rows.push(Row::Info(format!(
                    "  {}all ({})   compound of the above",
                    crate::debug::launch_json::PREFIX,
                    self.env
                )));
            }
            if names.is_empty() {
                rows.push(Row::Info(
                    "  (no enabled app has a debug kind; set one above)".into(),
                ));
            }
        }
        rows
    }

    fn editable(&self) -> Vec<Row> {
        self.rows()
            .into_iter()
            .filter(|r| matches!(r, Row::Setting(_) | Row::AppField(_) | Row::Env))
            .collect()
    }

    fn edit(&mut self) -> KeyOutcome<Msg> {
        let Some(row) = self.editable().get(self.cursor).cloned() else {
            return KeyOutcome::Consumed;
        };
        match row {
            Row::Env => {
                let i = EnvName::ALL
                    .iter()
                    .position(|e| *e == self.env)
                    .unwrap_or(0);
                self.env = EnvName::ALL[(i + 1) % EnvName::ALL.len()];
                KeyOutcome::Consumed
            }
            Row::Setting(i) => {
                let fld = &SETTING_LIST[i];
                let current = (fld.get)(&self.ws.borrow().cfg);
                if matches!(fld.kind, Kind::Bool) {
                    let next = (!bool_of(&current)).to_string();
                    // The Settings tab owns saving; it sees every message.
                    self.tx.app(Msg::Prompt(PromptId::Setting(i), Some(next)));
                    return KeyOutcome::Consumed;
                }
                let tx = self.tx.clone();
                KeyOutcome::Overlay(Box::new(
                    Prompt::new(fld.label, current, tx, move |v| {
                        Some(Msg::Prompt(PromptId::Setting(i), v))
                    })
                    .hint(fld.help),
                ))
            }
            Row::AppField(i) => {
                let fld = APP_FIELD_LIST[i];
                let Some(app) = self.ws.borrow().app().cloned() else {
                    return KeyOutcome::Consumed;
                };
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
            _ => KeyOutcome::Consumed,
        }
    }

    /// Write the attach entries for every enabled app now (no pids:
    /// lldb entries ask the editor to pick the process).
    fn write_launch_json(&mut self) {
        let mut ws = self.ws.borrow_mut();
        let Some(p) = ws.project().cloned() else {
            return;
        };
        let ids: Vec<String> = p
            .apps
            .iter()
            .filter(|a| a.enabled && a.debug_kind != DebugKind::None)
            .map(|a| a.app_id.clone())
            .collect();
        if ids.is_empty() {
            ws.error("no enabled app has a debug kind");
            return;
        }
        let cfg = ws.cfg.clone();
        let result = plan::build(
            &ws.db,
            &cfg,
            &p,
            self.env,
            Mode::Debug,
            &ids,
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
                "wrote {} entr{} to {}",
                ids.len(),
                if ids.len() == 1 { "y" } else { "ies" },
                path.display()
            )),
            Err(e) => ws.error(e.to_string()),
        }
    }
}

impl View<Msg> for DebugView {
    fn title(&self) -> &str {
        "debug"
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("j/k", "move"),
            ("e / Enter", "edit / toggle"),
            ("w", "write launch.json"),
            ("o", "open editor"),
        ]
    }

    fn render(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let ws = self.ws.borrow();
        let area = with_notice(f, area, &ws, theme);
        let Some(p) = ws.project() else {
            empty_hint(f, area, "no projects yet — press a to add one", theme);
            return;
        };
        let block = Block::bordered()
            .title(format!(" {} — debug ", p.slug))
            .border_style(Style::default().fg(theme.muted));
        let inner = block.inner(area);
        f.render_widget(block, area);
        drop(ws);
        let ws = self.ws.borrow();
        let mut edit_i = 0;
        let mut cursor_line = 0;
        let lines: Vec<Line> = self
            .rows()
            .iter()
            .enumerate()
            .map(|(li, r)| match r {
                Row::Header(h) => Line::from(Span::styled(
                    h.to_string(),
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                )),
                Row::Blank => Line::from(""),
                Row::Info(s) => {
                    Line::from(Span::styled(s.clone(), Style::default().fg(theme.muted)))
                }
                Row::Setting(i) => {
                    let sel = edit_i == self.cursor;
                    if sel {
                        cursor_line = li;
                    }
                    edit_i += 1;
                    let style = if sel {
                        Style::default().bg(theme.selection)
                    } else {
                        Style::default()
                    };
                    let fld = &SETTING_LIST[*i];
                    Line::from(vec![
                        Span::styled(format!("  {:>24}  ", fld.label), style.fg(theme.muted)),
                        Span::styled(
                            format!("{:<28}", (fld.get)(&ws.cfg)),
                            style.add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(format!("  {}", fld.help), style.fg(theme.muted)),
                    ])
                }
                Row::Env => {
                    let sel = edit_i == self.cursor;
                    if sel {
                        cursor_line = li;
                    }
                    edit_i += 1;
                    let style = if sel {
                        Style::default().bg(theme.selection)
                    } else {
                        Style::default()
                    };
                    Line::from(vec![
                        Span::styled(format!("  {:>24}  ", "env"), style.fg(theme.muted)),
                        Span::styled(
                            format!("{:<28}", self.env),
                            style.add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(
                            "  Enter cycles local → dev → qa → prod",
                            style.fg(theme.muted),
                        ),
                    ])
                }
                Row::AppField(i) => {
                    let sel = edit_i == self.cursor;
                    if sel {
                        cursor_line = li;
                    }
                    edit_i += 1;
                    let style = if sel {
                        Style::default().bg(theme.selection)
                    } else {
                        Style::default()
                    };
                    let fld = APP_FIELD_LIST[*i];
                    let value = ws.app().map(|a| fld.get(a)).unwrap_or_default();
                    Line::from(vec![
                        Span::styled(format!("  {:>24}  ", fld.label()), style.fg(theme.muted)),
                        Span::styled(format!("{:<28}", value), style.add_modifier(Modifier::BOLD)),
                        Span::styled(format!("  {}", fld.hint()), style.fg(theme.muted)),
                    ])
                }
            })
            .collect();
        let scroll = cursor_line.saturating_sub(inner.height.saturating_sub(1) as usize) as u16;
        f.render_widget(Paragraph::new(lines).scroll((scroll, 0)), inner);
    }

    fn on_key(&mut self, key: KeyEvent) -> KeyOutcome<Msg> {
        if !plain(&key) {
            return KeyOutcome::Pass;
        }
        let n = self.editable().len();
        if let Some(nv) = super::nav(&key) {
            return match super::step(self.cursor, n, nv) {
                Some(c) => {
                    self.cursor = c;
                    KeyOutcome::Consumed
                }
                None => KeyOutcome::Pass,
            };
        }
        match key.code {
            KeyCode::Char('e') | KeyCode::Enter => return self.edit(),
            KeyCode::Char('w') => self.write_launch_json(),
            KeyCode::Char('o') => return open_editor(&self.ws),
            _ => return KeyOutcome::Pass,
        }
        KeyOutcome::Consumed
    }

    fn on_msg(&mut self, msg: &Msg) -> bool {
        matches!(msg, Msg::Reload)
    }
}
