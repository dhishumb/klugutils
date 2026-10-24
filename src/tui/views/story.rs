//! Work tab 1: the selected story — its text, the repos it is worked
//! on in with their branches, and the keys that move it along: `p`
//! pick repos (or clone one), `b` put every repo on its feature branch,
//! `w` write the plan file (`.issei/<KEY>.md` in the first repo) and
//! open it, `s` start the agent on that file, `e` edit the text, `r`
//! fetch it again, `x` mark done.

use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Paragraph, Wrap},
};

use crate::{
    model::{Project, StoryRepo, StoryState},
    tui::{
        app::{KeyOutcome, SuspendJob, View},
        event::UiSender,
        msg::{ConfirmId, Msg, PickId, PromptId},
        theme::Theme,
        widgets::{Confirm, Picker, Prompt, plain},
        workspace::Shared,
    },
    work::{
        AgentBackend, WorkEvent, acp::AgentSpec, git, local::LocalSpec, plan, prompt,
        session::AgentState,
    },
};

use super::{
    AGENT, Nav, PAGE, empty_hint, nav,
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
            let into = self.clone_dir();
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

    /// Where clones go: the setting, else the browser's start dir,
    /// else the current directory.
    fn clone_dir(&self) -> PathBuf {
        let ws = self.ws.borrow();
        let s = ws.cfg.work.clone_dir.trim();
        if !s.is_empty() {
            return PathBuf::from(super::sidebar::shellexpand_home(s));
        }
        if !ws.cfg.browse_dir.trim().is_empty() {
            return PathBuf::from(ws.cfg.browse_dir.trim());
        }
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
    }

    fn cloned(&mut self, story_id: i64, url: &str, result: &Result<PathBuf, String>) {
        let mut ws = self.ws.borrow_mut();
        let path = match result {
            Ok(p) => p.clone(),
            Err(e) => {
                ws.error(format!("clone {url}: {e}"));
                return;
            }
        };
        // Onboard it like `a`: apps and samples when there are any, a
        // bare project otherwise, so the story can still point at it.
        let cfg = ws.cfg.clone();
        let project: Result<Project, String> = match crate::detect::scan(&path, &cfg) {
            Ok(draft) if !draft.apps.is_empty() => crate::onboard::onboard(&ws.db, draft)
                .map(|(p, _)| p)
                .map_err(|e| e.to_string()),
            _ => {
                let slug = ws.db.free_slug(&path).unwrap_or_else(|_| "repo".into());
                let mut p = Project {
                    id: None,
                    slug: slug.clone(),
                    name: slug,
                    root: path.clone(),
                    apps: Vec::new(),
                    added_at: crate::db::now(),
                };
                ws.db
                    .insert_project(&mut p)
                    .map(|()| p)
                    .map_err(|e| e.to_string())
            }
        };
        let project = match project {
            Ok(p) => p,
            Err(e) => {
                ws.error(format!(
                    "cloned to {} but could not store it: {e}",
                    path.display()
                ));
                return;
            }
        };
        let Some(story) = ws.stories.iter().find(|s| s.id == Some(story_id)).cloned() else {
            return;
        };
        let mut repos = story.repos.clone();
        repos.push(StoryRepo {
            project_id: project.id.unwrap_or_default(),
            slug: project.slug.clone(),
            root: project.root.clone(),
            branch: None,
        });
        if let Err(e) = ws.db.set_story_repos(story_id, &repos) {
            ws.error(e.to_string());
            return;
        }
        ws.notice(format!(
            "cloned {} → {} ({} app(s)); added to {}",
            url,
            path.display(),
            project.apps.len(),
            story.key
        ));
        let _ = ws.reload();
        drop(ws);
        self.tx.app(Msg::Reload);
    }

    /// `b`: every repo of the story onto its branch.
    fn prepare(&mut self) {
        let mut ws = self.ws.borrow_mut();
        let Some(story) = ws.story().cloned() else {
            return;
        };
        if story.repos.is_empty() {
            ws.error("no repos chosen yet (r)");
            return;
        }
        let story_id = story.id.unwrap_or_default();
        if ws.preparing.iter().any(|(id, _)| *id == story_id) {
            ws.notice("still preparing…");
            return;
        }
        let tpl = ws.cfg.work.branch_template.clone();
        let base = ws.cfg.work.base_branch.trim().to_string();
        let base = (!base.is_empty()).then_some(base);
        for r in &story.repos {
            let branch = r.branch.clone().unwrap_or_else(|| {
                git::branch_name(
                    &tpl,
                    &story.key,
                    &story.summary,
                    story.issue_type.as_deref(),
                )
            });
            if let Some(e) = &ws.engine {
                e.prepare_repo(story_id, r.slug.clone(), &r.root, base.clone(), branch);
            }
            ws.preparing.push((story_id, r.slug.clone()));
        }
        ws.notice(format!("preparing {} repo(s)…", story.repos.len()));
    }

    fn prepared(&mut self, story_id: i64, slug: &str, branch: &str, result: &Result<(), String>) {
        let mut ws = self.ws.borrow_mut();
        ws.preparing
            .retain(|(id, s)| !(*id == story_id && s == slug));
        let Some(story) = ws.stories.iter().find(|s| s.id == Some(story_id)).cloned() else {
            return;
        };
        match result {
            Ok(()) => {
                if let Some(r) = story.repos.iter().find(|r| r.slug == slug) {
                    let _ = ws.db.set_story_branch(story_id, r.project_id, Some(branch));
                }
                ws.notice(format!("{slug} is on {branch}"));
            }
            Err(e) => ws.error(format!("{slug}: {e}")),
        }
        let _ = ws.reload();
        let done = !ws.preparing.iter().any(|(id, _)| *id == story_id);
        let all_on_branch = ws
            .stories
            .iter()
            .find(|s| s.id == Some(story_id))
            .filter(|s| !s.repos.is_empty() && s.state == StoryState::New)
            .filter(|s| s.repos.iter().all(|r| r.branch.is_some()))
            .map(|s| s.key.clone());
        if done && let Some(key) = all_on_branch {
            let _ = ws.db.set_story_state(story_id, StoryState::Prepared);
            let _ = ws.reload();
            ws.notice(format!("{key}: every repo is on its branch"));
        }
        drop(ws);
        self.tx.app(Msg::Reload);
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

/// `s`: start the agent on the selected story and hand it the story
/// prompt. Shared with the Agent tab.
pub(crate) fn start_agent(ws: &Shared) -> Result<(), String> {
    let mut w = ws.borrow_mut();
    let story = w.story().cloned().ok_or("no story selected")?;
    let story_id = story.id.ok_or("story has no id")?;
    if story.repos.is_empty() {
        return Err("pick the repos first (p)".into());
    }
    if let Some(r) = story.repos.iter().find(|r| r.branch.is_none()) {
        return Err(format!(
            "{} has no feature branch yet (b prepares them)",
            r.slug
        ));
    }
    if let Some(a) = &w.agent
        && a.alive
    {
        if a.story_id == story_id {
            return Err("the agent is already running on this story".into());
        }
        let other = w
            .stories
            .iter()
            .find(|s| s.id == Some(a.story_id))
            .map(|s| s.key.clone())
            .unwrap_or_default();
        return Err(format!(
            "the agent is busy with {other}; stop it there first (x)"
        ));
    }
    let cfg = w.cfg.work.clone();
    let backend = agent_backend(&cfg, &story.repos)?;
    let cwd = story.repos[0].root.clone();
    if !cwd.is_dir() {
        return Err(format!("{} is not a directory", cwd.display()));
    }
    // The brief: the plan file in the first repo, written now when it
    // is not there yet (w writes and opens it beforehand).
    let rel = plan::rel(&story.key);
    let (path, fresh) = plan::ensure(&cwd, &story.key, || plan::document(&cfg, &story))
        .map_err(|e| format!("{e:#}"))?;
    let doc = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let first = prompt::handover(&story.key, &rel, &cwd, &doc);
    let history = w.db.list_turns(story_id).unwrap_or_default();
    let mut state = AgentState::new(story_id, history);
    state.system(
        &w.db,
        format!(
            "starting {} in {}; the brief is {rel} ({})",
            backend.describe(),
            cwd.display(),
            if fresh {
                "written now"
            } else {
                "as you left it"
            }
        ),
    );
    let label = format!(
        "sent {}: {rel} ({}: the story, {} repo(s), the rules, the plan section)",
        story.key,
        if fresh {
            "written now"
        } else {
            "as you left it"
        },
        story.repos.len(),
    );
    state.queued = Some((first, label));
    state.root = Some(cwd.clone());
    let handle = w.engine.as_ref().map(|e| e.start_agent(backend));
    state.handle = handle;
    state.alive = state.handle.is_some();
    w.agent = Some(state);
    let _ = w.db.set_story_state(story_id, StoryState::Working);
    let _ = w.reload();
    w.notice(format!("agent starting on {}…", story.key));
    Ok(())
}

/// The agent the settings ask for; `claude` is refused.
pub(crate) fn agent_backend(
    cfg: &crate::config::WorkConfig,
    repos: &[crate::model::StoryRepo],
) -> Result<AgentBackend, String> {
    let roots: Vec<std::path::PathBuf> = repos.iter().map(|r| r.root.clone()).collect();
    let local = LocalSpec {
        servers: cfg
            .local_servers
            .iter()
            .filter_map(|s| crate::work::local::parse_server(s))
            .collect(),
        model: cfg.local_model.clone(),
        roots: roots.clone(),
        auto_approve: cfg.auto_approve,
    };
    let acp = || -> Result<AgentSpec, String> {
        if cfg.agent_command.is_empty() {
            return Err("no agent command (Settings → work: agent command)".into());
        }
        if cfg.agent_command[0]
            .rsplit('/')
            .next()
            .unwrap_or("")
            .starts_with("claude")
        {
            return Err("claude is not an option; set work: agent command to copilot --acp".into());
        }
        Ok(AgentSpec {
            command: cfg.agent_command.clone(),
            env: cfg.agent_env.clone(),
            cwd: roots[0].clone(),
            auto_approve: cfg.auto_approve,
        })
    };
    Ok(match cfg.agent.as_str() {
        "local" => {
            if local.servers.is_empty() {
                return Err("no local servers (Settings → work: local servers)".into());
            }
            AgentBackend::Local(local)
        }
        "acp" => AgentBackend::Acp(acp()?),
        _ => AgentBackend::Auto { local, acp: acp()? },
    })
}

impl View<Msg> for StoryView {
    fn title(&self) -> &str {
        "story"
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("p", "pick repos"),
            ("b", "branches"),
            ("w", "write plan"),
            ("s", "start agent"),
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

        let text = if story.description.trim().is_empty() {
            "no description yet: e opens it in your editor, f fetches it from Jira".to_string()
        } else {
            story.description.clone()
        };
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
                    "none yet: r picks stored projects or clones one",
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
            KeyCode::Char('b') => self.prepare(),
            KeyCode::Char('s') => {
                return match start_agent(&self.ws) {
                    Ok(()) => KeyOutcome::Goto(AGENT),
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
                let into = self.clone_dir();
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
                self.cloned(*story_id, url, result);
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
                self.prepared(*story_id, slug, branch, result);
                true
            }
            Msg::Confirm(ConfirmId::OverwritePlan(story_id), yes) => {
                // Yes: rewrite from the story, then open; no: open as is.
                let story = self.ws.borrow().story().cloned();
                if let Some(s) = story.filter(|s| s.id == Some(*story_id)) {
                    let root = s.repos[0].root.clone();
                    let written = if *yes {
                        let cfg = self.ws.borrow().cfg.work.clone();
                        plan::write(&root, &s.key, &plan::document(&cfg, &s))
                            .map(|_| ())
                            .map_err(|e| format!("{e:#}"))
                    } else {
                        Ok(())
                    };
                    match written {
                        Ok(()) => self.suspend = self.open_plan_job(&root, &s.key, *story_id),
                        Err(e) => self.ws.borrow_mut().error(e),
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
        let (story, cfg) = {
            let w = self.ws.borrow();
            (w.story().cloned(), w.cfg.work.clone())
        };
        let Some(story) = story else {
            return KeyOutcome::Consumed;
        };
        let Some(story_id) = story.id else {
            return KeyOutcome::Consumed;
        };
        let Some(first) = story.repos.first() else {
            self.ws
                .borrow_mut()
                .error("pick the repos first (p): the plan file lives in the first one");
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
        if let Err(e) = plan::write(&root, &story.key, &plan::document(&cfg, &story)) {
            self.ws.borrow_mut().error(format!("{e:#}"));
            return KeyOutcome::Consumed;
        }
        self.ws
            .borrow_mut()
            .notice(format!("{rel} written in {}", first.slug));
        match self.open_plan_job(&root, &story.key, story_id) {
            Some(job) => KeyOutcome::Suspend(job),
            None => KeyOutcome::Consumed,
        }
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
