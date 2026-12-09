//! The stories sidebar every work tab carries, and the tab wrapper
//! that draws it beside a content view (the story, the agent). The
//! shape mirrors `sidebar::ProjectTab`: moving the cursor selects, `Tab`
//! swaps focus with the content, and one wrapper (the `primary`, the
//! Story tab) owns the story bookkeeping messages.
//!
//! Under the stored stories, *your Jira*: your open issues (`story find
//! @me`, `statusCategory != Done`) not stored yet, dim, asked on the
//! engine the first time a stories tab shows and again on `f`. The user
//! (2026-11-17): "when i land on story i see open and in progress
//! stories and have the option of moving on from here … those stories
//! show in the list. then the flow continues as we have designed".
//! Enter or `a` on one adds it as `a` with its key does. Only with
//! Jira itself set (*jira url* + *jira token*); a failure is one dim
//! line in the group, never a dialog.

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
        workspace::{MineState, Shared},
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
    fetching: Vec<String>,
    /// A fetch whose text differs from the stored (maybe edited) one,
    /// waiting for the Confirm that replaces it.
    refetched: Option<jira::Fetched>,
}

impl StoryTab {
    pub fn new(ws: Shared, tx: UiSender<Msg>, inner: Box<dyn View<Msg>>, primary: bool) -> Self {
        Self {
            ws,
            tx,
            inner,
            primary,
            pending: None,
            fetching: Vec::new(),
            refetched: None,
        }
    }

    fn move_cursor(&mut self, delta: isize) {
        let mut ws = self.ws.borrow_mut();
        let n = ws.story_rows();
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
                        (ws.sel_story, ws.story_rows())
                    };
                    if let Some(next) = step(cur, n, nv) {
                        self.move_cursor(next as isize - cur as isize);
                    }
                }
            }
            return KeyOutcome::Consumed;
        }
        let jira_row = self.ws.borrow().mine_selected().map(|f| f.key.clone());
        match key.code {
            KeyCode::Enter | KeyCode::Char('a') if jira_row.is_some() => {
                if let Some(k) = jira_row {
                    self.add_ref(&k);
                }
            }
            KeyCode::Char('f') => {
                let mut ws = self.ws.borrow_mut();
                ws.ask_mine();
                match ws.mine.state {
                    MineState::Off => ws.notice(
                        "your Jira stories need work: jira url and work: jira token in Settings",
                    ),
                    _ => ws.notice("asking Jira for your open stories…"),
                }
            }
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
                    "no story API or Jira token in Settings: the story is added empty and you write or paste its text here"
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
                    .hint("e.g. PAY-123 or LOCAL-1; then you write its text here"),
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
        {
            // The first stories tab shown asks Jira; Settings that
            // turned Jira on or off since are followed here too.
            let mut ws = self.ws.borrow_mut();
            let ready = crate::work::find::jira_ready(&ws.cfg.work);
            match ws.mine.state {
                MineState::Unasked => ws.ask_mine(),
                MineState::Off if ready => ws.ask_mine(),
                MineState::Off => {}
                _ if !ready => ws.ask_mine(),
                _ => {}
            }
        }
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
        let mine = ws.mine_rows();
        let group = match &ws.mine.state {
            MineState::Loading | MineState::Failed(_) => true,
            MineState::Ready => !mine.is_empty(),
            MineState::Unasked | MineState::Off => false,
        };
        if ws.stories.is_empty() && !group {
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
        let mut items: Vec<ListItem> = ws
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
        let muted = Style::default().fg(theme.muted);
        if group {
            let head = if ws.mine.state == MineState::Loading && !mine.is_empty() {
                "── your Jira (asking…) "
            } else {
                "── your Jira "
            };
            items.push(ListItem::new(Line::from(Span::styled(
                format!("{head:─<width$}"),
                muted,
            ))));
            let key_w = width.saturating_sub(2).min(12);
            for j in &mine {
                items.push(ListItem::new(Line::from(vec![
                    Span::styled("+ ", muted),
                    Span::styled(
                        format!(
                            "{:<w$}",
                            crate::tui::text::truncate(&j.key, key_w),
                            w = key_w
                        ),
                        muted,
                    ),
                    Span::styled(
                        format!(
                            " {}",
                            crate::tui::text::truncate(
                                j.status.as_deref().unwrap_or("not added"),
                                width.saturating_sub(key_w + 3)
                            )
                        ),
                        muted.add_modifier(Modifier::ITALIC),
                    ),
                ])));
            }
            match &ws.mine.state {
                MineState::Loading if mine.is_empty() => {
                    items.push(ListItem::new(Line::from(Span::styled(
                        "asking Jira…",
                        muted,
                    ))));
                }
                MineState::Failed(why) => {
                    let lines: Vec<Line> = wrap(&format!("Jira: {why}"), width.max(8))
                        .into_iter()
                        .take(4)
                        .map(|l| Line::from(Span::styled(l, muted)))
                        .collect();
                    items.push(ListItem::new(lines));
                }
                _ => {}
            }
        }
        let highlight = if focused {
            Style::default().bg(theme.selection)
        } else {
            Style::default().fg(theme.accent)
        };
        // A Jira row sits one below its index: the group's heading.
        let shown = if ws.sel_story < ws.stories.len() {
            ws.sel_story
        } else {
            ws.sel_story + 1
        };
        let mut st = ListState::default().with_selected(Some(shown));
        f.render_stateful_widget(
            List::new(items).highlight_style(highlight),
            list_area,
            &mut st,
        );
        let lines = if focused && ws.mine_selected().is_some() {
            vec![
                Line::from(Span::styled("Enter/a add this one", muted)),
                Line::from(Span::styled("f ask Jira again", muted)),
            ]
        } else if focused {
            vec![
                Line::from(Span::styled("a add  n new  d del", muted)),
                Line::from(Span::styled("r fetch  f Jira  l open", muted)),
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
                ws.notice(format!("{} added; {why}: write or paste its text", r.key));
                if let Some(id) = story.id {
                    self.tx.app(Msg::EditStory(id));
                }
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
        ws.notice(format!("{key} added; write its text"));
        drop(ws);
        if let Some(id) = story.id {
            self.tx.app(Msg::EditStory(id));
        }
        self.tx.app(Msg::Reload);
    }

    fn fetched(&mut self, key: &str, result: &Result<jira::Fetched, String>) {
        self.fetching.retain(|k| k != key);
        let f = match result {
            Ok(f) => f,
            Err(e) => {
                self.ws.borrow_mut().error(format!("{key}: {e}"));
                return;
            }
        };
        let stored = {
            let ws = self.ws.borrow();
            ws.stories.iter().find(|s| s.key == key).cloned()
        };
        let Some(story) = stored else {
            return;
        };
        let has_text = !story.summary.trim().is_empty() || !story.description.trim().is_empty();
        let differs = story.summary.trim() != f.summary.trim()
            || story.description.trim() != f.description.trim();
        if has_text && differs {
            // The stored text may be the user's edit: ask first.
            let label = {
                let ws = self.ws.borrow();
                let r = jira::parse_ref(&f.url).unwrap_or(jira::JiraRef {
                    base: None,
                    key: key.to_string(),
                });
                story_api::source(&ws.cfg.work, &r)
                    .map(|s| s.label())
                    .unwrap_or("the fetch")
            };
            let tx = self.tx.clone();
            let id = ConfirmId::ReplaceStoryText(key.to_string());
            self.refetched = Some(f.clone());
            self.pending = Some(Box::new(Confirm::new(
                "fetched again",
                format!(
                    "Replace {key}'s text with what {label} returned? Your edits will be lost; n keeps your text."
                ),
                false,
                tx,
                move |yes| Some(Msg::Confirm(id.clone(), yes)),
            )));
            return;
        }
        self.apply_fetch(f, true);
    }

    /// Store a fetch: the tracker's status, type and URL always, its
    /// text when `text` (a fresh story, the same text, or a yes).
    fn apply_fetch(&mut self, f: &jira::Fetched, text: bool) {
        let mut ws = self.ws.borrow_mut();
        let Some(mut story) = ws.stories.iter().find(|s| s.key == f.key).cloned() else {
            return;
        };
        if text {
            story.summary = f.summary.clone();
            story.description = f.description.clone();
        }
        story.status = f.status.clone();
        story.issue_type = f.issue_type.clone();
        story.url = Some(f.url.clone());
        story.source = StorySource::Jira;
        story.fetched_at = Some(crate::db::now());
        let saved = ws.db.update_story(&story);
        match &saved {
            Ok(()) if text => ws.notice(format!("{}: {}", story.key, story.summary)),
            Ok(()) => ws.notice(format!("{}: your text is kept", story.key)),
            Err(e) => ws.error(e.to_string()),
        }
        let _ = ws.reload();
        drop(ws);
        self.tx.app(Msg::Reload);
        if saved.is_ok()
            && let Some(id) = story.id
        {
            super::pickup::offer(&self.ws, &self.tx, id);
        }
    }
}

/// `s` in lines of at most `width` chars, broken at spaces where it can.
fn wrap(s: &str, width: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut line = String::new();
    for word in s.split_whitespace() {
        let mut word = word.to_string();
        while word.chars().count() > width {
            if !line.is_empty() {
                out.push(std::mem::take(&mut line));
            }
            let head: String = word.chars().take(width).collect();
            word = word.chars().skip(width).collect();
            out.push(head);
        }
        let need = line.chars().count() + usize::from(!line.is_empty()) + word.chars().count();
        if need > width && !line.is_empty() {
            out.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(&word);
    }
    if !line.is_empty() {
        out.push(line);
    }
    out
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

/// A story's text in the edit field: the summary, a blank line, the
/// description.
pub(crate) fn story_text(story: &Story) -> String {
    let mut t = story.summary.clone();
    t.push('\n');
    if !story.description.trim().is_empty() {
        t.push('\n');
        t.push_str(story.description.trim_end());
        t.push('\n');
    }
    t
}

/// The edit field's text back: the first non-empty line is the
/// summary, the rest the description (every line kept, `#` ones too).
pub(crate) fn split_story_text(text: &str) -> (String, String) {
    let mut lines = text.lines().skip_while(|l| l.trim().is_empty());
    let summary = lines.next().unwrap_or("").trim().to_string();
    let rest: Vec<&str> = lines.collect();
    (summary, rest.join("\n").trim().to_string())
}

/// A text file's story (`story add --from-file`): lines starting with
/// `#` are dropped, then the first line is the summary and the rest
/// the description.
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

impl View<Msg> for StoryTab {
    fn title(&self) -> &str {
        self.inner.title()
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        if self.ws.borrow().wside.focus {
            if self.ws.borrow().mine_selected().is_some() {
                return vec![
                    ("j/k", "story"),
                    ("Enter / a", "add this Jira story"),
                    ("f", "your Jira stories again"),
                    ("n", "new"),
                ];
            }
            return vec![
                ("j/k", "story"),
                ("l / Enter", "open"),
                ("a", "add (Jira)"),
                ("n", "new"),
                ("d", "remove"),
                ("r", "fetch again"),
                ("f", "your Jira stories again"),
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
        self.inner.take_suspend()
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
        // The inner view draws a notice in its bottom row: the sidebar
        // ends above it too, so both bottom borders share a row.
        let side = super::above_notice(side, &self.ws.borrow());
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
            Msg::Work(WorkEvent::Mine { result }) => {
                self.ws.borrow_mut().got_mine(result);
                true
            }
            Msg::Confirm(ConfirmId::ReplaceStoryText(key), yes) => {
                if let Some(f) = self.refetched.take().filter(|f| &f.key == key) {
                    self.apply_fetch(&f, *yes);
                }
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
    fn a_failure_line_wraps_to_the_sidebar() {
        assert_eq!(
            wrap("Jira: Jira refused the credentials (HTTP 401)", 12),
            ["Jira: Jira", "refused the", "credentials", "(HTTP 401)"]
        );
        assert_eq!(wrap("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert!(wrap("   ", 4).is_empty());
    }

    #[test]
    fn story_text_round_trips_through_the_field() {
        let mut s = Story::new("PAY-1");
        s.summary = "Add refunds".into();
        s.description = "Why:\n- money\n\n# How\ncarefully".into();
        let t = story_text(&s);
        assert!(t.starts_with("Add refunds\n\nWhy:"), "{t}");
        assert_eq!(
            split_story_text(&t),
            (s.summary.clone(), s.description.clone())
        );
        assert_eq!(split_story_text("\n\n"), (String::new(), String::new()));
        assert_eq!(
            split_story_text("\n  Title  \nbody\n"),
            ("Title".into(), "body".into())
        );
        // A file for `story add --from-file` drops its `#` lines.
        assert_eq!(
            parse_story_text("# PAY-1\nTitle\n\nbody"),
            ("Title".into(), "body".into())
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
