//! Work tab 1: the selected story — its text, your plan outline and
//! instructions, the repos it is worked on in, and the keys that move
//! it along: `s` pick it up (the Agent tab's chat asks for the repos
//! and the planning questions, writes the plan, then `s` starts the
//! agent: see [`super::pickup`]), `p` pick repos from a list (or clone
//! one), `w` write the plan file (`.issei/<KEY>.md` in the first repo)
//! and show it in the Agent tab, `e` edit the text here (Esc saves),
//! `r` fetch it again, `b` open kludge's Git tab on a repo (where
//! branches are made), `x` mark done.

use crate::tui::keys::{Key, TYPE, Table, k, quiet};
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Paragraph, Wrap},
};

use crate::{
    model::{StoryRepo, StoryState},
    tui::{
        app::{KeyOutcome, SuspendJob, View},
        event::UiSender,
        msg::{ConfirmId, Msg, PickId, PromptId},
        theme::Theme,
        widgets::{Confirm, Picker, Prompt, TextArea, plain},
        workspace::Shared,
    },
    work::{BriefPurpose, WorkEvent, kludge_cli, plan},
};

use super::{
    AGENT, Nav, PAGE, empty_hint, nav,
    pickup::{self, Step},
    stories::{fetch_selected, split_story_text, story_text},
    with_notice,
};

pub struct StoryView {
    ws: Shared,
    tx: UiSender<Msg>,
    scroll: u16,
    pending: Option<Box<dyn View<Msg>>>,
    /// A foreground job opened from a message handler (kludge's Git
    /// tab on the repo a picker chose).
    suspend: Option<SuspendJob<Msg>>,
    /// The story's text being edited: (story id, the field).
    editing: Option<(i64, TextArea)>,
}

impl StoryView {
    pub fn new(ws: Shared, tx: UiSender<Msg>) -> Self {
        Self {
            ws,
            tx,
            scroll: 0,
            pending: None,
            suspend: None,
            editing: None,
        }
    }

    fn pick_repos(&mut self) -> KeyOutcome<Msg> {
        let ws = self.ws.borrow();
        let Some(story) = ws.story() else {
            return KeyOutcome::Consumed;
        };
        let story_id = story.id.unwrap_or_default();
        let project_ids: Vec<i64> = ws.projects.iter().filter_map(|p| p.id).collect();
        let mut items: Vec<String> = ws
            .projects
            .iter()
            .map(|p| format!("{:<16} {}", p.slug, p.root.display()))
            .collect();
        let mut checked: Vec<bool> = ws
            .projects
            .iter()
            .map(|p| story.repos.iter().any(|r| Some(r.project_id) == p.id))
            .collect();
        items.push("+ clone a repo by URL…".into());
        checked.push(false);
        let tx = self.tx.clone();
        drop(ws);
        KeyOutcome::Overlay(Box::new(Picker::new(
            "repos this story touches",
            items,
            checked,
            tx,
            move |picked| {
                Some(Msg::Picked(
                    PickId::StoryRepos {
                        story_id,
                        project_ids,
                    },
                    picked,
                ))
            },
        )))
    }

    fn repos_picked(&mut self, story_id: i64, project_ids: &[i64], picked: &[usize]) {
        let clone_wanted = picked.contains(&project_ids.len());
        let mut ws = self.ws.borrow_mut();
        let Some(story) = ws.stories.iter().find(|s| s.id == Some(story_id)).cloned() else {
            return;
        };
        let repos: Vec<StoryRepo> = picked
            .iter()
            .filter_map(|&i| project_ids.get(i).copied())
            .filter_map(|pid| {
                let p = ws.projects.iter().find(|p| p.id == Some(pid))?;
                Some(StoryRepo {
                    project_id: pid,
                    slug: p.slug.clone(),
                    root: p.root.clone(),
                    branch: story
                        .repos
                        .iter()
                        .find(|r| r.project_id == pid)
                        .and_then(|r| r.branch.clone()),
                })
            })
            .collect();
        if let Err(e) = ws.db.set_story_repos(story_id, &repos) {
            ws.error(e.to_string());
            return;
        }
        ws.notice(format!("{}: {} repo(s)", story.key, repos.len()));
        let _ = ws.reload();
        drop(ws);
        self.tx.app(Msg::Reload);
        if clone_wanted {
            let tx = self.tx.clone();
            let into = pickup::clone_dir(&self.ws);
            self.pending = Some(Box::new(
                Prompt::new("clone a repo: git URL", "", tx, move |v| {
                    Some(Msg::Prompt(PromptId::CloneUrl { story_id }, v))
                })
                .hint(format!(
                    "cloned under {} (Settings → work: clone dir)",
                    into.display()
                )),
            ));
        }
    }

    fn toggle_done(&mut self) {
        let mut ws = self.ws.borrow_mut();
        let Some(s) = ws.story().cloned() else {
            return;
        };
        let next = if s.state == StoryState::Done {
            if s.repos.is_empty() {
                StoryState::New
            } else {
                StoryState::Prepared
            }
        } else {
            StoryState::Done
        };
        let _ = ws.db.set_story_state(s.id.unwrap_or_default(), next);
        let _ = ws.reload();
        ws.notice(format!("{}: {}", s.key, next.as_str()));
    }

    /// `e` (or a story just added by hand): its text in the field.
    fn edit_text(&mut self, story_id: i64) {
        let mut ws = self.ws.borrow_mut();
        let Some(i) = ws.stories.iter().position(|s| s.id == Some(story_id)) else {
            return;
        };
        ws.select_story(i);
        ws.wside.focus = false;
        let text = story_text(&ws.stories[i]);
        let key = ws.stories[i].key.clone();
        ws.notice(format!(
            "{key}: first line = summary, the rest = description; Esc saves"
        ));
        self.editing = Some((story_id, TextArea::new(&text)));
    }

    /// Esc while editing: the field's text goes to the store; a story
    /// that just got its text is picked up.
    fn save_text(&mut self) {
        let Some((story_id, area)) = self.editing.take() else {
            return;
        };
        let mut ws = self.ws.borrow_mut();
        let Some(mut story) = ws.stories.iter().find(|s| s.id == Some(story_id)).cloned() else {
            return;
        };
        let (summary, description) = split_story_text(&area.text());
        if summary.is_empty() && description.is_empty() {
            ws.notice(format!(
                "{}: story text unchanged (nothing written)",
                story.key
            ));
            return;
        }
        if summary == story.summary && description == story.description {
            ws.notice(format!("{}: story unchanged", story.key));
            return;
        }
        story.summary = summary;
        story.description = description;
        let saved = ws.db.update_story(&story);
        match &saved {
            Ok(()) => ws.notice(format!("{}: story saved", story.key)),
            Err(e) => ws.error(e.to_string()),
        }
        let _ = ws.reload();
        drop(ws);
        self.tx.app(Msg::Reload);
        if saved.is_ok() {
            pickup::offer(&self.ws, &self.tx, story_id);
        }
    }

    /// `b`: kludge's Git tab on the story's repo (a picker first when
    /// there are several).
    fn branches(&mut self) -> KeyOutcome<Msg> {
        let story = self.ws.borrow().story().cloned();
        let Some(story) = story else {
            return KeyOutcome::Consumed;
        };
        match story.repos.len() {
            0 => {
                self.ws
                    .borrow_mut()
                    .error("no repos yet (s asks for them, p picks them)");
                KeyOutcome::Consumed
            }
            1 => match self.git_tab(&story.repos[0]) {
                Some(job) => KeyOutcome::Suspend(job),
                None => KeyOutcome::Consumed,
            },
            _ => {
                let story_id = story.id.unwrap_or_default();
                let items = story
                    .repos
                    .iter()
                    .map(|r| format!("{:<16} {}", r.slug, r.root.display()))
                    .collect();
                KeyOutcome::Overlay(Box::new(
                    Picker::new(
                        "kludge's Git tab on which repo?",
                        items,
                        Vec::new(),
                        self.tx.clone(),
                        move |picked| Some(Msg::Picked(PickId::KludgeRepo { story_id }, picked)),
                    )
                    .single(),
                ))
            }
        }
    }

    /// The job that runs kludge's Git tab in `repo`, or `None` with a
    /// notice (kludge not on PATH). A repo dir in no git repo is said
    /// so, and opened all the same.
    fn git_tab(&self, repo: &StoryRepo) -> Option<SuspendJob<Msg>> {
        let command = kludge_cli::command(&self.ws.borrow().cfg.work);
        let tab = match kludge_cli::git_tab(&command, &repo.root) {
            Ok(t) => t,
            Err(why) => {
                self.ws.borrow_mut().notice(why);
                return None;
            }
        };
        if crate::work::git::dirs(&repo.root).is_none() {
            self.ws.borrow_mut().notice(format!(
                "{} is not in a git repo; kludge's Git tab has nothing to show there",
                repo.root.display()
            ));
        }
        Some(Box::new(move || Msg::KludgeDone {
            error: kludge_cli::run_git_tab(&tab),
        }))
    }
}

const WORK_ROWS: &[Key] = &[
    k("s", "pick up", "pick up: repos, questions, plan, agent"),
    k("p", "repos", "pick repos, or clone one by its git URL"),
    k("e", "edit", "edit the story text here (Esc saves)"),
    k("w", "plan", "write the plan, show it in the agent pane"),
    k(
        "b",
        "git",
        "kludge's Git tab on a repo: make branches there",
    ),
    k(
        "r",
        "fetch",
        "fetch again (asks before replacing your edits)",
    ),
    k("x", "done", "mark the story done, or not"),
    k("h, Left, Esc", "list", "back to the stories list"),
];

/// A text area's keys while it is typed into (the story text, the plan).
pub const TEXT_ROWS: &[Key] = &[
    k(TYPE, "text", "type the text"),
    k("Esc", "save", "save the text, stop editing"),
    quiet("Enter", "a new line"),
    quiet("Backspace, Delete", "delete a character"),
    quiet("Left/Right/Up/Down, Home, End, PgUp, PgDn", "move"),
];

/// The story's work pane.
pub static WORK: Table = Table {
    here: "stories › story",
    parts: &[WORK_ROWS, super::stories::PANE],
};

/// The story text being edited.
pub static EDIT: Table = Table {
    here: "stories › story text",
    parts: &[TEXT_ROWS],
};

impl View<Msg> for StoryView {
    fn title(&self) -> &str {
        "story"
    }

    fn keys(&self) -> &'static Table {
        if self.editing.is_some() { &EDIT } else { &WORK }
    }

    fn captures_input(&self) -> bool {
        self.editing.is_some()
    }

    fn take_overlay(&mut self) -> Option<Box<dyn View<Msg>>> {
        self.pending.take()
    }

    fn take_suspend(&mut self) -> Option<SuspendJob<Msg>> {
        self.suspend.take()
    }

    fn render(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let ws = self.ws.borrow();
        let area = with_notice(f, area, &ws, theme);
        let Some(story) = ws.story() else {
            if let Some(j) = ws.mine_selected() {
                // A Jira row: what Jira said, and how to go on.
                let block = Block::bordered()
                    .title(crate::tui::text::truncate(
                        &format!(" {} · {} ", j.key, j.status.as_deref().unwrap_or("-")),
                        area.width.saturating_sub(2) as usize,
                    ))
                    .border_style(Style::default().fg(theme.muted));
                let muted = Style::default().fg(theme.muted);
                f.render_widget(
                    ratatui::widgets::Paragraph::new(vec![
                        Line::from(j.summary.clone()),
                        Line::from(""),
                        Line::from(Span::styled("in your Jira, not added yet", muted)),
                        Line::from(Span::styled(
                            "Enter or a in the list adds it; then s picks it up",
                            muted,
                        )),
                    ])
                    .wrap(ratatui::widgets::Wrap { trim: false })
                    .block(block),
                    area,
                );
                return;
            }
            empty_hint(
                f,
                area,
                "no story: a adds one from Jira, n writes one",
                theme,
            );
            return;
        };
        let title = format!(" {} ", story.title());
        let block = Block::bordered()
            .title(crate::tui::text::truncate(
                &title,
                area.width.saturating_sub(2) as usize,
            ))
            .border_style(Style::default().fg(theme.muted));
        let inner = block.inner(area);
        f.render_widget(block, area);
        let repo_h = (story.repos.len() as u16 + 2).clamp(3, 8);
        let [head, body, repos] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Min(3),
            Constraint::Length(repo_h),
        ])
        .areas(inner);
        let muted = Style::default().fg(theme.muted);
        let mut meta = vec![
            Span::styled("state ", muted),
            Span::styled(
                format!(
                    "{} {}",
                    super::stories::state_glyph(story.state),
                    story.state.as_str()
                ),
                Style::default().fg(super::stories::state_color(story.state, theme)),
            ),
        ];
        if let Some(s) = &story.status {
            meta.push(Span::styled("   jira ", muted));
            meta.push(Span::raw(s.clone()));
        }
        if let Some(t) = &story.issue_type {
            meta.push(Span::styled("   type ", muted));
            meta.push(Span::raw(t.clone()));
        }
        meta.push(Span::styled("   source ", muted));
        meta.push(Span::raw(story.source.as_str()));
        if let Some(a) = ws.agent_for_selected() {
            meta.push(Span::styled("   agent ", muted));
            meta.push(Span::styled(
                if a.alive {
                    if a.busy { "working" } else { "idle" }
                } else {
                    "stopped"
                },
                Style::default().fg(theme.accent),
            ));
        }
        let url_line = Line::from(Span::styled(
            story.url.clone().unwrap_or_else(|| "no URL".into()),
            muted,
        ));
        f.render_widget(Paragraph::new(vec![Line::from(meta), url_line]), head);

        if let Some((id, area)) = self.editing.as_mut()
            && story.id == Some(*id)
        {
            let block = Block::bordered()
                .title(" editing: first line = summary, the rest = description; Esc saves ")
                .border_style(Style::default().fg(theme.accent));
            let ed = block.inner(body);
            f.render_widget(block, body);
            area.render(f, ed, Style::default(), true);
        } else {
            let mut text = if story.description.trim().is_empty() {
                "no description yet: e writes it here, r fetches it again".to_string()
            } else {
                story.description.clone()
            };
            let answers = crate::work::intake::answers(&story.notes);
            if !answers.is_empty() {
                text.push_str("\n\nYour plan outline:\n");
                for (h, a) in &answers {
                    text.push_str(&format!("{h}: {a}\n"));
                }
            }
            let instructions = crate::work::intake::instructions(&story.notes);
            if !instructions.is_empty() {
                text.push_str("\n\nYour instructions:\n");
                for l in &instructions {
                    text.push_str(&format!("- {l}\n"));
                }
            }
            let desc_block = Block::bordered().title(" description ").border_style(muted);
            let desc_inner = desc_block.inner(body);
            f.render_widget(desc_block, body);
            let lines = super::wrap_words(&text, desc_inner.width as usize).len() as u16;
            let max_scroll = lines.saturating_sub(desc_inner.height);
            if self.scroll > max_scroll {
                self.scroll = max_scroll;
            }
            f.render_widget(
                Paragraph::new(text)
                    .wrap(Wrap { trim: false })
                    .scroll((self.scroll, 0)),
                desc_inner,
            );
        }

        let repo_block = Block::bordered()
            .title(format!(" repos ({}) ", story.repos.len()))
            .border_style(muted);
        let repo_inner = repo_block.inner(repos);
        f.render_widget(repo_block, repos);
        if story.repos.is_empty() {
            f.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    crate::tui::text::truncate(
                        "none yet: s asks for them in the chat, p picks from a list",
                        repo_inner.width as usize,
                    ),
                    muted,
                ))),
                repo_inner,
            );
        } else {
            let w = repo_inner.width as usize;
            let lines: Vec<Line> = story
                .repos
                .iter()
                .map(|r| {
                    Line::from(vec![
                        Span::styled(
                            format!("{:<14} ", crate::tui::text::truncate(&r.slug, 14)),
                            Style::default().add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(
                            crate::tui::text::truncate_middle(
                                &r.root.display().to_string(),
                                w.saturating_sub(15).max(8),
                            ),
                            muted,
                        ),
                    ])
                })
                .collect();
            f.render_widget(Paragraph::new(lines), repo_inner);
        }
    }

    fn on_key(&mut self, key: KeyEvent) -> KeyOutcome<Msg> {
        if let Some((_, area)) = self.editing.as_mut() {
            if key.code == KeyCode::Esc {
                self.save_text();
            } else {
                area.on_key(key);
            }
            return KeyOutcome::Consumed;
        }
        if !plain(&key) {
            return KeyOutcome::Pass;
        }
        if let Some(nv) = nav(&key) {
            match nv {
                Nav::Down => self.scroll = self.scroll.saturating_add(1),
                Nav::Up => self.scroll = self.scroll.saturating_sub(1),
                Nav::PageDown => self.scroll = self.scroll.saturating_add(PAGE as u16),
                Nav::PageUp => self.scroll = self.scroll.saturating_sub(PAGE as u16),
                Nav::Top => self.scroll = 0,
                Nav::Bottom => {}
                Nav::Left | Nav::Right => return KeyOutcome::Pass,
            }
            return KeyOutcome::Consumed;
        }
        match key.code {
            KeyCode::Char('p') => return self.pick_repos(),
            KeyCode::Char('b') => return self.branches(),
            KeyCode::Char('s') => {
                return match pickup::pick_up(&self.ws, &self.tx) {
                    Ok(step) => {
                        if step == Step::Intake
                            && let Some(id) = self.ws.borrow().story().and_then(|s| s.id)
                        {
                            self.tx.app(Msg::PickUp(id));
                        }
                        KeyOutcome::Goto(AGENT)
                    }
                    Err(e) => {
                        self.ws.borrow_mut().error(e);
                        KeyOutcome::Consumed
                    }
                };
            }
            KeyCode::Char('e') => {
                let id = self.ws.borrow().story().and_then(|s| s.id);
                if let Some(id) = id {
                    self.edit_text(id);
                }
            }
            KeyCode::Char('w') => return self.write_plan(),
            KeyCode::Char('r') => fetch_selected(&self.ws),
            KeyCode::Char('x') => self.toggle_done(),
            _ => return KeyOutcome::Pass,
        }
        KeyOutcome::Consumed
    }

    fn on_paste(&mut self, s: &str) -> bool {
        if let Some((_, area)) = self.editing.as_mut() {
            area.insert(s);
            return true;
        }
        false
    }

    fn on_msg(&mut self, msg: &Msg) -> bool {
        match msg {
            Msg::Picked(
                PickId::StoryRepos {
                    story_id,
                    project_ids,
                },
                Some(picked),
            ) => {
                self.repos_picked(*story_id, project_ids, picked);
                true
            }
            Msg::Picked(PickId::KludgeRepo { story_id }, Some(picked)) => {
                let repo = self
                    .ws
                    .borrow()
                    .stories
                    .iter()
                    .find(|s| s.id == Some(*story_id))
                    .and_then(|s| picked.first().and_then(|&i| s.repos.get(i).cloned()));
                if let Some(r) = repo {
                    self.suspend = self.git_tab(&r);
                }
                true
            }
            Msg::KludgeDone { error } => {
                if let Some(e) = error {
                    self.ws.borrow_mut().error(e.clone());
                }
                true
            }
            Msg::EditStory(id) => {
                self.edit_text(*id);
                true
            }
            Msg::Prompt(PromptId::CloneUrl { story_id }, Some(url)) if !url.trim().is_empty() => {
                let into = pickup::clone_dir(&self.ws);
                let mut ws = self.ws.borrow_mut();
                if let Some(e) = &ws.engine {
                    e.clone_repo(*story_id, url.trim().to_string(), into.clone());
                    ws.notice(format!("cloning {} into {}…", url.trim(), into.display()));
                }
                true
            }
            Msg::Work(WorkEvent::Cloned {
                story_id,
                url,
                result,
            }) => {
                pickup::cloned(&self.ws, &self.tx, *story_id, url, result);
                true
            }
            Msg::Work(WorkEvent::Scanned {
                story_id,
                path,
                result,
            }) => {
                pickup::scanned(&self.ws, &self.tx, *story_id, path, result);
                true
            }
            Msg::Work(WorkEvent::KludgeRoots { roots }) => {
                self.ws.borrow_mut().kludge_roots = Some(roots.clone());
                true
            }
            Msg::Confirm(ConfirmId::OverwritePlan(story_id), yes) => {
                // Yes: rewrite from the story; no: show it as it is.
                if *yes {
                    if let Err(e) = pickup::write_plan(&self.ws, &self.tx, *story_id, true) {
                        self.ws.borrow_mut().error(e);
                    }
                } else {
                    self.tx.app(Msg::PlanReady(*story_id));
                }
                true
            }
            Msg::Work(WorkEvent::Brief {
                story_id,
                purpose: BriefPurpose::Write { force },
                doc,
                used,
            }) => {
                pickup::plan_written(&self.ws, &self.tx, *story_id, *force, doc, used);
                true
            }
            Msg::Reload => {
                self.scroll = 0;
                false
            }
            _ => false,
        }
    }
}

impl StoryView {
    /// `w`: the plan file for the selected story — written from the
    /// story when it is not there, else a Confirm: rewrite it, or show
    /// it as it is. Either way the Agent tab shows it.
    fn write_plan(&mut self) -> KeyOutcome<Msg> {
        let story = self.ws.borrow().story().cloned();
        let Some(story) = story else {
            return KeyOutcome::Consumed;
        };
        let Some(story_id) = story.id else {
            return KeyOutcome::Consumed;
        };
        if let Some(first) = story.repos.first()
            && plan::exists(&first.root, &story.key)
        {
            let rel = plan::rel(&story.key);
            let tx = self.tx.clone();
            return KeyOutcome::Overlay(Box::new(Confirm::new(
                "plan file",
                format!(
                    "`{rel}` exists in {}. Rewrite it from the story? Your edits there are lost; n shows it as it is.",
                    first.slug
                ),
                true,
                tx,
                move |yes| Some(Msg::Confirm(ConfirmId::OverwritePlan(story_id), yes)),
            )));
        }
        if let Err(e) = pickup::write_plan(&self.ws, &self.tx, story_id, false) {
            self.ws.borrow_mut().error(e);
        }
        KeyOutcome::Consumed
    }
}
