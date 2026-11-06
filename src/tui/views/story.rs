//! Work tab 1: the selected story — its text, your instructions, the
//! repos it is worked on in with their branches, and the keys that
//! move it along: `s` pick it up (the chat asks for repos and
//! instructions, cuts the branches, starts the agent: see
//! [`super::pickup`]), `p` pick repos from a list (or clone one), `b`
//! branches only, `w` write the plan file (`.issei/<KEY>.md` in the
//! first repo) and open it, `e` edit the text, `r` fetch it again, `x`
//! mark done.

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
        widgets::{Confirm, Picker, Prompt, plain},
        workspace::Shared,
    },
    work::{BriefPurpose, WorkEvent, knowledge::Used, plan},
};

use super::{
    AGENT, Nav, PAGE, empty_hint, nav,
    pickup::{self, Step},
    stories::{editor_job, fetch_selected},
    with_notice,
};

pub struct StoryView {
    ws: Shared,
    tx: UiSender<Msg>,
    scroll: u16,
    pending: Option<Box<dyn View<Msg>>>,
    /// An editor job opened from a message handler (the plan file).
    suspend: Option<SuspendJob<Msg>>,
}

impl StoryView {
    pub fn new(ws: Shared, tx: UiSender<Msg>) -> Self {
        Self {
            ws,
            tx,
            scroll: 0,
            pending: None,
            suspend: None,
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
            if s.repos.iter().all(|r| r.branch.is_some()) && !s.repos.is_empty() {
                StoryState::Prepared
            } else {
                StoryState::New
            }
        } else {
            StoryState::Done
        };
        let _ = ws.db.set_story_state(s.id.unwrap_or_default(), next);
        let _ = ws.reload();
        ws.notice(format!("{}: {}", s.key, next.as_str()));
    }
}

impl View<Msg> for StoryView {
    fn title(&self) -> &str {
        "story"
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("s", "pick up: repos, branches, agent"),
            ("p", "pick repos"),
            ("b", "branches"),
            ("w", "write plan"),
            ("e", "edit text"),
            ("r", "fetch again"),
            ("x", "done"),
            ("j/k", "scroll"),
        ]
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

        let mut text = if story.description.trim().is_empty() {
            "no description yet: e opens it in your editor, r fetches it again".to_string()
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

        let repo_block = Block::bordered()
            .title(format!(" repos ({}) ", story.repos.len()))
            .border_style(muted);
        let repo_inner = repo_block.inner(repos);
        f.render_widget(repo_block, repos);
        if story.repos.is_empty() {
            f.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    "none yet: s asks for them in the chat, p picks from a list",
                    muted,
                ))),
                repo_inner,
            );
        } else {
            let preparing: Vec<&String> = ws
                .preparing
                .iter()
                .filter(|(id, _)| Some(*id) == story.id)
                .map(|(_, s)| s)
                .collect();
            let w = repo_inner.width as usize;
            let lines: Vec<Line> = story
                .repos
                .iter()
                .map(|r| {
                    let branch = match &r.branch {
                        _ if preparing.contains(&&r.slug) => "preparing…".to_string(),
                        Some(b) => b.clone(),
                        None => "— (b)".to_string(),
                    };
                    let style = if r.branch.is_some() {
                        Style::default().fg(theme.ok)
                    } else {
                        muted
                    };
                    Line::from(vec![
                        Span::styled(
                            format!("{:<14} ", crate::tui::text::truncate(&r.slug, 14)),
                            Style::default().add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(
                            format!(
                                "{:<w$} ",
                                crate::tui::text::truncate_middle(
                                    &r.root.display().to_string(),
                                    (w / 2).max(8)
                                ),
                                w = (w / 2).max(8)
                            ),
                            muted,
                        ),
                        Span::styled(branch, style),
                    ])
                })
                .collect();
            f.render_widget(Paragraph::new(lines), repo_inner);
        }
    }

    fn on_key(&mut self, key: KeyEvent) -> KeyOutcome<Msg> {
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
            KeyCode::Char('b') => {
                if let Err(e) = pickup::prepare_branches(&self.ws) {
                    self.ws.borrow_mut().error(e);
                }
            }
            KeyCode::Char('s') => {
                return match pickup::pick_up(&self.ws) {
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
                let story = self.ws.borrow().story().cloned();
                if let Some(s) = story
                    && let Some(job) = super::stories::edit_story_job(&self.ws, &s)
                {
                    return KeyOutcome::Suspend(job);
                }
            }
            KeyCode::Char('w') => return self.write_plan(),
            KeyCode::Char('r') => fetch_selected(&self.ws),
            KeyCode::Char('x') => self.toggle_done(),
            _ => return KeyOutcome::Pass,
        }
        KeyOutcome::Consumed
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
            Msg::Work(WorkEvent::PrepStep { slug, line, .. }) => {
                self.ws.borrow_mut().notice(format!("{slug}: {line}"));
                true
            }
            Msg::Work(WorkEvent::Prepared {
                story_id,
                slug,
                branch,
                result,
            }) => {
                pickup::prepared(&self.ws, &self.tx, *story_id, slug, branch, result);
                true
            }
            Msg::Confirm(ConfirmId::OverwritePlan(story_id), yes) => {
                // Yes: rewrite from the story, then open; no: open as is.
                let story = self.ws.borrow().story().cloned();
                if let Some(s) = story.filter(|s| s.id == Some(*story_id)) {
                    if *yes {
                        if let KeyOutcome::Suspend(job) = self.build_plan(*story_id, true) {
                            self.suspend = Some(job);
                        }
                    } else {
                        let root = s.repos[0].root.clone();
                        self.suspend = self.open_plan_job(&root, &s.key, *story_id);
                    }
                }
                true
            }
            Msg::Work(WorkEvent::Brief {
                story_id,
                purpose,
                doc,
                used,
            }) => {
                match purpose {
                    BriefPurpose::Start => pickup::briefed(&self.ws, *story_id, doc, used),
                    BriefPurpose::Write { force } => {
                        self.suspend = self.plan_written(*story_id, *force, doc, used);
                    }
                }
                true
            }
            Msg::PlanEdited {
                story_id,
                path,
                error,
            } => {
                let mut ws = self.ws.borrow_mut();
                match error {
                    Some(e) => ws.error(format!("{}: {e}", path.display())),
                    None => {
                        let key = ws
                            .stories
                            .iter()
                            .find(|s| s.id == Some(*story_id))
                            .map(|s| s.key.clone())
                            .unwrap_or_default();
                        ws.notice(format!(
                            "{} saved; s hands it to the agent",
                            plan::rel(&key)
                        ));
                    }
                }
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
    /// story when it is not there (then opened in the editor), else a
    /// Confirm: rewrite it, or open it as it is.
    fn write_plan(&mut self) -> KeyOutcome<Msg> {
        let story = self.ws.borrow().story().cloned();
        let Some(story) = story else {
            return KeyOutcome::Consumed;
        };
        let Some(story_id) = story.id else {
            return KeyOutcome::Consumed;
        };
        let Some(first) = story.repos.first() else {
            self.ws
                .borrow_mut()
                .error("no repos yet (s asks for them): the plan file lives in the first one");
            return KeyOutcome::Consumed;
        };
        let root = first.root.clone();
        if !root.is_dir() {
            self.ws
                .borrow_mut()
                .error(format!("{} is not a directory", root.display()));
            return KeyOutcome::Consumed;
        }
        let rel = plan::rel(&story.key);
        if plan::exists(&root, &story.key) {
            let tx = self.tx.clone();
            return KeyOutcome::Overlay(Box::new(Confirm::new(
                "plan file",
                format!(
                    "`{rel}` exists in {}. Rewrite it from the story? Your edits there are lost; n opens it as it is.",
                    first.slug
                ),
                true,
                tx,
                move |yes| Some(Msg::Confirm(ConfirmId::OverwritePlan(story_id), yes)),
            )));
        }
        self.build_plan(story_id, false)
    }

    /// Build the brief and write the plan file (`force` = over an
    /// existing one), then open it: through the engine when there is
    /// one (kludge's index by vectors), else here and now (by terms).
    fn build_plan(&mut self, story_id: i64, force: bool) -> KeyOutcome<Msg> {
        let (story, cfg, has_engine) = {
            let w = self.ws.borrow();
            (
                w.stories.iter().find(|s| s.id == Some(story_id)).cloned(),
                w.cfg.work.clone(),
                w.engine.is_some(),
            )
        };
        let Some(story) = story else {
            return KeyOutcome::Consumed;
        };
        if has_engine {
            let mut w = self.ws.borrow_mut();
            w.notice(format!("{}: building the brief…", story.key));
            if let Some(e) = &w.engine {
                e.brief(cfg, story, BriefPurpose::Write { force });
            }
            return KeyOutcome::Consumed;
        }
        let doc = plan::document(&cfg, &story);
        match self.plan_written(story_id, force, &doc, &Used::Terms("no engine".into())) {
            Some(job) => KeyOutcome::Suspend(job),
            None => KeyOutcome::Consumed,
        }
    }

    /// The brief for `w` came back: write the file (unless it exists
    /// and `force` is off), then the editor job.
    fn plan_written(
        &mut self,
        story_id: i64,
        force: bool,
        doc: &str,
        used: &Used,
    ) -> Option<SuspendJob<Msg>> {
        let story = self
            .ws
            .borrow()
            .stories
            .iter()
            .find(|s| s.id == Some(story_id))
            .cloned()?;
        let root = story.repos.first()?.root.clone();
        let rel = plan::rel(&story.key);
        let written = if force {
            plan::write(&root, &story.key, doc).map(|_| true)
        } else {
            plan::ensure(&root, &story.key, || doc.to_string()).map(|(_, fresh)| fresh)
        };
        match written {
            Ok(fresh) => {
                let how = match used {
                    Used::Vectors(e) => format!(" (related code by vectors: {e})"),
                    Used::Kludge(b) => format!(" (related code from kludge: {b})"),
                    Used::Terms(_) => String::new(),
                };
                self.ws.borrow_mut().notice(if fresh {
                    format!("{rel} written in {}{how}", story.repos[0].slug)
                } else {
                    format!("{rel} kept as you left it")
                });
            }
            Err(e) => {
                self.ws.borrow_mut().error(format!("{e:#}"));
                return None;
            }
        }
        self.open_plan_job(&root, &story.key, story_id)
    }

    /// The editor on the plan file; `None` when the editor is not set.
    fn open_plan_job(
        &self,
        root: &std::path::Path,
        key: &str,
        story_id: i64,
    ) -> Option<SuspendJob<Msg>> {
        let path = plan::path(root, key);
        let argv = self
            .ws
            .borrow()
            .cfg
            .editor_argv(root, std::slice::from_ref(&path));
        if argv.first().is_none_or(|c| c.trim().is_empty()) {
            self.ws.borrow_mut().notice(format!(
                "{} written; no editor set (Settings → editor)",
                plan::rel(key)
            ));
            return None;
        }
        Some(editor_job(argv, move |error| Msg::PlanEdited {
            story_id,
            path,
            error,
        }))
    }
}
