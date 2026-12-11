//! Onboarding a project, in five steps on one overlay: the detected
//! apps (toggle, service / task), whether it is a library (then nothing
//! else is asked), its env file (the files found to pick from, a typed
//! path, or none), its GitHub (read from the repo's remote, else typed,
//! empty = none), and its gitops: a folder on disk, or the gitops repo's
//! URL (read from a clone found on disk, else through `gh`, nothing
//! cloned), empty = none. The last Enter stores it (`projenv::onboard`):
//! the gitops values per environment, the secrets from its env file,
//! its run / debug configs, the master list.
//!
//! No answer is a dead end: finding the gitops runs on a thread (the
//! step says what it is doing; Esc stops waiting), several folders that
//! could be the project's give a short list to pick from (type to
//! filter), and any failure leaves the step as it was, the typed text
//! intact and the error under it, with "leave it empty to skip for now"
//! (`o` on the project row asks again later).
//!
//! A project already stored (the sidebar's `o`) starts at the library
//! step with its answers filled in.

use crate::tui::keys::{Key, TYPE, Table, k, quiet};
use std::{path::PathBuf, sync::mpsc};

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
    gitops::{
        LayoutOverride,
        input::clean,
        locate::{self, Choice, Located},
    },
    model::{AppRole, Project},
    projenv::{self, Answers, EnvFile, GithubAnswer, Target},
    tui::{
        app::{KeyOutcome, View},
        event::UiSender,
        msg::Msg,
        overlay,
        theme::Theme,
        widgets::{LineEdit, Spinner},
        workspace::Shared,
    },
};

/// One row of the apps step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    /// A detected app.
    App(usize),
    /// The heading over the launch configs of one file (the first of
    /// them).
    Head(usize),
    /// A launch config.
    Config(usize),
}

/// `s` in `w` columns: padded, or cut with `…`, then a space.
fn col(s: &str, w: usize) -> String {
    let n = s.chars().count();
    if n < w {
        format!("{s:<w$}")
    } else {
        let cut: String = s.chars().take(w.saturating_sub(2)).collect();
        format!("{cut}… ")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Apps,
    Library,
    EnvFile,
    Github,
    Gitops,
}

const STEPS: [(Step, &str); 5] = [
    (Step::Apps, "apps"),
    (Step::Library, "library?"),
    (Step::EnvFile, "env file"),
    (Step::Github, "GitHub"),
    (Step::Gitops, "gitops"),
];

/// Where the gitops step is.
enum Gitops {
    /// The field, typed into.
    Asking,
    /// Finding it on a thread: what it is doing, and the answer to come.
    Working {
        what: String,
        rx: mpsc::Receiver<Result<Located, String>>,
    },
    /// Several folders could be the project's: pick one (type to filter).
    Pick {
        where_: String,
        options: Vec<Choice>,
        filter: LineEdit,
        cursor: usize,
    },
}

pub struct DraftReview {
    draft: Draft,
    /// Onboarding a project already stored (no apps step).
    stored: Option<Project>,
    cursor: usize,
    step: Step,
    /// The env files found (relative to the root), likeliest first.
    env_found: Vec<PathBuf>,
    /// The cursor over the env rows (the filtered files, then "none").
    env_cursor: usize,
    /// Typed: filters the files, or is a path.
    env_edit: LineEdit,
    /// What the env step answered.
    env_choice: Option<EnvFile>,
    /// The GitHub remote the repo's git config names.
    detected: Option<String>,
    github: LineEdit,
    gitops: LineEdit,
    gstate: Gitops,
    spinner: Spinner,
    /// Why the last Enter stored nothing (or the step's own error).
    error: Option<String>,
    /// A finished background step asks to close the overlay on the Apps
    /// tab ([`View::take_goto`]).
    goto: Option<usize>,
    ws: Shared,
    tx: UiSender<Msg>,
}

impl DraftReview {
    /// After a scan: the apps first.
    pub fn new(draft: Draft, ws: Shared, tx: UiSender<Msg>) -> Self {
        let detected = projenv::detect_github(&draft.root);
        let env_found = crate::detect::env_files(&draft.root, &draft.apps);
        Self {
            github: LineEdit::new(detected.clone().unwrap_or_default()),
            gitops: LineEdit::new(""),
            detected,
            env_found,
            env_cursor: 0,
            env_edit: LineEdit::new(""),
            env_choice: None,
            draft,
            stored: None,
            cursor: 0,
            step: Step::Apps,
            gstate: Gitops::Asking,
            spinner: Spinner::new(),
            error: None,
            goto: None,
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
            .and_then(|b| b.gitops_text())
            .unwrap_or_default();
        let env_found = crate::detect::env_files(&project.root, &project.apps);
        let mut env_cursor = 0;
        let mut env_edit = LineEdit::new("");
        match before.as_ref().map(|b| &b.env_file) {
            Some(EnvFile::File(p)) => match env_found.iter().position(|f| f == p) {
                Some(i) => env_cursor = i,
                None => env_edit.set_text(p.display().to_string()),
            },
            Some(EnvFile::None) => env_cursor = env_found.len(),
            _ => {}
        }
        let draft = Draft {
            root: project.root.clone(),
            name: project.slug.clone(),
            apps: project.apps.clone(),
            notes: Vec::new(),
            vscode: Vec::new(),
        };
        Self {
            draft,
            stored: Some(project),
            cursor: 0,
            step: Step::Library,
            env_found,
            env_cursor,
            env_edit,
            env_choice: None,
            detected,
            github: LineEdit::new(github),
            gitops: LineEdit::new(gitops),
            gstate: Gitops::Asking,
            spinner: Spinner::new(),
            error: None,
            goto: None,
            ws,
            tx,
        }
    }

    /// Nothing to run: no detected app and no launch config checked.
    fn no_apps(&self) -> bool {
        self.draft.apps.is_empty() && !self.draft.vscode.iter().any(|c| c.checked)
    }

    /// The apps step's rows: the detected apps, then each launch file's
    /// heading and its configs.
    fn rows(&self) -> Vec<Row> {
        let mut out: Vec<Row> = (0..self.draft.apps.len()).map(Row::App).collect();
        let mut last: Option<&std::path::Path> = None;
        for (i, c) in self.draft.vscode.iter().enumerate() {
            if last != Some(c.file.as_path()) {
                out.push(Row::Head(i));
                last = Some(c.file.as_path());
            }
            out.push(Row::Config(i));
        }
        out
    }

    /// The rows the cursor moves over (every row but the headings).
    fn items(&self) -> Vec<Row> {
        self.rows()
            .into_iter()
            .filter(|r| !matches!(r, Row::Head(_)))
            .collect()
    }

    /// Space / `v` on the apps step: an app, or a launch config that can
    /// run (one that cannot is never toggled).
    fn apps_key(&mut self, code: KeyCode) {
        let items = self.items();
        let n = items.len();
        let toggle_role = |r: AppRole| match r {
            AppRole::Service => AppRole::Task,
            AppRole::Task => AppRole::Service,
        };
        match (code, items.get(self.cursor).copied()) {
            (KeyCode::Char(' '), Some(Row::App(i))) => {
                let a = &mut self.draft.apps[i];
                a.enabled = !a.enabled;
            }
            (KeyCode::Char(' '), Some(Row::Config(i))) => {
                let c = &mut self.draft.vscode[i];
                if c.selectable() {
                    c.checked = !c.checked;
                }
            }
            (KeyCode::Char('v'), Some(Row::App(i))) => {
                let a = &mut self.draft.apps[i];
                a.role = toggle_role(a.role);
            }
            (KeyCode::Char('v'), Some(Row::Config(i))) => {
                let c = &mut self.draft.vscode[i];
                if c.selectable() {
                    c.role = toggle_role(c.role);
                }
            }
            (KeyCode::Char('j') | KeyCode::Down, _) if n > 0 => {
                self.cursor = (self.cursor + 1).min(n - 1);
            }
            (KeyCode::Char('k') | KeyCode::Up, _) => {
                self.cursor = self.cursor.saturating_sub(1);
            }
            (KeyCode::Home | KeyCode::Char('g'), _) => self.cursor = 0,
            (KeyCode::End | KeyCode::Char('G'), _) if n > 0 => self.cursor = n - 1,
            _ => {}
        }
    }

    fn back(&mut self) -> KeyOutcome<Msg> {
        self.error = None;
        self.step = match self.step {
            Step::Apps => return KeyOutcome::Close,
            Step::Library if self.stored.is_some() => return KeyOutcome::Close,
            Step::Library => Step::Apps,
            Step::EnvFile => Step::Library,
            Step::Github => Step::EnvFile,
            Step::Gitops => Step::Github,
        };
        KeyOutcome::Consumed
    }

    // ───────────────────────── env file ─────────────────────────

    /// The files the typed text filters to (any part, any case); a text
    /// that is a path (holds `/`) filters nothing out only when it is
    /// one of them.
    fn env_rows(&self) -> Vec<&PathBuf> {
        let t = clean(self.env_edit.text()).to_ascii_lowercase();
        self.env_found
            .iter()
            .filter(|f| t.is_empty() || f.display().to_string().to_ascii_lowercase().contains(&t))
            .collect()
    }

    /// Enter on the env step: the row under the cursor, or the typed path.
    fn env_enter(&mut self) {
        let rows: Vec<PathBuf> = self.env_rows().into_iter().cloned().collect();
        let typed = clean(self.env_edit.text());
        // The last row is "none", or with text typed "the typed path".
        let choice = if self.env_cursor < rows.len() {
            Ok(EnvFile::File(rows[self.env_cursor].clone()))
        } else if typed.is_empty() {
            Ok(EnvFile::None)
        } else {
            projenv::env_file_answer(&self.draft.root, &typed)
        };
        match choice {
            Ok(c) => {
                self.env_choice = Some(c);
                self.error = None;
                self.step = Step::Github;
            }
            Err(e) => self.error = Some(e),
        }
    }

    // ───────────────────────── gitops ─────────────────────────

    /// What finding the gitops needs, from the store and the answers.
    fn locate_ctx(&self) -> anyhow::Result<locate::Ctx> {
        let ws = self.ws.borrow();
        let stored_id = self.stored.as_ref().and_then(|p| p.id);
        let layout = projenv::layout_with(&ws.db, &ws.cfg, stored_id, &LayoutOverride::default())?;
        let mut names = vec![self.draft.name.clone()];
        if let Some(p) = &self.stored {
            names.push(p.name.clone());
        }
        let gh_url = clean(self.github.text());
        let github = if gh_url.is_empty() {
            self.detected.clone()
        } else {
            Some(gh_url)
        };
        Ok(projenv::locate_ctx(
            &ws.db,
            &ws.cfg,
            &self.draft.root,
            &names,
            github.as_deref(),
            layout,
        ))
    }

    /// Find the gitops `input` names, on a thread.
    fn start_locate(&mut self, input: String) {
        let ctx = match self.locate_ctx() {
            Ok(c) => c,
            Err(e) => {
                self.error = Some(format!("{e:#}"));
                return;
            }
        };
        let what = locate::working_on(&input, &ctx);
        let gh = self.ws.borrow().gh.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(locate::resolve(&input, &ctx, gh.as_ref()));
        });
        self.error = None;
        self.gstate = Gitops::Working { what, rx };
    }

    /// What the thread found: stored, a list to pick from, or the error
    /// under the field (the typed text kept).
    fn located(&mut self, result: Result<Located, String>) {
        self.gstate = Gitops::Asking;
        match result {
            Ok(Located::Choose { where_, options }) => {
                self.gstate = Gitops::Pick {
                    where_,
                    options,
                    filter: LineEdit::new(""),
                    cursor: 0,
                };
            }
            Ok(at) => {
                if self.store(false, at).is_ok() {
                    self.goto = Some(super::PROJECTS);
                }
            }
            Err(e) => self.error = Some(e),
        }
    }

    fn pick_rows(options: &[Choice], filter: &LineEdit) -> Vec<usize> {
        let t = clean(filter.text()).to_ascii_lowercase();
        options
            .iter()
            .enumerate()
            .filter(|(_, o)| t.is_empty() || o.label.to_ascii_lowercase().contains(&t))
            .map(|(i, _)| i)
            .collect()
    }

    // ───────────────────────── storing ─────────────────────────

    /// Store it with the answers given and the gitops `at`. On an error
    /// the step stays, the error under it.
    fn store(&mut self, library: bool, at: Located) -> Result<(), ()> {
        let target = match &self.stored {
            Some(p) => Target::Stored(p.clone()),
            None => Target::New(self.draft.clone()),
        };
        let typed = clean(self.github.text()).trim_end_matches('/').to_string();
        let github = if typed.is_empty() {
            if library {
                GithubAnswer::Detect
            } else {
                GithubAnswer::No
            }
        } else {
            GithubAnswer::Url(typed)
        };
        let notes = match &at {
            Located::Local { notes, .. } => notes.clone(),
            _ => Vec::new(),
        };
        let answers = Answers {
            library,
            github,
            env_file: if library {
                None
            } else {
                self.env_choice.clone()
            },
            ..Answers::default()
        }
        .with_located(if library { Located::Empty } else { at });
        let mut ws = self.ws.borrow_mut();
        let cfg = ws.cfg.clone();
        match projenv::onboard(&ws.db, &cfg, target, answers) {
            Ok((project, report)) => {
                // Keys and counts only: no value is in a report.
                for l in report.lines() {
                    tracing::info!("{l}");
                }
                for n in &notes {
                    tracing::info!("{n}");
                }
                let mut line = summary(&report);
                if let Some(n) = notes.first() {
                    line.push_str(&format!(" · {n}"));
                }
                ws.notice(line);
                if ws.reload().is_ok()
                    && let Some(i) = ws.projects.iter().position(|p| p.slug == project.slug)
                {
                    ws.select_project(i);
                }
                drop(ws);
                self.tx.app(Msg::Reload);
                Ok(())
            }
            Err(e) => {
                self.error = Some(format!("{e:#}"));
                Err(())
            }
        }
    }

    /// Enter on the gitops field: empty stores with none; anything else
    /// is looked for on a thread.
    fn gitops_enter(&mut self) -> KeyOutcome<Msg> {
        let typed = clean(self.gitops.text());
        if typed.is_empty() {
            return match self.store(false, Located::Empty) {
                Ok(()) => KeyOutcome::Goto(super::PROJECTS),
                Err(()) => KeyOutcome::Consumed,
            };
        }
        self.start_locate(typed);
        KeyOutcome::Consumed
    }

    // ───────────────────────── drawing ─────────────────────────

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
        if self.draft.apps.is_empty() && self.draft.vscode.is_empty() {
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
            let rows = self.rows();
            let selected = self
                .items()
                .get(self.cursor)
                .and_then(|it| rows.iter().position(|r| r == it));
            let items: Vec<ListItem> = rows
                .iter()
                .map(|r| match *r {
                    Row::App(i) => self.app_item(i, theme),
                    Row::Head(i) => ListItem::new(Line::from(Span::styled(
                        format!("found in {}", self.draft.vscode[i].file.display()),
                        Style::default()
                            .fg(theme.accent)
                            .add_modifier(Modifier::BOLD),
                    ))),
                    Row::Config(i) => self.config_item(i, theme),
                })
                .collect();
            let mut state = ListState::default().with_selected(selected);
            f.render_stateful_widget(
                List::new(items).highlight_style(Style::default().bg(theme.selection)),
                list_area,
                &mut state,
            );
        }
        if notes_h > 0 {
            self.render_notes(f, notes_area, theme);
        }
    }

    /// A detected app's row.
    fn app_item(&self, i: usize, theme: &Theme) -> ListItem<'static> {
        let a = &self.draft.apps[i];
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
    }

    /// A launch config's row: like an app's, or dim with why it cannot
    /// run.
    fn config_item(&self, i: usize, theme: &Theme) -> ListItem<'static> {
        let c = &self.draft.vscode[i];
        let muted = Style::default().fg(theme.muted);
        let dir = format!("{:<20} ", c.dir.display());
        match &c.reason {
            Some(reason) => ListItem::new(Line::from(vec![
                Span::styled(" -  ", muted),
                Span::styled(col(&c.name, 18), muted),
                Span::styled(col(&c.type_, 8), muted),
                Span::styled(col("-", 8), muted),
                Span::styled(dir, muted),
                Span::styled(reason.clone(), muted),
            ])),
            None => ListItem::new(Line::from(vec![
                Span::styled(
                    if c.checked { "[x] " } else { "[ ] " },
                    Style::default().fg(if c.checked { theme.ok } else { theme.muted }),
                ),
                Span::styled(
                    col(&c.name, 18),
                    Style::default().add_modifier(Modifier::BOLD),
                ),
                Span::styled(col(&c.type_, 8), muted),
                Span::styled(col(&c.role.to_string(), 8), muted),
                Span::raw(dir),
                // One program is one app: this config is a detected
                // app's debug setup, not an app of its own.
                match &c.debugs {
                    Some(app) => Span::styled(
                        format!("debug setup of {app} (runs the same program)"),
                        Style::default().fg(theme.accent),
                    ),
                    None => Span::raw(crate::model::shell_join(&c.run)),
                },
            ])),
        }
    }

    fn render_notes(&self, f: &mut Frame, notes_area: Rect, theme: &Theme) {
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

    /// The error block under a step: what went wrong, and that empty
    /// skips (`skip`: the step has that way out).
    fn error_lines(&self, theme: &Theme, skip: Option<&'static str>) -> Vec<Line<'static>> {
        let mut lines = Vec::new();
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
            if let Some(s) = skip {
                lines.push(Line::from(Span::styled(
                    s,
                    Style::default().fg(theme.muted),
                )));
            }
        }
        lines
    }

    /// Text lines, then (optionally) one line edit, then `after`, then
    /// the error.
    #[allow(clippy::too_many_arguments)]
    fn render_question(
        &self,
        f: &mut Frame,
        area: Rect,
        theme: &Theme,
        text: Vec<Line<'static>>,
        edit: Option<&LineEdit>,
        after: Vec<Line<'static>>,
        skip: Option<&'static str>,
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
            Self::render_field(f, field, theme, e);
        }
        let mut lines = vec![Line::from("")];
        lines.extend(after);
        lines.extend(self.error_lines(theme, skip));
        f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), rest);
    }

    fn render_field(f: &mut Frame, area: Rect, theme: &Theme, e: &LineEdit) {
        let [mark, input] =
            Layout::horizontal([Constraint::Length(2), Constraint::Min(1)]).areas(area);
        f.render_widget(
            Paragraph::new(Span::styled("› ", Style::default().fg(theme.accent))),
            mark,
        );
        e.render(f, input, Style::default().bg(theme.selection));
    }

    fn render_env(&self, f: &mut Frame, area: Rect, theme: &Theme) {
        let muted = Style::default().fg(theme.muted);
        let bold = Style::default().add_modifier(Modifier::BOLD);
        let text = if self.env_found.is_empty() {
            vec![
                Line::from(Span::styled(
                    "No env file found (.env, .env.local, .env.<name>, <name>.env). Its env file?",
                    bold,
                )),
                Line::from(Span::styled(
                    "Type its path (from the project's folder), or Enter for none.",
                    muted,
                )),
            ]
        } else {
            vec![
                Line::from(Span::styled(
                    "Its env file (secrets are the keys in it that gitops does not have):",
                    bold,
                )),
                Line::from(Span::styled(
                    format!(
                        "{} found: ↑/↓ pick, type to filter or a path (from the project's folder); none is fine",
                        self.env_found.len()
                    ),
                    muted,
                )),
            ]
        };
        let rows = self.env_rows();
        let n = rows.len() + 1;
        let [top, field, list, rest] = Layout::vertical([
            Constraint::Length(text.len() as u16 + 1),
            Constraint::Length(1),
            Constraint::Length(n as u16 + 1),
            Constraint::Min(0),
        ])
        .areas(area);
        f.render_widget(Paragraph::new(text).wrap(Wrap { trim: false }), top);
        Self::render_field(f, field, theme, &self.env_edit);
        let mut items: Vec<ListItem> = rows
            .iter()
            .map(|p| ListItem::new(Line::from(format!("  {}", p.display()))))
            .collect();
        items.push(ListItem::new(Line::from(Span::styled(
            if !clean(self.env_edit.text()).is_empty() {
                "  the typed path (none: clear it)".to_string()
            } else {
                "  none — no env file, no secrets".to_string()
            },
            muted,
        ))));
        let [_, list] = Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(list);
        let mut state = ListState::default().with_selected(Some(self.env_cursor.min(n - 1)));
        f.render_stateful_widget(
            List::new(items).highlight_style(Style::default().bg(theme.selection)),
            list,
            &mut state,
        );
        f.render_widget(
            Paragraph::new(self.error_lines(theme, None)).wrap(Wrap { trim: false }),
            rest,
        );
    }

    fn render_gitops(&self, f: &mut Frame, area: Rect, theme: &Theme) {
        let cfg = self.ws.borrow().cfg.gitops.clone();
        let muted = Style::default().fg(theme.muted);
        let values = cfg.values_files.first().cloned().unwrap_or_default();
        let text = vec![
            Line::from(Span::styled(
                "Gitops for this project: a folder, or the repo's URL (empty: none)",
                Style::default().add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(
                format!(
                    "a folder: the one with {values} and {}/<env>/{values}, or a gitops checkout (searched)",
                    cfg.envs_dir
                ),
                muted,
            )),
            Line::from(Span::styled(
                "a repo: https://github.com/<org>/<repo>, git@…:<org>/<repo>, <org>/<repo> (#<folder> names one)",
                muted,
            )),
            Line::from(Span::styled(
                "a repo is read from your clone when there is one, else through gh: nothing is cloned",
                muted,
            )),
        ];
        match &self.gstate {
            Gitops::Asking => {
                let after = vec![
                    Line::from(Span::styled(
                        format!(
                            "Reads `{}` (any depth) per environment; {} is dev and local is derived from it. Keys the project's env file has and gitops does not are kept as secrets.",
                            cfg.values_key, cfg.dev_env
                        ),
                        muted,
                    )),
                    Line::from(Span::styled(
                        "Names differ? Settings tab, group gitops.",
                        muted,
                    )),
                ];
                self.render_question(
                    f,
                    area,
                    theme,
                    text,
                    Some(&self.gitops),
                    after,
                    Some("Fix it, or leave it empty and press Enter to skip for now (o on the project row asks again)."),
                )
            }
            Gitops::Working { what, .. } => {
                let after = vec![Line::from(vec![
                    Span::styled(
                        format!("{} ", self.spinner.symbol()),
                        Style::default().fg(theme.accent),
                    ),
                    Span::raw(what.clone()),
                    Span::styled("   Esc stops waiting", muted),
                ])];
                self.render_question(f, area, theme, text, Some(&self.gitops), after, None)
            }
            Gitops::Pick {
                where_,
                options,
                filter,
                cursor,
            } => {
                let rows = Self::pick_rows(options, filter);
                let head = vec![
                    Line::from(Span::styled(
                        format!(
                            "Several folders in {where_} hold {values}: which is this project's?"
                        ),
                        Style::default().add_modifier(Modifier::BOLD),
                    )),
                    Line::from(Span::styled(PICK.footer(), muted)),
                ];
                let [top, field, list] = Layout::vertical([
                    Constraint::Length(3),
                    Constraint::Length(1),
                    Constraint::Min(1),
                ])
                .areas(area);
                f.render_widget(Paragraph::new(head).wrap(Wrap { trim: false }), top);
                Self::render_field(f, field, theme, filter);
                let items: Vec<ListItem> = if rows.is_empty() {
                    vec![ListItem::new(Line::from(Span::styled(
                        "  nothing matches the filter",
                        muted,
                    )))]
                } else {
                    rows.iter()
                        .map(|i| ListItem::new(Line::from(format!("  {}", options[*i].label))))
                        .collect()
                };
                let [_, list] =
                    Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(list);
                let mut state = ListState::default()
                    .with_selected((!rows.is_empty()).then_some((*cursor).min(rows.len() - 1)));
                f.render_stateful_widget(
                    List::new(items).highlight_style(Style::default().bg(theme.selection)),
                    list,
                    &mut state,
                );
            }
        }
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
    let taken = r.vscode.iter().filter(|v| v.onboarded).count();
    if taken > 0 {
        parts.push(format!("{taken} VS Code launch config(s) as apps"));
    }
    let setups = r.vscode.iter().filter(|v| v.debug_of.is_some()).count();
    if setups > 0 {
        parts.push(format!("{setups} as an app's debug setup"));
    }
    parts.join(" · ")
}

const APPS_ROWS: &[Key] = &[
    k("Enter", "next", "next: is it a library?"),
    k(
        "Space",
        "on/off",
        "turn the app (or launch config) on or off",
    ),
    k("v", "role", "service or task"),
    k("Esc", "discard", "discard the onboarding"),
    quiet("j/k, Down/Up", "move"),
];

const LIBRARY_ROWS: &[Key] = &[
    k("y, Y", "library", "a library: store it now"),
    k("n, N, Enter", "it runs", "it runs: next"),
    k("Esc", "back", "the step before"),
];

const ENV_FILE_ROWS: &[Key] = &[
    k("Enter", "next", "use the file, next"),
    k(
        "Up, Down",
        "pick",
        "pick a file (Home / End: the first / last)",
    ),
    k(TYPE, "filter", "filter the files, or type a path"),
    k("Esc", "back", "the step before"),
];

const GITHUB_ROWS: &[Key] = &[
    k("Enter", "next", "use the GitHub repo, next"),
    k(TYPE, "repo", "the GitHub repo (read from the git config)"),
    k("Esc", "back", "the step before"),
];

const GITOPS_ROWS: &[Key] = &[
    k("Enter", "onboard", "onboard (empty: no gitops for now)"),
    k(TYPE, "gitops", "the gitops folder, repo or URL"),
    k("Esc", "back", "the step before"),
];

const WORKING_ROWS: &[Key] = &[k("Esc", "stop", "stop waiting (the field stays)")];

const PICK_ROWS: &[Key] = &[
    k("Enter", "use it", "use the folder picked"),
    k("Up, Down", "pick", "pick a folder"),
    k(TYPE, "filter", "filter the folders"),
    k("Esc", "back", "back to the field"),
];

/// Onboarding: the apps found.
pub static APPS: Table = Table {
    here: "popup › onboard apps",
    parts: &[APPS_ROWS],
};

/// Onboarding: library or not.
pub static LIBRARY: Table = Table {
    here: "popup › onboard library",
    parts: &[LIBRARY_ROWS],
};

/// Onboarding: the env file.
pub static ENV_FILE: Table = Table {
    here: "popup › onboard env file",
    parts: &[ENV_FILE_ROWS],
};

/// Onboarding: the GitHub repo.
pub static GITHUB: Table = Table {
    here: "popup › onboard GitHub",
    parts: &[GITHUB_ROWS],
};

/// Onboarding: the gitops folder.
pub static GITOPS: Table = Table {
    here: "popup › onboard gitops",
    parts: &[GITOPS_ROWS],
};

/// Onboarding: gitops being looked up.
pub static WORKING: Table = Table {
    here: "popup › onboard looking",
    parts: &[WORKING_ROWS],
};

/// Onboarding: a gitops folder to pick.
pub static PICK: Table = Table {
    here: "popup › onboard pick",
    parts: &[PICK_ROWS],
};

impl View<Msg> for DraftReview {
    fn title(&self) -> &str {
        "onboard"
    }

    fn captures_input(&self) -> bool {
        true
    }

    fn keys(&self) -> &'static Table {
        match self.step {
            Step::Apps => &APPS,
            Step::Library => &LIBRARY,
            Step::EnvFile => &ENV_FILE,
            Step::Github => &GITHUB,
            Step::Gitops => match self.gstate {
                Gitops::Asking => &GITOPS,
                Gitops::Working { .. } => &WORKING,
                Gitops::Pick { .. } => &PICK,
            },
        }
    }

    fn on_tick(&mut self) {
        if matches!(self.gstate, Gitops::Working { .. }) {
            self.spinner.tick();
        }
    }

    fn poll(&mut self) -> bool {
        let Gitops::Working { rx, .. } = &self.gstate else {
            return false;
        };
        match rx.try_recv() {
            Ok(r) => {
                self.located(r);
                true
            }
            Err(mpsc::TryRecvError::Empty) => false,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.gstate = Gitops::Asking;
                self.error = Some("the lookup stopped without an answer; try again".into());
                true
            }
        }
    }

    fn take_goto(&mut self) -> Option<usize> {
        self.goto.take()
    }

    fn render(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let w = (area.width * 9 / 10).clamp(40.min(area.width), 120);
        let body = match self.step {
            Step::Apps => {
                self.rows().len().max(2) as u16 + self.draft.notes.len().min(6) as u16 + 1
            }
            Step::EnvFile => self.env_found.len() as u16 + 12,
            // Room for the error, which names what was looked for.
            Step::Gitops => match &self.gstate {
                Gitops::Pick { options, .. } => (options.len() as u16 + 7).max(20),
                _ => 20,
            },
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
        let [steps, _gap, body, foot] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .areas(inner);
        f.render_widget(Paragraph::new(self.step_line(theme)), steps);
        let muted = Style::default().fg(theme.muted);
        let foot_text = View::<Msg>::keys(self).footer();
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
                    None,
                )
            }
            Step::EnvFile => self.render_env(f, body, theme),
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
                self.render_question(f, body, theme, text, Some(&self.github), Vec::new(), None)
            }
            Step::Gitops => self.render_gitops(f, body, theme),
        }
    }

    fn on_key(&mut self, key: KeyEvent) -> KeyOutcome<Msg> {
        if key.code == KeyCode::Esc {
            if self.step == Step::Gitops {
                match self.gstate {
                    Gitops::Asking => {}
                    // Stop waiting / leave the list: the field as it was.
                    _ => {
                        self.gstate = Gitops::Asking;
                        return KeyOutcome::Consumed;
                    }
                }
            }
            return self.back();
        }
        match self.step {
            Step::Apps => {
                match key.code {
                    KeyCode::Enter => self.step = Step::Library,
                    c => self.apps_key(c),
                }
                KeyOutcome::Consumed
            }
            Step::Library => match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') => self.library_now(),
                KeyCode::Enter if self.no_apps() => self.library_now(),
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Enter => {
                    self.step = Step::EnvFile;
                    KeyOutcome::Consumed
                }
                _ => KeyOutcome::Consumed,
            },
            Step::EnvFile => {
                let n = self.env_rows().len() + 1;
                match key.code {
                    KeyCode::Enter => self.env_enter(),
                    KeyCode::Down => self.env_cursor = (self.env_cursor + 1).min(n - 1),
                    KeyCode::Up => self.env_cursor = self.env_cursor.saturating_sub(1),
                    KeyCode::Home if self.env_edit.text().is_empty() => self.env_cursor = 0,
                    KeyCode::End if self.env_edit.text().is_empty() => self.env_cursor = n - 1,
                    _ => {
                        if self.env_edit.on_key(key) {
                            self.error = None;
                            self.env_cursor = 0;
                        }
                    }
                }
                KeyOutcome::Consumed
            }
            Step::Github => {
                if key.code == KeyCode::Enter {
                    self.step = Step::Gitops;
                } else {
                    self.github.on_key(key);
                }
                KeyOutcome::Consumed
            }
            Step::Gitops => match &mut self.gstate {
                Gitops::Asking => {
                    if key.code == KeyCode::Enter {
                        return self.gitops_enter();
                    }
                    if self.gitops.on_key(key) {
                        self.error = None;
                    }
                    KeyOutcome::Consumed
                }
                Gitops::Working { .. } => KeyOutcome::Consumed,
                Gitops::Pick {
                    options,
                    filter,
                    cursor,
                    ..
                } => {
                    let rows = Self::pick_rows(options, filter);
                    match key.code {
                        KeyCode::Enter => {
                            if let Some(i) = rows.get(*cursor) {
                                let input = options[*i].input.clone();
                                self.start_locate(input);
                            }
                        }
                        KeyCode::Down if !rows.is_empty() => {
                            *cursor = (*cursor + 1).min(rows.len() - 1);
                        }
                        KeyCode::Up => *cursor = cursor.saturating_sub(1),
                        _ => {
                            if filter.on_key(key) {
                                *cursor = 0;
                            }
                        }
                    }
                    KeyOutcome::Consumed
                }
            },
        }
    }

    fn on_paste(&mut self, s: &str) -> bool {
        let s = clean(s);
        match self.step {
            Step::EnvFile => {
                self.env_edit.insert(&s);
                self.env_cursor = 0;
            }
            Step::Github => self.github.insert(&s),
            Step::Gitops => match &mut self.gstate {
                Gitops::Asking => self.gitops.insert(&s),
                Gitops::Pick { filter, cursor, .. } => {
                    filter.insert(&s);
                    *cursor = 0;
                }
                Gitops::Working { .. } => return false,
            },
            _ => return false,
        }
        self.error = None;
        true
    }
}

impl DraftReview {
    /// `y` (or Enter with no apps) on the library step: stored now.
    fn library_now(&mut self) -> KeyOutcome<Msg> {
        match self.store(true, Located::Empty) {
            Ok(()) => KeyOutcome::Goto(super::PROJECTS),
            Err(()) => KeyOutcome::Consumed,
        }
    }
}
