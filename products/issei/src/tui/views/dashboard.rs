//! The running set (shown by the run tab once a run starts) — one row per app, the selected app's
//! output (or everything merged) beside it.

use crate::tui::keys::{Key, TYPE, Table, k, quiet};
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
    model::{AppRole, DebugKind},
    tui::{
        app::{KeyOutcome, View},
        event::{LogLine, UiSender},
        msg::{ConfirmId, Msg},
        theme::Theme,
        widgets::{Confirm, LogTail, LogTailState, plain},
        workspace::Shared,
    },
};

use super::{Nav, empty_hint, nav, step, with_notice};

pub struct DashboardView {
    ws: Shared,
    tx: UiSender<Msg>,
    sel: usize,
    tail: LogTailState,
    merged: bool,
    filter_edit: Option<String>,
    /// `true`: the keyboard scrolls the log (`l` from the app list).
    log_pane: bool,
    /// Where `y` looks for `pbcopy` (macOS); `None` = `$PATH`.
    search_path: Option<std::ffi::OsString>,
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
            log_pane: false,
            search_path: None,
        }
    }

    /// Look for `pbcopy` (the `y` key, macOS) on this path instead of
    /// `$PATH`.
    pub fn search_path(mut self, path: impl Into<std::ffi::OsString>) -> Self {
        self.search_path = Some(path.into());
        self
    }

    /// The log as the pane shows it (the selected app's, or every
    /// app's merged with each line's app in front), filter applied,
    /// all of the ring rather than the screenful: a file-name stem and
    /// the lines. `None` with nothing running.
    fn shown_log(&self) -> Option<(String, Vec<String>)> {
        let ws = self.ws.borrow();
        let run = ws.run.as_ref()?;
        let merged = self.merged || run.apps.is_empty();
        let (stem, mut lines): (String, Vec<&LogLine>) = if merged {
            (
                format!("{}-all", run.project_slug),
                run.apps.iter().flat_map(|a| a.logs.iter()).collect(),
            )
        } else {
            let a = &run.apps[self.sel.min(run.apps.len() - 1)];
            let stem = if a.app_id.contains('/') {
                a.app_id.clone()
            } else {
                format!("{}-{}", run.project_slug, a.app_id)
            };
            (stem, a.logs.iter().collect())
        };
        if merged {
            lines.sort_by_key(|l| l.at);
        }
        let text = lines
            .into_iter()
            .filter(|l| self.tail.matches(l))
            .map(|l| {
                if merged {
                    format!("{}: {}", l.target, l.text)
                } else {
                    l.text.clone()
                }
            })
            .collect();
        let stem = stem
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        Some((stem, text))
    }

    /// `y`: the shown log to the clipboard (`tui::clipboard`: pbcopy on
    /// macOS, arboard on Linux), on a thread; `Msg::LogExported` says
    /// how it went.
    fn copy_log(&self) {
        let Some((_, lines)) = self.shown_log() else {
            self.ws
                .borrow_mut()
                .notice("nothing running — no log to copy");
            return;
        };
        let path = self
            .search_path
            .clone()
            .or_else(|| std::env::var_os("PATH"))
            .unwrap_or_default();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let n = lines.len();
            let mut text = lines.join("\n");
            text.push('\n');
            let res = crate::tui::clipboard::copy(&text, &path);
            tx.app(Msg::LogExported(
                res.map(|()| format!("copied {n} line(s) to the clipboard")),
            ));
        });
    }

    /// `w`: the shown log to `<store>/logs/saved/<slug>-<app>-<stamp>.log`
    /// (0600; `saved/` because `logs::sweep` deletes any file directly
    /// under `logs/` but issei.log after a day), on a thread;
    /// `Msg::LogExported` names the file.
    fn save_log(&self) {
        let Some((stem, lines)) = self.shown_log() else {
            self.ws
                .borrow_mut()
                .notice("nothing running — no log to save");
            return;
        };
        let dir = self.ws.borrow().db.root().join("logs").join("saved");
        let stamp = jiff::ZonedDateTime::now().strftime("%Y%m%d-%H%M%S");
        let path = dir.join(format!("{stem}-{stamp}.log"));
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let n = lines.len();
            let res = (|| -> anyhow::Result<()> {
                use std::{io::Write, os::unix::fs::OpenOptionsExt};
                crate::db::private_dir(&dir)?;
                let mut f = std::fs::OpenOptions::new()
                    .write(true)
                    .create(true)
                    .truncate(true)
                    .mode(0o600)
                    .open(&path)?;
                for l in &lines {
                    writeln!(f, "{l}")?;
                }
                Ok(())
            })();
            tx.app(Msg::LogExported(
                res.map(|()| format!("saved {n} line(s) to {}", path.display()))
                    .map_err(|e| format!("save log {}: {e:#}", path.display())),
            ));
        });
    }

    /// `C`: the VS Code attach configuration of every app whose
    /// debugger listens, to the clipboard (as `y` copies the log), to
    /// paste into a launch.json's `"configurations"`.
    fn copy_attach_config(&self) {
        let targets: Vec<crate::debug::attach::Target> = self
            .ws
            .borrow()
            .run
            .as_ref()
            .map(|r| r.apps.iter().filter_map(|a| a.attach_target()).collect())
            .unwrap_or_default();
        let text = crate::debug::attach::snippet(&targets);
        if text.is_empty() {
            self.ws
                .borrow_mut()
                .notice("no debugger listens in this run — nothing to attach to");
            return;
        }
        let n = targets.len();
        let path = self
            .search_path
            .clone()
            .or_else(|| std::env::var_os("PATH"))
            .unwrap_or_default();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let res = crate::tui::clipboard::copy(&format!("{text}\n"), &path);
            tx.app(Msg::LogExported(res.map(|()| {
                format!(
                    "copied the attach config of {n} app(s): paste it into .vscode/launch.json's \"configurations\" (or your user settings' \"launch\")"
                )
            })));
        });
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
                (None, Some(pid)) if a.adapter == Some(DebugKind::Lldb) => {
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

    /// The app the cursor is on (the log pane follows it).
    pub fn selected(&self) -> usize {
        self.sel
    }

    /// The log pane alone (the selected app's output, or every app's
    /// merged), with a failed app's own last lines under its reason at
    /// the bottom: the dashboard's right half, and the run tab's running section
    /// (one layout since the four areas).
    pub fn render_log(&mut self, f: &mut Frame, right: Rect, theme: &Theme) {
        let ws = self.ws.borrow();
        let Some(run) = &ws.run else {
            return;
        };
        // A failed app (not the merged view): its reason and its own
        // last lines, verbatim with secrets masked, under the log.
        let failed = (!self.merged && !run.apps.is_empty())
            .then(|| &run.apps[self.sel.min(run.apps.len() - 1)])
            .and_then(|a| {
                let secrets = secrets_of(&ws, &a.app_id);
                crate::launch::state::failure(a, &secrets).map(|(r, t)| (a.app_id.clone(), r, t))
            });
        let right = match &failed {
            Some((app, reason, tail)) => {
                let h = failure_height(tail.len(), right.height);
                let [log, why] =
                    Layout::vertical([Constraint::Min(3), Constraint::Length(h)]).areas(right);
                failure_box(f, why, app, reason, tail, theme);
                log
            }
            None => right,
        };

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
        // The pane's keys, where the eye already is.
        let title = if self.filter_edit.is_some() {
            title
        } else if self.log_pane {
            format!("{title}— y copy · w save · h back ")
        } else {
            format!("{title}— l to scroll · y copy · w save ")
        };
        let block = Block::bordered()
            .title(title)
            .border_style(Style::default().fg(if self.log_pane {
                theme.accent
            } else {
                theme.muted
            }));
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
}

/// The secret values of the run's app `app_id`, from the plan the run
/// started from (what its failure's tail masks).
pub(crate) fn secrets_of(ws: &crate::tui::workspace::Workspace, app_id: &str) -> Vec<String> {
    ws.last_plan
        .as_ref()
        .and_then(|p| p.apps.iter().find(|a| a.app_id == app_id))
        .map(|a| a.secret_values())
        .unwrap_or_default()
}

/// Rows [`failure_box`] takes for `tail` lines within `height`: the
/// border, the reason, the lines; at most half the height.
pub(crate) fn failure_height(tail: usize, height: u16) -> u16 {
    ((tail + 3) as u16).min((height / 2).max(4))
}

/// Why `app` failed: issei's one-line reason, then the app's own last
/// lines exactly as it printed them (a traceback, a compiler error),
/// the last ones kept when they do not all fit.
pub(crate) fn failure_box(
    f: &mut Frame,
    area: Rect,
    app: &str,
    reason: &str,
    tail: &[String],
    theme: &Theme,
) {
    let block = Block::bordered()
        .title(format!(" {app} failed — its last output "))
        .border_style(Style::default().fg(theme.error));
    let inner = block.inner(area);
    f.render_widget(block, area);
    let mut lines = vec![Line::from(Span::styled(
        reason.to_string(),
        Style::default()
            .fg(theme.error)
            .add_modifier(Modifier::BOLD),
    ))];
    let room = (inner.height as usize).saturating_sub(1);
    if tail.is_empty() {
        lines.push(Line::from(Span::styled(
            "(it printed nothing)",
            Style::default().fg(theme.muted),
        )));
    }
    let skip = tail.len().saturating_sub(room);
    lines.extend(tail.iter().skip(skip).map(|l| Line::from(l.clone())));
    f.render_widget(ratatui::widgets::Paragraph::new(lines), inner);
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

const RUN_ROWS: &[Key] = &[
    k("x", "stop", "stop every app of the run (asks first)"),
    k("r", "relaunch", "start the last run again"),
    k("/", "filter", "filter the log as you type"),
    k("y", "copy log", crate::tui::clipboard::HOW),
    k(
        "w",
        "save log",
        "save the log to a file (logs/saved in the store)",
    ),
    k("o", "editor", "your editor on the project being debugged"),
    k("c", "attach", "where each debugged app attaches"),
    k(
        "C",
        "VS Code",
        "copy the VS Code attach config (launch.json entries)",
    ),
    k(
        "a",
        "merged",
        "every app's log merged, or the selected app's",
    ),
];

const LIST_ROWS: &[Key] = &[k("l, Right", "log", "the selected app's log")];

const LOG_ROWS: &[Key] = &[
    k("h, Left", "apps", "back to the apps"),
    k("G, End", "follow", "follow the end of the log"),
];

const FILTER_ROWS: &[Key] = &[
    k(TYPE, "filter", "filter the log: lines holding it are shown"),
    quiet("Backspace", "delete the filter's last character"),
    k("Enter", "keep", "keep the filter"),
    k("Esc", "clear", "clear the filter"),
];

/// The running set, on its apps.
pub static LIST: Table = Table {
    here: "run › running",
    parts: &[LIST_ROWS, RUN_ROWS, super::area_run::SECTION],
};

/// The running set, on the selected app's log.
pub static LOG: Table = Table {
    here: "run › log",
    parts: &[LOG_ROWS, RUN_ROWS, super::area_run::SECTION],
};

/// The log's filter, being typed.
pub static FILTER: Table = Table {
    here: "run › log filter",
    parts: &[FILTER_ROWS],
};

impl View<Msg> for DashboardView {
    fn title(&self) -> &str {
        "run"
    }

    fn keys(&self) -> &'static Table {
        if self.filter_edit.is_some() {
            &FILTER
        } else if self.log_pane {
            &LOG
        } else {
            &LIST
        }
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
                            Span::raw(format!(
                                " {} {} {} · ",
                                run.project_slug, run.env_label, run.mode
                            )),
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
        drop(ws);
        self.render_log(f, right, theme);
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
        if let Some(nv) = nav(&key) {
            match (nv, self.log_pane) {
                (Nav::Right, false) => self.log_pane = true,
                (Nav::Right, true) => {}
                (Nav::Left, true) => self.log_pane = false,
                (Nav::Left, false) => return KeyOutcome::Pass,
                (nv, true) => {
                    let code = match nv {
                        Nav::Down => KeyCode::Down,
                        Nav::Up => KeyCode::Up,
                        Nav::PageDown => KeyCode::PageDown,
                        Nav::PageUp => KeyCode::PageUp,
                        Nav::Top => KeyCode::Home,
                        _ => KeyCode::End,
                    };
                    self.tail.on_key(KeyEvent::new(code, KeyModifiers::NONE));
                }
                (nv, false) => {
                    if let Some(s) = step(self.sel, n, nv) {
                        self.sel = s;
                        self.tail.follow();
                    }
                }
            }
            return KeyOutcome::Consumed;
        }
        match key.code {
            KeyCode::Char('/') => {
                self.filter_edit = Some(self.tail.filter().unwrap_or_default().to_string())
            }
            KeyCode::Char('a') => self.merged = !self.merged,
            KeyCode::Char('y') => self.copy_log(),
            KeyCode::Char('w') => self.save_log(),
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
            KeyCode::Char('r') => {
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
                let mut state = crate::launch::RunState::new(
                    plan.project_slug.clone(),
                    plan.env,
                    plan.mode,
                    cfg.log_lines_per_app,
                );
                state.env_label = plan.env_label();
                engine.launch(plan, cfg);
                ws.run = Some(state);
                ws.notice("relaunching");
                self.sel = 0;
                self.tail.follow();
            }
            KeyCode::Char('o') => return super::open_editor(&self.ws),
            KeyCode::Char('c') => {
                let hint = self.attach_hint();
                self.ws.borrow_mut().notice(hint);
            }
            KeyCode::Char('C') => self.copy_attach_config(),
            _ => return KeyOutcome::Pass,
        }
        KeyOutcome::Consumed
    }

    fn on_msg(&mut self, msg: &Msg) -> bool {
        match msg {
            Msg::Run(ev) => {
                let mut ws = self.ws.borrow_mut();
                // An app that prints one of its own secret values: the
                // value is masked in what the TUI keeps and shows (the
                // log, the failure's tail, `y` / `w`).
                let masked;
                let ev = match ev {
                    RunEvent::Output {
                        app_id,
                        stream,
                        line,
                    } => {
                        let secrets = secrets_of(&ws, app_id);
                        if secrets.iter().any(|s| line.contains(s.as_str())) {
                            masked = RunEvent::Output {
                                app_id: app_id.clone(),
                                stream: *stream,
                                line: crate::launch::state::mask_secrets(line, &secrets),
                            };
                            &masked
                        } else {
                            ev
                        }
                    }
                    _ => ev,
                };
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
                    }
                    // The editor opens on a project once its debugged
                    // apps listen (not at spawn: nothing to attach to
                    // yet), once per project.
                    RunEvent::DebugReady { root, .. } => {
                        let root = root.clone();
                        super::open_on_debug_ready(&mut ws, &root);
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
            Msg::LogExported(res) => {
                let mut ws = self.ws.borrow_mut();
                match res {
                    Ok(s) => ws.notice(s.clone()),
                    Err(e) => ws.error(e.clone()),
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
