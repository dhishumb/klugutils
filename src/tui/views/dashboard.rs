//! View 5: the running set — one row per app, the selected app's
//! output (or everything merged) beside it.

use std::collections::VecDeque;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, List, ListItem, ListState},
};

use crate::{
    launch::{AppStatus, Phase, RunEvent},
    model::{AppRole, DebugKind, Mode},
    tui::{
        app::{KeyOutcome, SuspendJob, View},
        event::{LogLine, UiSender},
        msg::{ConfirmId, Msg},
        theme::Theme,
        widgets::{Confirm, LogTail, LogTailState, plain},
        workspace::Shared,
    },
};

use super::{empty_hint, with_notice};

pub struct DashboardView {
    ws: Shared,
    tx: UiSender<Msg>,
    sel: usize,
    tail: LogTailState,
    merged: bool,
    filter_edit: Option<String>,
}

impl DashboardView {
    pub fn new(ws: Shared, tx: UiSender<Msg>) -> Self {
        Self {
            ws,
            tx,
            sel: 0,
            tail: LogTailState::default(),
            merged: false,
            filter_edit: None,
        }
    }

    fn open_editor(&mut self) -> KeyOutcome<Msg> {
        let ws = self.ws.borrow();
        let Some(root) = ws.project().map(|p| p.root.clone()) else {
            return KeyOutcome::Consumed;
        };
        let argv = ws.cfg.editor_argv(&root, &[]);
        let terminal = ws.cfg.editor.terminal;
        drop(ws);
        if terminal {
            let job: SuspendJob<Msg> = Box::new(move || Msg::EditorDone {
                files: Vec::new(),
                error: crate::debug::editor::run_foreground(&argv),
            });
            return KeyOutcome::Suspend(job);
        }
        let mut ws = self.ws.borrow_mut();
        match crate::debug::editor::open_detached(&argv) {
            Ok(()) => ws.notice(format!("opened {}", argv.join(" "))),
            Err(e) => ws.error(format!("editor: {e}")),
        }
        KeyOutcome::Consumed
    }

    fn attach_hint(&self) -> String {
        let ws = self.ws.borrow();
        let Some(run) = &ws.run else {
            return String::new();
        };
        let mut parts = Vec::new();
        for a in &run.apps {
            match (a.debug_port, a.pid) {
                (Some(p), _) => parts.push(format!("{} → 127.0.0.1:{p}", a.app_id)),
                (None, Some(pid)) if run.mode == Mode::Debug => {
                    parts.push(format!("{} → pid {pid}", a.app_id))
                }
                _ => {}
            }
        }
        if parts.is_empty() {
            "no debug listeners in this run".into()
        } else {
            format!(
                "attach: {}{}",
                parts.join(", "),
                run.launch_json
                    .as_ref()
                    .map(|p| format!(" ({})", p.display()))
                    .unwrap_or_default()
            )
        }
    }
}

fn glyph(s: &AppStatus) -> (&'static str, fn(&Theme) -> ratatui::style::Color) {
    match s {
        AppStatus::Pending => ("·", |t| t.muted),
        AppStatus::Building => ("⚙", |t| t.warn),
        AppStatus::Starting => ("…", |t| t.warn),
        AppStatus::Ready => ("●", |t| t.ok),
        AppStatus::Done => ("✓", |t| t.ok),
        AppStatus::Exited(_) => ("○", |t| t.muted),
        AppStatus::Failed(_) => ("✗", |t| t.error),
    }
}

impl View<Msg> for DashboardView {
    fn title(&self) -> &str {
        "run"
    }

    fn captures_input(&self) -> bool {
        self.filter_edit.is_some()
    }

    fn quit_guard(&self) -> Option<String> {
        let ws = self.ws.borrow();
        let run = ws.run.as_ref()?;
        if !run.is_active() {
            return None;
        }
        let n = run
            .apps
            .iter()
            .filter(|a| {
                matches!(
                    a.status,
                    AppStatus::Ready | AppStatus::Starting | AppStatus::Building
                )
            })
            .count();
        Some(format!(
            "Stop {n} running app(s), restore their .env files and quit?"
        ))
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        if self.filter_edit.is_some() {
            return vec![("Enter", "keep filter"), ("Esc", "clear")];
        }
        vec![
            ("j/k", "app"),
            ("J/K", "scroll"),
            ("G", "follow"),
            ("/", "filter"),
            ("a", "merged"),
            ("x", "stop all"),
            ("R", "relaunch"),
            ("o", "editor"),
            ("c", "attach info"),
        ]
    }

    fn render(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let ws = self.ws.borrow();
        let area = with_notice(f, area, &ws, theme);
        let Some(run) = &ws.run else {
            empty_hint(f, area, "nothing running — start a set in Launch", theme);
            return;
        };
        let [left, right] =
            Layout::horizontal([Constraint::Length(44), Constraint::Min(20)]).areas(area);
        let elapsed = crate::tui::text::human_duration(run.started.elapsed());
        let phase = match &run.phase {
            Phase::Starting => ("starting", theme.warn),
            Phase::Ready => ("all up", theme.ok),
            Phase::Failed(_) => ("failed", theme.error),
            Phase::Stopping => ("stopping", theme.warn),
            Phase::Stopped => ("stopped", theme.muted),
        };
        let items: Vec<ListItem> = run
            .apps
            .iter()
            .map(|a| {
                let (g, color) = glyph(&a.status);
                let detail = match &a.status {
                    AppStatus::Failed(r) | AppStatus::Exited(r) => r.clone(),
                    AppStatus::Ready => a
                        .ready_at
                        .map(|t| format!("up {}", crate::tui::text::human_duration(t.elapsed())))
                        .unwrap_or_default(),
                    _ => String::new(),
                };
                ListItem::new(vec![
                    Line::from(vec![
                        Span::styled(format!("{g} "), Style::default().fg(color(theme))),
                        Span::styled(
                            format!("{:<16}", a.app_id),
                            Style::default().add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(
                            format!(
                                "{}{}",
                                a.port.map(|p| format!(":{p} ")).unwrap_or_default(),
                                a.debug_port
                                    .map(|p| format!("dbg:{p} "))
                                    .unwrap_or_default()
                            ),
                            Style::default().fg(theme.muted),
                        ),
                        Span::styled(
                            a.pid.map(|p| format!("pid {p}")).unwrap_or_default(),
                            Style::default().fg(theme.muted),
                        ),
                    ]),
                    Line::from(Span::styled(
                        format!("  {}", crate::tui::text::truncate(&detail, 40)),
                        Style::default().fg(theme.muted),
                    )),
                ])
            })
            .collect();
        let mut st = ListState::default()
            .with_selected(Some(self.sel.min(run.apps.len().saturating_sub(1))));
        f.render_stateful_widget(
            List::new(items)
                .highlight_style(Style::default().bg(theme.selection))
                .block(
                    Block::bordered()
                        .title(Line::from(vec![
                            Span::raw(format!(" {} {} {} · ", run.project_slug, run.env, run.mode)),
                            Span::styled(
                                phase.0,
                                Style::default().fg(phase.1).add_modifier(Modifier::BOLD),
                            ),
                            Span::raw(format!(" · {elapsed} ")),
                        ]))
                        .border_style(Style::default().fg(theme.muted)),
                ),
            left,
            &mut st,
        );

        let merged: VecDeque<LogLine>;
        let (lines, title): (&VecDeque<LogLine>, String) = if self.merged || run.apps.is_empty() {
            let mut all: Vec<LogLine> = run
                .apps
                .iter()
                .flat_map(|a| a.logs.iter().cloned())
                .collect();
            all.sort_by_key(|l| l.at);
            merged = all.into_iter().collect();
            (&merged, " all apps ".to_string())
        } else {
            let a = &run.apps[self.sel.min(run.apps.len() - 1)];
            (&a.logs, format!(" {} ", a.app_id))
        };
        let title = match (&self.filter_edit, self.tail.filter()) {
            (Some(e), _) => format!("{title}/{e}▏ "),
            (None, Some(fl)) => format!("{title}/{fl} "),
            (None, None) if self.tail.following() => title,
            (None, None) => format!("{title}(G to follow) "),
        };
        let block = Block::bordered()
            .title(title)
            .border_style(Style::default().fg(theme.muted));
        let tail = LogTail::new(lines, *theme)
            .block(block)
            .show_target(self.merged);
        f.render_stateful_widget(tail, right, &mut self.tail);
        if let Some(r) = &run.last_reason
            && matches!(run.phase, Phase::Failed(_))
        {
            let rect = Rect::new(
                right.x + 2,
                right.y + right.height.saturating_sub(1),
                right.width.saturating_sub(4),
                1,
            );
            f.render_widget(
                ratatui::widgets::Paragraph::new(Line::from(Span::styled(
                    format!(
                        " {} ",
                        crate::tui::text::truncate(r, rect.width.saturating_sub(2) as usize)
                    ),
                    Style::default().fg(theme.error),
                ))),
                rect,
            );
        }
    }

    fn on_key(&mut self, key: KeyEvent) -> KeyOutcome<Msg> {
        if let Some(e) = &mut self.filter_edit {
            match key.code {
                KeyCode::Char(c) if plain(&key) => e.push(c),
                KeyCode::Backspace => {
                    e.pop();
                }
                KeyCode::Enter => {
                    self.filter_edit = None;
                    return KeyOutcome::Consumed;
                }
                KeyCode::Esc => {
                    self.filter_edit = None;
                    self.tail.set_filter(None);
                    return KeyOutcome::Consumed;
                }
                _ => return KeyOutcome::Consumed,
            }
            let f = e.clone();
            self.tail.set_filter(Some(f));
            return KeyOutcome::Consumed;
        }
        if !plain(&key) {
            return KeyOutcome::Pass;
        }
        let n = self
            .ws
            .borrow()
            .run
            .as_ref()
            .map(|r| r.apps.len())
            .unwrap_or(0);
        match key.code {
            KeyCode::Char('j') | KeyCode::Down if n > 0 => {
                self.sel = (self.sel + 1).min(n - 1);
                self.tail.follow();
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.sel = self.sel.saturating_sub(1);
                self.tail.follow();
            }
            KeyCode::Char('J') => {
                self.tail
                    .on_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
            }
            KeyCode::Char('K') => {
                self.tail
                    .on_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
            }
            KeyCode::PageUp
            | KeyCode::PageDown
            | KeyCode::Char('G')
            | KeyCode::Char('g')
            | KeyCode::Home
            | KeyCode::End => {
                self.tail.on_key(key);
            }
            KeyCode::Char('/') => {
                self.filter_edit = Some(self.tail.filter().unwrap_or_default().to_string())
            }
            KeyCode::Char('a') => self.merged = !self.merged,
            KeyCode::Char('x') => {
                let active = self.ws.borrow().run.as_ref().is_some_and(|r| r.is_active());
                if !active {
                    return KeyOutcome::Consumed;
                }
                let tx = self.tx.clone();
                return KeyOutcome::Overlay(Box::new(Confirm::new(
                    "stop",
                    "Stop every app in this run and restore the .env files?",
                    false,
                    tx,
                    |yes| Some(Msg::Confirm(ConfirmId::StopRun, yes)),
                )));
            }
            KeyCode::Char('R') => {
                let mut ws = self.ws.borrow_mut();
                if ws.run.as_ref().is_some_and(|r| r.is_active()) {
                    ws.error("still running — stop it first (x)");
                    return KeyOutcome::Consumed;
                }
                let Some(plan) = ws.last_plan.clone() else {
                    ws.error("nothing to relaunch");
                    return KeyOutcome::Consumed;
                };
                let Some(engine) = &ws.engine else {
                    ws.error("the launch engine is not running");
                    return KeyOutcome::Consumed;
                };
                let cfg = ws.cfg.clone();
                let state = crate::launch::RunState::new(
                    plan.project_slug.clone(),
                    plan.env,
                    plan.mode,
                    cfg.log_lines_per_app,
                );
                engine.launch(plan, cfg);
                ws.run = Some(state);
                ws.notice("relaunching");
                self.sel = 0;
                self.tail.follow();
            }
            KeyCode::Char('o') => return self.open_editor(),
            KeyCode::Char('c') => {
                let hint = self.attach_hint();
                self.ws.borrow_mut().notice(hint);
            }
            _ => return KeyOutcome::Pass,
        }
        KeyOutcome::Consumed
    }

    fn on_msg(&mut self, msg: &Msg) -> bool {
        match msg {
            Msg::Run(ev) => {
                let mut ws = self.ws.borrow_mut();
                let Some(run) = ws.run.as_mut() else {
                    return false;
                };
                run.apply(ev);
                match ev {
                    RunEvent::AllReady => {
                        let n = run.apps.len();
                        ws.notice(format!("all {n} app(s) up"));
                    }
                    RunEvent::Teardown { reason, culprits } if !culprits.is_empty() => {
                        ws.error(format!(
                            "{reason}: {} — stopping everything",
                            culprits.join(", ")
                        ));
                    }
                    RunEvent::Stopped { restored, errors } => {
                        if errors.is_empty() {
                            ws.notice(format!("stopped; {restored} .env file(s) restored"));
                        } else {
                            ws.error(format!("stopped; restore errors: {}", errors.join(", ")));
                        }
                    }
                    RunEvent::LaunchJsonWritten(p) => {
                        ws.notice(format!("attach configs written to {}", p.display()));
                        if ws.cfg.editor.open_on_debug && !ws.cfg.editor.terminal {
                            let root = ws.project().map(|p| p.root.clone()).unwrap_or_default();
                            let argv = ws.cfg.editor_argv(&root, &[]);
                            if let Err(e) = crate::debug::editor::open_detached(&argv) {
                                ws.error(format!("editor: {e}"));
                            }
                        } else if ws.cfg.editor.open_on_debug {
                            ws.notice(format!(
                                "attach configs written to {} — press o to open the editor",
                                p.display()
                            ));
                        }
                    }
                    RunEvent::Failed { app_id, reason } if app_id.is_empty() => {
                        ws.error(reason.clone());
                    }
                    _ => {}
                }
                true
            }
            Msg::Confirm(ConfirmId::StopRun, true) => {
                let ws = self.ws.borrow();
                if let Some(e) = &ws.engine {
                    e.stop();
                }
                true
            }
            Msg::EditorDone { files, error } if files.is_empty() => {
                if let Some(e) = error {
                    self.ws.borrow_mut().error(format!("editor: {e}"));
                }
                true
            }
            _ => false,
        }
    }
}

#[allow(dead_code)]
fn _role_unused(_: AppRole, _: DebugKind) {}
