//! The stories sidebar every work tab carries, and the tab wrapper
//! that draws it beside a content view (the story, the agent). The
//! shape mirrors `sidebar::ProjectTab`: moving the cursor selects, `Tab`
//! swaps focus with the content, and one wrapper (the `primary`, the
//! Story tab) owns the story bookkeeping messages.

use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, List, ListItem, ListState, Paragraph},
};

use crate::{
    model::{Story, StorySource, StoryState},
    tui::{
        app::{KeyOutcome, SuspendJob, View},
        event::{LogLine, UiSender},
        msg::{ConfirmId, Msg, PromptId},
        theme::Theme,
        widgets::{Confirm, Prompt, plain},
        workspace::Shared,
    },
    work::{WorkEvent, jira, story_api},
};

use super::{Nav, dim_cursor, nav, step};

const SIDEBAR_WIDTH: u16 = 26;

pub struct StoryTab {
    ws: Shared,
    tx: UiSender<Msg>,
    inner: Box<dyn View<Msg>>,
    primary: bool,
    pending: Option<Box<dyn View<Msg>>>,
    suspend: Option<SuspendJob<Msg>>,
    fetching: Vec<String>,
}

impl StoryTab {
    pub fn new(ws: Shared, tx: UiSender<Msg>, inner: Box<dyn View<Msg>>, primary: bool) -> Self {
        Self {
            ws,
            tx,
            inner,
            primary,
            pending: None,
            suspend: None,
            fetching: Vec::new(),
        }
    }

    fn move_cursor(&mut self, delta: isize) {
        let mut ws = self.ws.borrow_mut();
        let n = ws.stories.len();
        if n == 0 {
            return;
        }
        let next = (ws.sel_story as isize + delta).clamp(0, n as isize - 1) as usize;
        ws.select_story(next);
    }

    fn sidebar_key(&mut self, key: KeyEvent) -> KeyOutcome<Msg> {
        if let Some(nv) = nav(&key) {
            match nv {
                Nav::Right => {
                    let mut ws = self.ws.borrow_mut();
                    if ws.story().is_some() {
                        ws.wside.focus = false;
                    }
                }
                Nav::Left => {}
                nv => {
                    let (cur, n) = {
                        let ws = self.ws.borrow();
                        (ws.sel_story, ws.stories.len())
                    };
                    if let Some(next) = step(cur, n, nv) {
                        self.move_cursor(next as isize - cur as isize);
                    }
                }
            }
            return KeyOutcome::Consumed;
        }
        match key.code {
            KeyCode::Enter => {
                let mut ws = self.ws.borrow_mut();
                if ws.story().is_some() {
                    ws.wside.focus = false;
                }
            }
            KeyCode::Char('a') => {
                let tx = self.tx.clone();
                let has_api = {
                    let ws = self.ws.borrow();
                    story_api::is_set(&ws.cfg.work) || !ws.cfg.work.jira_token.trim().is_empty()
                };
                let hint = if has_api {
                    "the issue is fetched (the story API, else Jira)"
                } else {
                    "no story API or Jira token in Settings: the story is added empty and your editor opens to paste its text"
                };
                return KeyOutcome::Overlay(Box::new(
                    Prompt::new("add story: Jira key or issue URL", "", tx, |v| {
                        Some(Msg::Prompt(PromptId::StoryRef, v))
                    })
                    .hint(hint),
                ));
            }
            KeyCode::Char('n') => {
                let tx = self.tx.clone();
                return KeyOutcome::Overlay(Box::new(
                    Prompt::new("new story: a key for it", "", tx, |v| {
                        Some(Msg::Prompt(PromptId::NewStoryKey, v))
                    })
                    .hint("e.g. PAY-123 or LOCAL-1; your editor then opens for the text"),
                ));
            }
            KeyCode::Char('d') => {
                let Some(key) = self.ws.borrow().story().map(|s| s.key.clone()) else {
                    return KeyOutcome::Consumed;
                };
                let tx = self.tx.clone();
                let id = ConfirmId::DeleteStory(key.clone());
                return KeyOutcome::Overlay(Box::new(Confirm::new(
                    "remove story",
                    format!(
                        "Remove `{key}` and its transcript from the store? Repos and branches are not touched."
                    ),
                    true,
                    tx,
                    move |yes| Some(Msg::Confirm(id.clone(), yes)),
                )));
            }
            KeyCode::Char('r') => fetch_selected(&self.ws),
            _ => return KeyOutcome::Pass,
        }
        KeyOutcome::Consumed
    }

    fn render_sidebar(&self, f: &mut Frame, area: Rect, theme: &Theme) {
        let ws = self.ws.borrow();
        let focused = ws.wside.focus;
        let border = if focused { theme.accent } else { theme.muted };
        let title = if self.fetching.is_empty() {
            " stories ".to_string()
        } else {
            " stories (fetching…) ".to_string()
        };
        let block = Block::bordered()
            .title(Span::styled(
                title,
                Style::default().fg(border).add_modifier(if focused {
                    Modifier::BOLD
                } else {
                    Modifier::empty()
                }),
            ))
            .border_style(Style::default().fg(border));
        let inner = block.inner(area);
        f.render_widget(block, area);
        if ws.stories.is_empty() {
            f.render_widget(
                Paragraph::new(vec![
                    Line::from(Span::styled("no stories", Style::default().fg(theme.muted))),
                    Line::from(""),
                    Line::from(Span::styled(
                        "a  add from Jira",
                        Style::default().fg(theme.muted),
                    )),
                    Line::from(Span::styled(
                        "n  write one",
                        Style::default().fg(theme.muted),
                    )),
                ]),
                inner,
            );
            return;
        }
        let [list_area, foot] =
            Layout::vertical([Constraint::Min(1), Constraint::Length(2)]).areas(inner);
        let width = list_area.width as usize;
        let items: Vec<ListItem> = ws
            .stories
            .iter()
            .map(|s| {
                let glyph = state_glyph(s.state);
                let agent_here = ws
                    .agent
                    .as_ref()
                    .is_some_and(|a| Some(a.story_id) == s.id && a.alive);
                let mark = if agent_here { "●" } else { glyph };
                let key_w = width.saturating_sub(2).min(12);
                ListItem::new(Line::from(vec![
                    Span::styled(
                        format!("{mark} "),
                        Style::default().fg(state_color(s.state, theme)),
                    ),
                    Span::styled(
                        format!(
                            "{:<w$}",
                            crate::tui::text::truncate(&s.key, key_w),
                            w = key_w
                        ),
                        Style::default().add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!(
                            " {}",
                            crate::tui::text::truncate(&s.summary, width.saturating_sub(key_w + 3))
                        ),
                        Style::default().fg(theme.muted),
                    ),
                ]))
            })
            .collect();
        let highlight = if focused {
            Style::default().bg(theme.selection)
        } else {
            Style::default().fg(theme.accent)
        };
        let mut st = ListState::default().with_selected(Some(ws.sel_story));
        f.render_stateful_widget(
            List::new(items).highlight_style(highlight),
            list_area,
            &mut st,
        );
        let muted = Style::default().fg(theme.muted);
        let lines = if focused {
            vec![
                Line::from(Span::styled("a add  n new  d del", muted)),
                Line::from(Span::styled("r fetch  l open", muted)),
            ]
        } else {
            vec![Line::from(Span::styled("h: back to this list", muted))]
        };
        f.render_widget(Paragraph::new(lines), foot);
    }

    /// `a` with a key or URL.
    fn add_ref(&mut self, text: &str) {
        let Some(r) = jira::parse_ref(text) else {
            self.ws.borrow_mut().error(format!(
                "`{text}` is not a Jira key (PAY-123) or an issue URL"
            ));
            return;
        };
        {
            let mut ws = self.ws.borrow_mut();
            if let Some(i) = ws
                .stories
                .iter()
                .position(|s| s.key.eq_ignore_ascii_case(&r.key))
            {
                ws.select_story(i);
                ws.notice(format!("{} is stored already", r.key));
                return;
            }
        }
        let src = story_api::source(&self.ws.borrow().cfg.work, &r);
        let mut story = Story::new(r.key.clone());
        if let Some(b) = src
            .as_ref()
            .ok()
            .map(|s| s.site().to_string())
            .or_else(|| jira::site(&self.ws.borrow().cfg.work, &r))
        {
            story.url = Some(format!("{b}/browse/{}", r.key));
        }
        let mut ws = self.ws.borrow_mut();
        if let Err(e) = ws.db.insert_story(&mut story) {
            ws.error(e.to_string());
            return;
        }
        let _ = ws.reload();
        if let Some(i) = ws.stories.iter().position(|s| s.key == story.key) {
            ws.select_story(i);
        }
        match src {
            Ok(src) => {
                let cfg = ws.cfg.work.clone();
                ws.notice(format!("fetching {} from {}…", r.key, src.label()));
                if let Some(e) = &ws.engine {
                    e.fetch_story(cfg, src, r.key.clone());
                    self.fetching.push(r.key.clone());
                }
            }
            Err(why) => {
                ws.notice(format!(
                    "{} added; {why}: paste its text in the editor",
                    r.key
                ));
                drop(ws);
                self.suspend = edit_story_job(&self.ws, &story);
            }
        }
        self.tx.app(Msg::Reload);
    }

    fn new_manual(&mut self, key: &str) {
        let key = key.trim().to_uppercase();
        if key.is_empty() || key.contains(char::is_whitespace) {
            self.ws
                .borrow_mut()
                .error("a story key is one word, e.g. PAY-123");
            return;
        }
        let mut story = Story::new(key.clone());
        let mut ws = self.ws.borrow_mut();
        if let Err(e) = ws.db.insert_story(&mut story) {
            ws.error(e.to_string());
            return;
        }
        let _ = ws.reload();
        if let Some(i) = ws.stories.iter().position(|s| s.key == key) {
            ws.select_story(i);
        }
        ws.notice(format!("{key} added; write its text in the editor"));
        drop(ws);
        self.suspend = edit_story_job(&self.ws, &story);
        self.tx.app(Msg::Reload);
    }

    fn fetched(&mut self, key: &str, result: &Result<jira::Fetched, String>) {
        self.fetching.retain(|k| k != key);
        let mut ws = self.ws.borrow_mut();
        let Some(mut story) = ws.stories.iter().find(|s| s.key == key).cloned() else {
            return;
        };
        match result {
            Ok(f) => {
                story.summary = f.summary.clone();
                story.description = f.description.clone();
                story.status = f.status.clone();
                story.issue_type = f.issue_type.clone();
                story.url = Some(f.url.clone());
                story.source = StorySource::Jira;
                story.fetched_at = Some(crate::db::now());
                match ws.db.update_story(&story) {
                    Ok(()) => ws.notice(format!("{key}: {}", story.summary)),
                    Err(e) => ws.error(e.to_string()),
                }
            }
            Err(e) => ws.error(format!("{key}: {e}")),
        }
        let _ = ws.reload();
        drop(ws);
        self.tx.app(Msg::Reload);
        if result.is_ok() {
            self.pick_up(&story);
        }
    }

    /// A story that just got its text and has no repos yet goes
    /// straight to the chat: the Agent tab asks for repos and
    /// instructions (see [`super::pickup`]).
    fn pick_up(&mut self, story: &Story) {
        let Some(id) = story.id else {
            return;
        };
        let fresh = {
            let ws = self.ws.borrow();
            ws.stories
                .iter()
                .find(|s| s.id == Some(id))
                .is_some_and(|s| s.repos.is_empty() && s.state == StoryState::New)
        };
        if !fresh {
            return;
        }
        {
            let mut ws = self.ws.borrow_mut();
            if let Some(i) = ws.stories.iter().position(|s| s.id == Some(id)) {
                ws.select_story(i);
            }
        }
        match super::pickup::begin(&self.ws, id) {
            Ok(()) => self.tx.app(Msg::PickUp(id)),
            Err(e) => self.ws.borrow_mut().error(e),
        }
    }

    fn edited(&mut self, story_id: i64, path: &PathBuf, error: &Option<String>) {
        let mut ws = self.ws.borrow_mut();
        let text = std::fs::read_to_string(path);
        let _ = std::fs::remove_file(path);
        if let Some(e) = error {
            ws.error(format!("editor: {e} (story text not changed)"));
            return;
        }
        let text = match text {
            Ok(t) => t,
            Err(e) => {
                ws.error(format!("{}: {e}", path.display()));
                return;
            }
        };
        let Some(mut story) = ws.stories.iter().find(|s| s.id == Some(story_id)).cloned() else {
            return;
        };
        let (summary, description) = parse_story_text(&text);
        if summary.is_empty() && description.is_empty() {
            ws.notice("story text unchanged (nothing written)");
            return;
        }
        story.summary = summary;
        story.description = description;
        story.source = StorySource::Manual;
        let saved = ws.db.update_story(&story);
        match &saved {
            Ok(()) => ws.notice(format!("{}: text saved", story.key)),
            Err(e) => ws.error(e.to_string()),
        }
        let _ = ws.reload();
        drop(ws);
        self.tx.app(Msg::Reload);
        if saved.is_ok() {
            self.pick_up(&story);
        }
    }
}

pub(crate) fn state_glyph(s: StoryState) -> &'static str {
    match s {
        StoryState::New => "○",
        StoryState::Prepared => "◐",
        StoryState::Working => "◉",
        StoryState::Done => "✓",
    }
}

pub(crate) fn state_color(s: StoryState, theme: &Theme) -> ratatui::style::Color {
    match s {
        StoryState::New => theme.muted,
        StoryState::Prepared => theme.warn,
        StoryState::Working => theme.accent,
        StoryState::Done => theme.ok,
    }
}

/// Fetch the selected story again from Jira (needs a URL or a site).
pub(crate) fn fetch_selected(ws: &Shared) {
    let mut w = ws.borrow_mut();
    let Some(story) = w.story().cloned() else {
        return;
    };
    let r = story
        .url
        .as_deref()
        .and_then(jira::parse_ref)
        .unwrap_or(jira::JiraRef {
            base: None,
            key: story.key.clone(),
        });
    let src = match story_api::source(&w.cfg.work, &r) {
        Ok(s) => s,
        Err(why) => {
            w.error(format!("{why}; e edits the text by hand"));
            return;
        }
    };
    let cfg = w.cfg.work.clone();
    w.notice(format!("fetching {} from {}…", story.key, src.label()));
    if let Some(e) = &w.engine {
        e.fetch_story(cfg, src, story.key.clone());
    }
}

/// The editor template for a story's text and its parse.
pub(crate) fn story_template(story: &Story) -> String {
    let mut t = format!(
        "# {}: first line = summary, the rest = description. Lines starting with # are dropped.\n",
        story.key
    );
    if let Some(u) = &story.url {
        t.push_str(&format!("# {u}\n"));
    }
    t.push_str(&story.summary);
    t.push('\n');
    if !story.description.trim().is_empty() {
        t.push('\n');
        t.push_str(story.description.trim_end());
        t.push('\n');
    }
    t
}

pub(crate) fn parse_story_text(text: &str) -> (String, String) {
    let mut lines = text
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .skip_while(|l| l.trim().is_empty());
    let summary = lines.next().unwrap_or("").trim().to_string();
    let rest: Vec<&str> = lines.collect();
    let description = rest.join("\n").trim().to_string();
    (summary, description)
}

/// A job that opens the editor on the story's text and reports back
/// with `Msg::StoryEdited`.
pub(crate) fn edit_story_job(ws: &Shared, story: &Story) -> Option<SuspendJob<Msg>> {
    let w = ws.borrow();
    let story_id = story.id?;
    let dir = match w.tmp_dir() {
        Ok(d) => d,
        Err(e) => {
            drop(w);
            ws.borrow_mut().error(e.to_string());
            return None;
        }
    };
    let path = dir.join(format!("{}.story.md", story.key));
    if let Err(e) = std::fs::write(&path, story_template(story)) {
        drop(w);
        ws.borrow_mut().error(format!("{}: {e}", path.display()));
        return None;
    }
    let argv = w.cfg.editor_argv(&dir, std::slice::from_ref(&path));
    drop(w);
    Some(editor_job(argv, move |error| Msg::StoryEdited {
        story_id,
        path,
        error,
    }))
}

/// A suspend job that runs the editor command and turns its exit into a
/// message (`None` = it exited cleanly).
pub(crate) fn editor_job(
    argv: Vec<String>,
    done: impl FnOnce(Option<String>) -> Msg + Send + 'static,
) -> SuspendJob<Msg> {
    Box::new(move || {
        let error = match argv.split_first() {
            Some((cmd, args)) => match std::process::Command::new(cmd).args(args).status() {
                Ok(s) if s.success() => None,
                Ok(s) => Some(format!("{cmd} exited with {s}")),
                Err(e) => Some(format!("{cmd}: {e}")),
            },
            None => Some("no editor configured (Settings → editor)".into()),
        };
        done(error)
    })
}

impl View<Msg> for StoryTab {
    fn title(&self) -> &str {
        self.inner.title()
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        if self.ws.borrow().wside.focus {
            return vec![
                ("j/k", "story"),
                ("l / Enter", "open"),
                ("a", "add (Jira)"),
                ("n", "new"),
                ("d", "remove"),
                ("r", "fetch again"),
            ];
        }
        let mut h = self.inner.hints();
        if h.iter().any(|(k, _)| k.starts_with('h')) {
            h.push(("Tab", "stories list"));
        } else {
            h.push(("h / Tab", "stories list"));
        }
        h
    }

    fn captures_input(&self) -> bool {
        !self.ws.borrow().wside.focus && self.inner.captures_input()
    }

    fn take_overlay(&mut self) -> Option<Box<dyn View<Msg>>> {
        self.pending.take().or_else(|| self.inner.take_overlay())
    }

    fn take_suspend(&mut self) -> Option<SuspendJob<Msg>> {
        self.suspend.take().or_else(|| self.inner.take_suspend())
    }

    fn take_goto(&mut self) -> Option<usize> {
        self.inner.take_goto()
    }

    fn quit_guard(&self) -> Option<String> {
        self.inner.quit_guard()
    }

    fn render(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let [side, content] = Layout::horizontal([
            Constraint::Length(SIDEBAR_WIDTH.min(area.width / 3)),
            Constraint::Min(10),
        ])
        .areas(area);
        self.render_sidebar(f, side, theme);
        self.inner.render(f, content, theme);
        if self.ws.borrow().wside.focus {
            dim_cursor(f, content, theme);
        }
    }

    fn on_key(&mut self, key: KeyEvent) -> KeyOutcome<Msg> {
        if matches!(key.code, KeyCode::Tab | KeyCode::BackTab)
            && !(self.inner.captures_input() && !self.ws.borrow().wside.focus)
        {
            let mut ws = self.ws.borrow_mut();
            ws.wside.focus = !ws.wside.focus;
            return KeyOutcome::Consumed;
        }
        if self.ws.borrow().wside.focus {
            if !plain(&key) {
                return KeyOutcome::Pass;
            }
            return self.sidebar_key(key);
        }
        let out = self.inner.on_key(key);
        if matches!(out, KeyOutcome::Pass)
            && (nav(&key) == Some(Nav::Left) || key.code == KeyCode::Esc)
        {
            self.ws.borrow_mut().wside.focus = true;
            return KeyOutcome::Consumed;
        }
        out
    }

    fn on_paste(&mut self, s: &str) -> bool {
        self.inner.on_paste(s)
    }

    fn on_log(&mut self, line: &LogLine) -> bool {
        self.inner.on_log(line)
    }

    fn on_tick(&mut self) {
        self.inner.on_tick();
    }

    fn poll(&mut self) -> bool {
        self.inner.poll()
    }

    fn on_msg(&mut self, msg: &Msg) -> bool {
        let inner = self.inner.on_msg(msg);
        if !self.primary {
            return inner;
        }
        let own = match msg {
            Msg::Prompt(PromptId::StoryRef, Some(text)) if !text.trim().is_empty() => {
                self.add_ref(text.trim());
                true
            }
            Msg::Prompt(PromptId::NewStoryKey, Some(key)) if !key.trim().is_empty() => {
                self.new_manual(key);
                true
            }
            Msg::Work(WorkEvent::Fetched { key, result }) => {
                self.fetched(key, result);
                true
            }
            Msg::StoryEdited {
                story_id,
                path,
                error,
            } => {
                self.edited(*story_id, path, error);
                true
            }
            Msg::Confirm(ConfirmId::DeleteStory(key), true) => {
                let mut ws = self.ws.borrow_mut();
                let id = ws.stories.iter().find(|s| &s.key == key).and_then(|s| s.id);
                if let Some(a) = &mut ws.agent
                    && Some(a.story_id) == id
                {
                    a.stop();
                    ws.agent = None;
                }
                match ws.db.delete_story(key) {
                    Ok(_) => ws.notice(format!("removed `{key}`")),
                    Err(e) => ws.error(e.to_string()),
                }
                let _ = ws.reload();
                drop(ws);
                self.tx.app(Msg::Reload);
                true
            }
            _ => false,
        };
        own || inner
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn story_text_round_trips_through_the_template() {
        let mut s = Story::new("PAY-1");
        s.summary = "Add refunds".into();
        s.description = "Why:\n- money\n\nHow: carefully".into();
        s.url = Some("https://j/browse/PAY-1".into());
        let t = story_template(&s);
        assert!(t.starts_with("# PAY-1:"));
        assert_eq!(
            parse_story_text(&t),
            (s.summary.clone(), s.description.clone())
        );
        assert_eq!(
            parse_story_text("# only comments\n\n"),
            (String::new(), String::new())
        );
        assert_eq!(
            parse_story_text("\n\n  Title  \nbody"),
            ("Title".into(), "body".into())
        );
    }
}
