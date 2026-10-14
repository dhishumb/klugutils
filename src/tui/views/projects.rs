//! View 1: every stored project, with its apps on the right.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span, Text},
};

use crate::{
    model::Project,
    tui::{
        app::{KeyOutcome, View},
        event::UiSender,
        msg::{ConfirmId, Msg, PromptId},
        theme::Theme,
        widgets::{Confirm, ListDetail, ListDetailState, Prompt, plain},
        workspace::Shared,
    },
};

use super::{browse::BrowseView, draft_review::DraftReview, empty_hint, with_notice};

pub struct ProjectsView {
    ws: Shared,
    tx: UiSender<Msg>,
    state: ListDetailState,
    pending: Option<Box<dyn View<Msg>>>,
    scanning: bool,
}

fn row(p: &Project) -> Line<'_> {
    Line::from(vec![
        Span::styled(
            format!("{:<20}", p.slug),
            Style::default().add_modifier(Modifier::BOLD),
        ),
        Span::raw(p.root.display().to_string()),
    ])
}

fn detail(p: &Project) -> Text<'_> {
    let mut lines = vec![
        Line::from(Span::styled(
            p.name.clone(),
            Style::default().add_modifier(Modifier::BOLD),
        )),
        Line::from(p.root.display().to_string()),
        Line::from(format!("added {}", p.added_at)),
        Line::from(""),
    ];
    for a in &p.apps {
        lines.push(Line::from(format!(
            "{}{:<18} {:<7} {:<8} {}",
            if a.enabled { "  " } else { "- " },
            a.app_id,
            a.kind,
            a.role,
            a.dir.display()
        )));
    }
    Text::from(lines)
}

impl ProjectsView {
    pub fn new(ws: Shared, tx: UiSender<Msg>) -> Self {
        Self {
            ws,
            tx,
            state: ListDetailState::default(),
            pending: None,
            scanning: false,
        }
    }

    fn sync_selection(&mut self) {
        let mut ws = self.ws.borrow_mut();
        self.state.sync(&ws.projects, row);
        if let Some(i) = self.state.selected() {
            ws.select_project(i);
        }
    }

    fn start_scan(&mut self, path: String) {
        let path = std::path::PathBuf::from(shellexpand_home(&path));
        let cfg = self.ws.borrow().cfg.clone();
        let tx = self.tx.clone();
        self.scanning = true;
        std::thread::spawn(move || {
            let r = crate::detect::scan(&path, &cfg).map_err(|e| e.to_string());
            tx.app(Msg::Scanned(r));
        });
    }
}

/// `~` and `~/` → home.
fn shellexpand_home(p: &str) -> String {
    if let Some(rest) = p.strip_prefix('~')
        && (rest.is_empty() || rest.starts_with('/'))
        && let Some(home) = std::env::var_os("HOME")
    {
        return format!("{}{rest}", home.to_string_lossy());
    }
    p.to_string()
}

impl View<Msg> for ProjectsView {
    fn title(&self) -> &str {
        "projects"
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("a", "add"),
            ("Enter", "open"),
            ("l", "launch"),
            ("r", "rescan"),
            ("d", "remove"),
            ("/", "filter"),
        ]
    }

    fn captures_input(&self) -> bool {
        self.state.is_filtering()
    }

    fn take_overlay(&mut self) -> Option<Box<dyn View<Msg>>> {
        self.pending.take()
    }

    fn render(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let ws = self.ws.borrow();
        let area = with_notice(f, area, &ws, theme);
        if ws.projects.is_empty() {
            let text = if self.scanning {
                "scanning…"
            } else {
                "no projects yet — press a to browse for one"
            };
            empty_hint(f, area, text, theme);
            return;
        }
        let title = if self.scanning {
            "projects (scanning…)"
        } else {
            "projects"
        };
        f.render_stateful_widget(
            ListDetail::new(&ws.projects, row, detail, *theme).title(title),
            area,
            &mut self.state,
        );
    }

    fn on_key(&mut self, key: KeyEvent) -> KeyOutcome<Msg> {
        if self.state.on_key(key) {
            self.sync_selection();
            return KeyOutcome::Consumed;
        }
        if !plain(&key) {
            return KeyOutcome::Pass;
        }
        match key.code {
            KeyCode::Char('a') => {
                KeyOutcome::Overlay(Box::new(BrowseView::new(self.ws.clone(), self.tx.clone())))
            }
            KeyCode::Enter => {
                self.sync_selection();
                if self.ws.borrow().project().is_some() {
                    KeyOutcome::Goto(super::PROJECT)
                } else {
                    KeyOutcome::Consumed
                }
            }
            KeyCode::Char('l') => {
                self.sync_selection();
                KeyOutcome::Goto(super::LAUNCH)
            }
            KeyCode::Char('L') => KeyOutcome::Goto(super::LINT),
            KeyCode::Char('d') => {
                self.sync_selection();
                let Some(slug) = self.ws.borrow().project().map(|p| p.slug.clone()) else {
                    return KeyOutcome::Consumed;
                };
                let tx = self.tx.clone();
                let id = ConfirmId::DeleteProject(slug.clone());
                KeyOutcome::Overlay(Box::new(Confirm::new(
                    "remove project",
                    format!(
                        "Remove `{slug}` and its env values from the store? The repo is not touched."
                    ),
                    true,
                    tx,
                    move |yes| Some(Msg::Confirm(id.clone(), yes)),
                )))
            }
            KeyCode::Char('r') => {
                self.sync_selection();
                let mut ws = self.ws.borrow_mut();
                let Some(p) = ws.project().cloned() else {
                    return KeyOutcome::Consumed;
                };
                let cfg = ws.cfg.clone();
                match crate::onboard::rescan(&ws.db, &cfg, &p) {
                    Ok(report) => {
                        for n in &report.notes {
                            tracing::info!("{}: {n}", p.slug);
                        }
                        ws.notice(format!(
                            "rescanned `{}`: {} app(s), {} env value(s) added",
                            p.slug, report.apps, report.env_rows
                        ));
                        let _ = ws.reload();
                        drop(ws);
                        self.tx.app(Msg::Reload);
                    }
                    Err(e) => ws.error(e.to_string()),
                }
                KeyOutcome::Consumed
            }
            _ => KeyOutcome::Pass,
        }
    }

    fn on_msg(&mut self, msg: &Msg) -> bool {
        match msg {
            Msg::Prompt(PromptId::AddProjectPath, Some(path)) if !path.trim().is_empty() => {
                self.start_scan(path.trim().to_string());
                true
            }
            Msg::AskPath(initial) => {
                let tx = self.tx.clone();
                self.pending = Some(Box::new(
                    Prompt::new("add project: repo path", initial.clone(), tx, |v| {
                        Some(Msg::Prompt(PromptId::AddProjectPath, v))
                    })
                    .hint("the repo root; apps and env samples are detected under it"),
                ));
                true
            }
            Msg::Scanned(result) => {
                self.scanning = false;
                match result {
                    Ok(draft) => {
                        if draft.apps.is_empty() {
                            let mut ws = self.ws.borrow_mut();
                            ws.error(format!(
                                "no apps found under {} ({})",
                                draft.root.display(),
                                draft.notes.join("; ")
                            ));
                        } else {
                            self.pending = Some(Box::new(DraftReview::new(
                                draft.clone(),
                                self.ws.clone(),
                                self.tx.clone(),
                            )));
                        }
                    }
                    Err(e) => self.ws.borrow_mut().error(e.clone()),
                }
                true
            }
            Msg::Confirm(ConfirmId::DeleteProject(slug), true) => {
                let mut ws = self.ws.borrow_mut();
                match ws.db.delete_project(slug) {
                    Ok(_) => ws.notice(format!("removed `{slug}`")),
                    Err(e) => ws.error(e.to_string()),
                }
                let _ = ws.reload();
                drop(ws);
                self.tx.app(Msg::Reload);
                true
            }
            Msg::Confirm(ConfirmId::RestoreBackups, true) => {
                let mut ws = self.ws.borrow_mut();
                match crate::launch::envwrite::restore_open_runs(&ws.db) {
                    Ok((n, errors)) if errors.is_empty() => {
                        ws.notice(format!("restored {n} .env file(s)"))
                    }
                    Ok((n, errors)) => {
                        ws.error(format!("restored {n}; errors: {}", errors.join(", ")))
                    }
                    Err(e) => ws.error(e.to_string()),
                }
                true
            }
            Msg::Reload => {
                self.sync_selection();
                true
            }
            _ => false,
        }
    }
}
