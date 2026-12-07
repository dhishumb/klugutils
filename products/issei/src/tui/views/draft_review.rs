//! Onboarding a project, in four steps on one overlay: the detected
//! apps (toggle, service / task), whether it is a library (then nothing
//! else is asked), its GitHub (read from the repo's remote, else typed,
//! empty = none), and its folder in the gitops repo (empty = none). The
//! last Enter stores it (`projenv::onboard`): the gitops values per
//! environment, the secrets from its `.env`, its run / debug configs,
//! the master list. A gitops folder that cannot be read stores nothing;
//! the error (what was looked for, and the setting that changes it)
//! stays on the step until the path is fixed or Esc.
//!
//! A project already stored (the sidebar's `o`) starts at the library
//! step with its answers filled in.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, List, ListItem, ListState, Padding, Paragraph, Wrap},
};

use crate::{
    detect::Draft,
    model::Project,
    projenv::{self, Answers, GithubAnswer, Target},
    tui::{
        app::{KeyOutcome, View},
        event::UiSender,
        msg::Msg,
        overlay,
        theme::Theme,
        widgets::LineEdit,
        workspace::Shared,
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Apps,
    Library,
    Github,
    Gitops,
}

const STEPS: [(Step, &str); 4] = [
    (Step::Apps, "apps"),
    (Step::Library, "library?"),
    (Step::Github, "GitHub"),
    (Step::Gitops, "gitops"),
];

pub struct DraftReview {
    draft: Draft,
    /// Onboarding a project already stored (no apps step).
    stored: Option<Project>,
    cursor: usize,
    step: Step,
    /// The GitHub remote the repo's git config names.
    detected: Option<String>,
    github: LineEdit,
    gitops: LineEdit,
    /// Why the last Enter stored nothing.
    error: Option<String>,
    ws: Shared,
    tx: UiSender<Msg>,
}

impl DraftReview {
    /// After a scan: the apps first.
    pub fn new(draft: Draft, ws: Shared, tx: UiSender<Msg>) -> Self {
        let detected = projenv::detect_github(&draft.root);
        Self {
            github: LineEdit::new(detected.clone().unwrap_or_default()),
            gitops: LineEdit::new(""),
            detected,
            draft,
            stored: None,
            cursor: 0,
            step: Step::Apps,
            error: None,
            ws,
            tx,
        }
    }

    /// A stored project, with what it was onboarded with filled in.
    pub fn stored(project: Project, ws: Shared, tx: UiSender<Msg>) -> Self {
        let detected = projenv::detect_github(&project.root);
        let before = project
            .id
            .and_then(|id| ws.borrow().db.onboarding(id).ok().flatten());
        let github = before
            .as_ref()
            .and_then(|b| b.github.clone())
            .or_else(|| detected.clone())
            .unwrap_or_default();
        let gitops = before
            .as_ref()
            .and_then(|b| b.gitops_path.as_ref())
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        let draft = Draft {
            root: project.root.clone(),
            name: project.slug.clone(),
            apps: project.apps.clone(),
            notes: Vec::new(),
        };
        Self {
            draft,
            stored: Some(project),
            cursor: 0,
            step: Step::Library,
            detected,
            github: LineEdit::new(github),
            gitops: LineEdit::new(gitops),
            error: None,
            ws,
            tx,
        }
    }

    fn no_apps(&self) -> bool {
        self.draft.apps.is_empty()
    }

    fn back(&mut self) -> KeyOutcome<Msg> {
        self.error = None;
        self.step = match self.step {
            Step::Apps => return KeyOutcome::Close,
            Step::Library if self.stored.is_some() => return KeyOutcome::Close,
            Step::Library => Step::Apps,
            Step::Github => Step::Library,
            Step::Gitops => Step::Github,
        };
        KeyOutcome::Consumed
    }

    /// Store it with the answers given.
    fn finish(&mut self, library: bool) -> KeyOutcome<Msg> {
        let target = match &self.stored {
            Some(p) => Target::Stored(p.clone()),
            None => Target::New(self.draft.clone()),
        };
        let typed = self.github.text().trim().to_string();
        let github = if typed.is_empty() {
            if library {
                GithubAnswer::Detect
            } else {
                GithubAnswer::No
            }
        } else {
            GithubAnswer::Url(typed)
        };
        let gitops = if library {
            None
        } else {
            let t = self.gitops.text().trim();
            (!t.is_empty()).then(|| projenv::absolute(t))
        };
        let answers = Answers {
            library,
            github,
            gitops,
            ..Answers::default()
        };
        let mut ws = self.ws.borrow_mut();
        let cfg = ws.cfg.clone();
        match projenv::onboard(&ws.db, &cfg, target, answers) {
            Ok((project, report)) => {
                // Keys and counts only: no value is in a report.
                for l in report.lines() {
                    tracing::info!("{l}");
                }
                ws.notice(summary(&report));
                if ws.reload().is_ok()
                    && let Some(i) = ws.projects.iter().position(|p| p.slug == project.slug)
                {
                    ws.select_project(i);
                }
                drop(ws);
                self.tx.app(Msg::Reload);
                KeyOutcome::Goto(super::APPS)
            }
            Err(e) => {
                self.error = Some(format!("{e:#}"));
                KeyOutcome::Consumed
            }
        }
    }

    fn step_line(&self, theme: &Theme) -> Line<'static> {
        let mut spans = Vec::new();
        for (i, (s, name)) in STEPS.iter().enumerate() {
            if *s == Step::Apps && self.stored.is_some() {
                continue;
            }
            if !spans.is_empty() {
                spans.push(Span::styled("  ›  ", Style::default().fg(theme.muted)));
            }
            let style = if *s == self.step {
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.muted)
            };
            spans.push(Span::styled(format!("{} {name}", i + 1), style));
        }
        Line::from(spans)
    }

    fn render_apps(&self, f: &mut Frame, area: Rect, theme: &Theme) {
        let notes_h = self.draft.notes.len().min(6) as u16;
        let [list_area, notes_area] = Layout::vertical([
            Constraint::Min(1),
            Constraint::Length(notes_h + u16::from(notes_h > 0)),
        ])
        .areas(area);
        if self.no_apps() {
            f.render_widget(
                Paragraph::new(vec![
                    Line::from(Span::styled(
                        "no apps found: nothing here to run.",
                        Style::default().fg(theme.warn),
                    )),
                    Line::from(Span::styled(
                        "Enter goes on (a library is the likely answer).",
                        Style::default().fg(theme.muted),
                    )),
                ]),
                list_area,
            );
        } else {
            let items: Vec<ListItem> = self
                .draft
                .apps
                .iter()
                .map(|a| {
                    ListItem::new(Line::from(vec![
                        Span::styled(
                            if a.enabled { "[x] " } else { "[ ] " },
                            Style::default().fg(if a.enabled { theme.ok } else { theme.muted }),
                        ),
                        Span::styled(
                            format!("{:<18}", a.app_id),
                            Style::default().add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(
                            format!("{:<8}", a.kind.to_string()),
                            Style::default().fg(theme.muted),
                        ),
                        Span::styled(
                            format!("{:<8}", a.role.to_string()),
                            Style::default().fg(theme.muted),
                        ),
                        Span::raw(format!("{:<20} ", a.dir.display())),
                        Span::styled(
                            match (&a.port_key, a.default_port) {
                                (Some(k), Some(p)) => format!("{k}={p}  "),
                                (Some(k), None) => format!("{k}  "),
                                _ => String::new(),
                            },
                            Style::default().fg(theme.muted),
                        ),
                        Span::raw(a.run.join(" ")),
                    ]))
                })
                .collect();
            let mut state = ListState::default().with_selected(Some(self.cursor));
            f.render_stateful_widget(
                List::new(items).highlight_style(Style::default().bg(theme.selection)),
                list_area,
                &mut state,
            );
        }
        if notes_h > 0 {
            let text: Vec<Line> = self
                .draft
                .notes
                .iter()
                .take(6)
                .map(|n| {
                    Line::from(Span::styled(
                        format!("• {n}"),
                        Style::default().fg(theme.warn),
                    ))
                })
                .collect();
            f.render_widget(Paragraph::new(text).wrap(Wrap { trim: true }), notes_area);
        }
    }

    /// Text lines, then (optionally) one line edit, then the error.
    fn render_question(
        &self,
        f: &mut Frame,
        area: Rect,
        theme: &Theme,
        text: Vec<Line<'static>>,
        edit: Option<&LineEdit>,
        after: Vec<Line<'static>>,
    ) {
        let n = text.len() as u16;
        let [top, field, rest] = Layout::vertical([
            Constraint::Length(n + 1),
            Constraint::Length(if edit.is_some() { 1 } else { 0 }),
            Constraint::Min(0),
        ])
        .areas(area);
        f.render_widget(Paragraph::new(text).wrap(Wrap { trim: false }), top);
        if let Some(e) = edit {
            let [mark, input] =
                Layout::horizontal([Constraint::Length(2), Constraint::Min(1)]).areas(field);
            f.render_widget(
                Paragraph::new(Span::styled("› ", Style::default().fg(theme.accent))),
                mark,
            );
            e.render(f, input, Style::default().bg(theme.selection));
        }
        let mut lines = vec![Line::from("")];
        lines.extend(after);
        if let Some(err) = &self.error {
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                "not stored:",
                Style::default()
                    .fg(theme.error)
                    .add_modifier(Modifier::BOLD),
            )));
            lines.push(Line::from(Span::styled(
                err.clone(),
                Style::default().fg(theme.error),
            )));
        }
        f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), rest);
    }
}

/// One line for the notice after onboarding.
fn summary(r: &projenv::Report) -> String {
    if r.library {
        return format!(
            "onboarded `{}` as a library: nothing to run, no env",
            r.slug
        );
    }
    let mut parts = vec![format!("onboarded `{}`", r.slug)];
    match &r.github {
        Some(g) => parts.push(format!("GitHub {g}")),
        None => parts.push("no GitHub".into()),
    }
    if r.gitops.is_some() {
        parts.push(format!(
            "{} environment(s): {}",
            r.envs.len(),
            r.envs
                .iter()
                .map(|e| e.name.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        ));
        parts.push(format!("{} secret(s)", r.secrets_total));
    } else {
        parts.push("no gitops: its own env values, as before".into());
    }
    parts.push(format!("{} run/debug config(s)", r.configs));
    parts.join(" · ")
}

impl View<Msg> for DraftReview {
    fn title(&self) -> &str {
        "onboard"
    }

    fn captures_input(&self) -> bool {
        true
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        match self.step {
            Step::Apps => vec![
                ("Space", "enable/disable"),
                ("v", "service/task"),
                ("Enter", "next"),
                ("Esc", "discard"),
            ],
            Step::Library => vec![
                ("y", "a library: store it"),
                ("n / Enter", "it runs: next"),
                ("Esc", "back"),
            ],
            Step::Github => vec![("Enter", "next"), ("Esc", "back")],
            Step::Gitops => vec![("Enter", "onboard"), ("Esc", "back")],
        }
    }

    fn render(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let w = (area.width * 9 / 10).clamp(40.min(area.width), 120);
        let body = match self.step {
            Step::Apps => {
                self.draft.apps.len().max(2) as u16 + self.draft.notes.len().min(6) as u16 + 1
            }
            // Room for the error, which names what was looked for.
            Step::Gitops => 18,
            _ => 10,
        };
        let h = (body + 6).min(area.height);
        let rect = overlay::centered(area, w, h);
        overlay::clear(f, rect, theme);
        let block = Block::bordered()
            .title(Span::styled(
                format!(
                    " onboard {} ({}) ",
                    self.draft.name,
                    self.draft.root.display()
                ),
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ))
            .border_style(Style::default().fg(theme.accent))
            .padding(Padding::horizontal(1));
        let inner = block.inner(rect);
        f.render_widget(block, rect);
        let [steps, gap, body, foot] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .areas(inner);
        let _ = gap;
        f.render_widget(Paragraph::new(self.step_line(theme)), steps);
        let muted = Style::default().fg(theme.muted);
        let foot_text = match self.step {
            Step::Apps => "Enter next  Space on/off  v service/task  Esc discard",
            Step::Library => "y library (stored now)  n / Enter it runs  Esc back",
            Step::Github => "Enter next  Esc back",
            Step::Gitops => "Enter onboard  Esc back",
        };
        f.render_widget(Paragraph::new(Span::styled(foot_text, muted)), foot);
        match self.step {
            Step::Apps => self.render_apps(f, body, theme),
            Step::Library => {
                let default = if self.no_apps() {
                    "No apps were found: Enter = yes."
                } else {
                    "Enter = no."
                };
                self.render_question(
                    f,
                    body,
                    theme,
                    vec![
                        Line::from(Span::styled(
                            format!("Is {} a library?", self.draft.name),
                            Style::default().add_modifier(Modifier::BOLD),
                        )),
                        Line::from(Span::styled(
                            format!(
                                "A library has nothing to run and no env: it is stored with its GitHub and nothing else is asked. {default}"
                            ),
                            muted,
                        )),
                    ],
                    None,
                    Vec::new(),
                )
            }
            Step::Github => {
                let text = match &self.detected {
                    Some(_) => vec![
                        Line::from(Span::styled(
                            "GitHub (read from the repo's remote):",
                            Style::default().add_modifier(Modifier::BOLD),
                        )),
                        Line::from(Span::styled(
                            "Enter keeps it; edit it, or clear it for none.",
                            muted,
                        )),
                    ],
                    None => vec![
                        Line::from(Span::styled(
                            "No GitHub remote found in the repo. Does it have a GitHub?",
                            Style::default().add_modifier(Modifier::BOLD),
                        )),
                        Line::from(Span::styled(
                            "Type its URL, or leave it empty: no GitHub (that is fine).",
                            muted,
                        )),
                    ],
                };
                self.render_question(f, body, theme, text, Some(&self.github), Vec::new())
            }
            Step::Gitops => {
                let cfg = self.ws.borrow().cfg.gitops.clone();
                let text = vec![
                    Line::from(Span::styled(
                        "Its folder in the gitops repo (empty: none):",
                        Style::default().add_modifier(Modifier::BOLD),
                    )),
                    Line::from(Span::styled(
                        format!(
                            "the folder holding {} and {}/<env>/{}",
                            cfg.values_files.first().cloned().unwrap_or_default(),
                            cfg.envs_dir,
                            cfg.values_files.first().cloned().unwrap_or_default()
                        ),
                        muted,
                    )),
                ];
                let after = vec![
                    Line::from(Span::styled(
                        format!(
                            "Reads `{}` (any depth) per environment; {} is dev and local is derived from it. Keys the project's .env has and gitops does not are kept as secrets.",
                            cfg.values_key, cfg.dev_env
                        ),
                        muted,
                    )),
                    Line::from(Span::styled(
                        "Names differ? Settings tab, group gitops.",
                        muted,
                    )),
                ];
                self.render_question(f, body, theme, text, Some(&self.gitops), after)
            }
        }
    }

    fn on_key(&mut self, key: KeyEvent) -> KeyOutcome<Msg> {
        if key.code == KeyCode::Esc {
            return self.back();
        }
        match self.step {
            Step::Apps => {
                let n = self.draft.apps.len();
                match key.code {
                    KeyCode::Enter => self.step = Step::Library,
                    KeyCode::Char(' ') if n > 0 => {
                        let a = &mut self.draft.apps[self.cursor];
                        a.enabled = !a.enabled;
                    }
                    KeyCode::Char('v') if n > 0 => {
                        let a = &mut self.draft.apps[self.cursor];
                        a.role = match a.role {
                            crate::model::AppRole::Service => crate::model::AppRole::Task,
                            crate::model::AppRole::Task => crate::model::AppRole::Service,
                        };
                    }
                    KeyCode::Char('j') | KeyCode::Down if n > 0 => {
                        self.cursor = (self.cursor + 1).min(n - 1);
                    }
                    KeyCode::Char('k') | KeyCode::Up => {
                        self.cursor = self.cursor.saturating_sub(1);
                    }
                    _ => {}
                }
                KeyOutcome::Consumed
            }
            Step::Library => match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') => self.finish(true),
                KeyCode::Enter if self.no_apps() => self.finish(true),
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Enter => {
                    self.step = Step::Github;
                    KeyOutcome::Consumed
                }
                _ => KeyOutcome::Consumed,
            },
            Step::Github => {
                if key.code == KeyCode::Enter {
                    self.step = Step::Gitops;
                } else {
                    self.github.on_key(key);
                }
                KeyOutcome::Consumed
            }
            Step::Gitops => {
                if key.code == KeyCode::Enter {
                    return self.finish(false);
                }
                if self.gitops.on_key(key) {
                    self.error = None;
                }
                KeyOutcome::Consumed
            }
        }
    }

    fn on_paste(&mut self, s: &str) -> bool {
        match self.step {
            Step::Github => self.github.insert(s.trim()),
            Step::Gitops => self.gitops.insert(s.trim()),
            _ => return false,
        }
        true
    }
}
