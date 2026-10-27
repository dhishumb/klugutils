//! Work tab 2: the agent on the selected story. The chat on the left
//! (you, the agent, issei's notes, the changes made), the activity feed
//! on the right (the plan, tool calls as they run, diffs, files, the
//! agent's stderr) and an input line. Before the agent runs the chat is
//! issei's: it asks for the repos and your instructions and starts the
//! agent on an empty line or `s` (see [`super::pickup`]). `i` types,
//! Enter sends, Esc stops typing; `c` cancels the turn, `x` stops the
//! agent; `y` / `n` answer a permission request (`Y` = allow always).

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Paragraph},
};

use crate::{
    model::TurnRole,
    tui::{
        app::{KeyOutcome, View},
        event::UiSender,
        msg::{ConfirmId, Msg},
        theme::Theme,
        widgets::{Confirm, LineEdit, plain},
        workspace::Shared,
    },
    work::{
        WorkEvent,
        session::{ActKind, ChatLine, Stage},
    },
};

use super::{AGENT, Nav, PAGE, empty_hint, nav, pickup, with_notice, wrap_words};

const GUTTER: usize = 7;

pub struct AgentView {
    ws: Shared,
    tx: UiSender<Msg>,
    input: LineEdit,
    composing: bool,
    /// Lines back from the tail of the chat; 0 = follow.
    scroll_back: usize,
    /// Stored transcript shown when no agent runs on the story.
    history: Vec<ChatLine>,
    history_for: Option<i64>,
    /// A tab switch asked for by a message (`PickUp`).
    goto: Option<usize>,
}

impl AgentView {
    pub fn new(ws: Shared, tx: UiSender<Msg>) -> Self {
        Self {
            ws,
            tx,
            input: LineEdit::new(""),
            composing: false,
            scroll_back: 0,
            history: Vec::new(),
            history_for: None,
            goto: None,
        }
    }

    /// The session on the selected story is in intake.
    fn in_intake(&self) -> bool {
        self.ws
            .borrow()
            .agent_for_selected()
            .is_some_and(|a| a.stage == Stage::Intake)
    }

    fn load_history(&mut self) {
        let ws = self.ws.borrow();
        let id = ws.story().and_then(|s| s.id);
        if id == self.history_for {
            return;
        }
        self.history_for = id;
        self.history = id
            .and_then(|i| ws.db.list_turns(i).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|t| t.role != TurnRole::Tool)
            .map(|t| ChatLine {
                role: t.role,
                text: t.body,
                streaming: false,
            })
            .collect();
        self.scroll_back = 0;
    }

    fn send(&mut self) {
        let text = self.input.text().trim().to_string();
        if self.in_intake() {
            match pickup::line(&self.ws, &self.tx, &text) {
                Ok(pickup::Step::Intake) => {
                    self.input.set_text("");
                    self.scroll_back = 0;
                }
                Ok(_) => {
                    self.input.set_text("");
                    self.scroll_back = 0;
                    self.composing = false;
                }
                Err(e) => self.ws.borrow_mut().error(e),
            }
            return;
        }
        if text.is_empty() {
            return;
        }
        let mut ws = self.ws.borrow_mut();
        let sel = ws.story().and_then(|s| s.id);
        let crate::tui::workspace::Workspace { agent, db, .. } = &mut *ws;
        let r = match agent.as_mut() {
            Some(a) if Some(a.story_id) == sel => a.send(db, &text),
            _ => Err("no agent on this story (s picks it up)".into()),
        };
        match r {
            Ok(()) => {
                self.input.set_text("");
                self.scroll_back = 0;
                // Back to command keys: `y`/`n`/`c` must work at once.
                self.composing = false;
            }
            Err(e) => ws.error(e),
        }
    }

    fn answer(&mut self, kinds: &[&str]) {
        let mut ws = self.ws.borrow_mut();
        let choice = ws.agent.as_ref().and_then(|a| a.pending.as_ref()).map(|p| {
            kinds
                .iter()
                .find_map(|k| p.option(k))
                .or_else(|| p.options.first())
                .map(|o| o.id.clone())
        });
        match choice {
            None => ws.notice("nothing to answer"),
            Some(None) => {}
            Some(Some(id)) => {
                if let Some(a) = ws.agent.as_mut() {
                    a.answer(&id);
                }
            }
        }
    }

    fn chat_lines<'a>(&self, chat: &'a [ChatLine], width: usize, theme: &Theme) -> Vec<Line<'a>> {
        let text_w = width.saturating_sub(GUTTER).max(8);
        let mut out = Vec::new();
        for (i, l) in chat.iter().enumerate() {
            let (label, style) = match l.role {
                TurnRole::User => ("you", Style::default().fg(theme.ok)),
                TurnRole::Agent => ("agent", Style::default().fg(theme.accent)),
                TurnRole::Tool => ("change", Style::default().fg(theme.warn)),
                TurnRole::System => ("issei", Style::default().fg(theme.muted)),
            };
            let body_style = match l.role {
                TurnRole::System => Style::default().fg(theme.muted),
                TurnRole::Tool => Style::default().fg(theme.warn),
                _ => Style::default(),
            };
            let mut text = l.text.clone();
            if l.streaming {
                text.push('▏');
            }
            if i > 0 {
                out.push(Line::from(""));
            }
            let pieces: Vec<String> = text.lines().flat_map(|ln| wrap_words(ln, text_w)).collect();
            for (j, w) in pieces.into_iter().enumerate() {
                let g = if j == 0 {
                    format!("{label:<GUTTER$}")
                } else {
                    " ".repeat(GUTTER)
                };
                out.push(Line::from(vec![
                    Span::styled(g, style.add_modifier(Modifier::BOLD)),
                    Span::styled(w, body_style),
                ]));
            }
        }
        out
    }

    fn render_chat(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let ws = self.ws.borrow();
        let agent = ws.agent_for_selected();
        let key = ws.story().map(|s| s.key.clone()).unwrap_or_default();
        let (chat, title): (&[ChatLine], String) = match agent {
            Some(a) if a.stage == Stage::Intake => (
                &a.chat,
                format!(" picking up {key}: repos and instructions, then s "),
            ),
            Some(a) => (
                &a.chat,
                format!(
                    " {} — {}{} ",
                    a.agent_name.as_str(),
                    if !a.alive {
                        "stopped"
                    } else if !a.started {
                        "starting"
                    } else if a.busy {
                        "working…"
                    } else {
                        "idle"
                    },
                    if a.turns > 0 {
                        format!(
                            "  turn {}  {}↑ {}↓",
                            a.turns, a.input_tokens, a.output_tokens
                        )
                    } else {
                        String::new()
                    }
                ),
            ),
            None => (
                &self.history,
                " transcript (no agent running; s picks the story up) ".into(),
            ),
        };
        let [log_area, input_area] =
            Layout::vertical([Constraint::Min(3), Constraint::Length(3)]).areas(area);
        let block = Block::bordered()
            .title(crate::tui::text::truncate(
                &title,
                log_area.width.saturating_sub(2) as usize,
            ))
            .border_style(Style::default().fg(if agent.is_some_and(|a| a.busy) {
                theme.accent
            } else {
                theme.muted
            }));
        let inner = block.inner(log_area);
        f.render_widget(block, log_area);
        let lines = self.chat_lines(chat, inner.width as usize, theme);
        let h = inner.height as usize;
        let max_back = lines.len().saturating_sub(h);
        if self.scroll_back > max_back {
            self.scroll_back = max_back;
        }
        let end = lines.len() - self.scroll_back;
        let start = end.saturating_sub(h);
        f.render_widget(Paragraph::new(lines[start..end].to_vec()), inner);

        let intake = agent.is_some_and(|a| a.stage == Stage::Intake);
        let question = agent.is_some_and(|a| a.intake_q.is_some());
        let input_block = Block::bordered()
            .title(match (self.composing, intake, question) {
                (true, true, true) => " your answer (Enter; an empty line skips; Esc, then s starts the agent now) ",
                (true, true, false) => " a repo or an instruction (Enter adds, an empty line moves on, Esc stops typing) ",
                (true, false, _) => " message (Enter sends, Esc stops) ",
                (false, ..) => " i to type ",
            })
            .border_style(Style::default().fg(if self.composing {
                theme.accent
            } else {
                theme.muted
            }));
        let ii = input_block.inner(input_area);
        f.render_widget(input_block, input_area);
        if self.composing || !self.input.text().is_empty() {
            self.input.render(f, ii, Style::default());
        }
    }

    fn render_activity(&self, f: &mut Frame, area: Rect, theme: &Theme) {
        let ws = self.ws.borrow();
        let Some(a) = ws.agent_for_selected() else {
            let block = Block::bordered()
                .title(" activity ")
                .border_style(Style::default().fg(theme.muted));
            let inner = block.inner(area);
            f.render_widget(block, area);
            empty_hint(f, inner, "tool calls, diffs and the plan show here", theme);
            return;
        };
        let plan_h = if a.plan.is_empty() {
            0
        } else {
            (a.plan.len() as u16 + 2).min(8)
        };
        let perm_h = if a.pending.is_some() { 5 } else { 0 };
        let [plan_area, feed_area, perm_area] = Layout::vertical([
            Constraint::Length(plan_h),
            Constraint::Min(3),
            Constraint::Length(perm_h),
        ])
        .areas(area);
        let muted = Style::default().fg(theme.muted);
        if plan_h > 0 {
            let block = Block::bordered().title(" plan ").border_style(muted);
            let inner = block.inner(plan_area);
            f.render_widget(block, plan_area);
            let lines: Vec<Line> = a
                .plan
                .iter()
                .map(|e| {
                    let (g, st) = match e.status.as_str() {
                        "completed" => ("✓", Style::default().fg(theme.ok)),
                        "in_progress" => ("▸", Style::default().fg(theme.accent)),
                        _ => ("○", muted),
                    };
                    Line::from(vec![
                        Span::styled(format!("{g} "), st),
                        Span::raw(crate::tui::text::truncate(
                            &e.content,
                            inner.width.saturating_sub(2) as usize,
                        )),
                    ])
                })
                .collect();
            f.render_widget(Paragraph::new(lines), inner);
        }
        let block = Block::bordered()
            .title(format!(" activity  {} file(s) ", a.files.len()))
            .border_style(muted);
        let inner = block.inner(feed_area);
        f.render_widget(block, feed_area);
        let w = inner.width as usize;
        let mut lines: Vec<Line> = Vec::new();
        for l in &a.activity {
            let style = match l.kind {
                ActKind::Tool => Style::default(),
                ActKind::Diff => Style::default().fg(theme.warn),
                ActKind::Output | ActKind::Thought | ActKind::Stderr => muted,
                ActKind::File => Style::default().fg(theme.ok),
                ActKind::Note => Style::default().fg(theme.accent),
                ActKind::Error => Style::default().fg(theme.error),
            };
            let text = match l.kind {
                ActKind::Thought => format!("· {}", l.text.replace('\n', " ")),
                _ => l.text.clone(),
            };
            for piece in wrap_words(&text, w).into_iter().take(4) {
                lines.push(Line::from(Span::styled(piece, style)));
            }
        }
        let h = inner.height as usize;
        let start = lines.len().saturating_sub(h);
        f.render_widget(Paragraph::new(lines[start..].to_vec()), inner);
        if let Some(p) = &a.pending {
            let block = Block::bordered()
                .title(" permission ")
                .border_style(Style::default().fg(theme.warn));
            let inner = block.inner(perm_area);
            f.render_widget(block, perm_area);
            let mut text = vec![Line::from(Span::styled(
                crate::tui::text::truncate(&p.title, inner.width as usize),
                Style::default().add_modifier(Modifier::BOLD),
            ))];
            for d in p.diffs.iter().take(1) {
                let (plus, minus) = crate::work::session::diff_counts(d);
                let shown = match &a.root {
                    Some(r) => std::path::Path::new(&d.path)
                        .strip_prefix(r)
                        .map(|x| x.display().to_string())
                        .unwrap_or_else(|_| d.path.clone()),
                    None => d.path.clone(),
                };
                text.push(Line::from(Span::styled(
                    crate::tui::text::truncate(
                        &format!("± {shown} (+{plus} −{minus})"),
                        inner.width as usize,
                    ),
                    Style::default().fg(theme.warn),
                )));
            }
            let has_always = p.option("allow_always").is_some();
            text.push(Line::from(Span::styled(
                if has_always {
                    "y allow   Y always   n reject"
                } else {
                    "y allow   n reject"
                },
                muted,
            )));
            f.render_widget(Paragraph::new(text), inner);
        }
    }
}

impl View<Msg> for AgentView {
    fn title(&self) -> &str {
        "agent"
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        if self.composing {
            return if self.in_intake() {
                vec![
                    ("Enter", "add repo / note / answer"),
                    ("empty line", "next"),
                    ("Esc", "stop typing"),
                ]
            } else {
                vec![("Enter", "send"), ("Esc", "stop typing")]
            };
        }
        let ws = self.ws.borrow();
        let a = ws.agent_for_selected();
        let mut h = Vec::new();
        if a.is_some_and(|a| a.pending.is_some()) {
            h.push(("y/n", "allow / reject"));
        }
        if a.is_some_and(|a| a.stage == Stage::Intake) {
            h.push(("i", "repos / plan"));
            h.push(("s", "start agent now"));
        } else if a.is_some_and(|a| a.alive) {
            h.push(("i", "type"));
            h.push(("c", "cancel turn"));
            h.push(("x", "stop agent"));
        } else {
            h.push(("s", "pick up the story"));
        }
        h.push(("j/k", "scroll"));
        h
    }

    fn take_goto(&mut self) -> Option<usize> {
        self.goto.take()
    }

    fn captures_input(&self) -> bool {
        self.composing
    }

    fn render(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        self.load_history();
        let area = {
            let ws = self.ws.borrow();
            with_notice(f, area, &ws, theme)
        };
        if self.ws.borrow().story().is_none() {
            empty_hint(f, area, "no story selected", theme);
            return;
        }
        let [chat, act] = Layout::horizontal([
            Constraint::Percentage(if area.width < 100 { 55 } else { 60 }),
            Constraint::Min(20),
        ])
        .areas(area);
        self.render_chat(f, chat, theme);
        self.render_activity(f, act, theme);
    }

    fn on_key(&mut self, key: KeyEvent) -> KeyOutcome<Msg> {
        if self.composing {
            match key.code {
                KeyCode::Enter => self.send(),
                KeyCode::Esc => self.composing = false,
                _ => {
                    self.input.on_key(key);
                }
            }
            return KeyOutcome::Consumed;
        }
        if !plain(&key) {
            return KeyOutcome::Pass;
        }
        if let Some(nv) = nav(&key) {
            match nv {
                Nav::Down => self.scroll_back = self.scroll_back.saturating_sub(1),
                Nav::Up => self.scroll_back += 1,
                Nav::PageDown => self.scroll_back = self.scroll_back.saturating_sub(PAGE),
                Nav::PageUp => self.scroll_back += PAGE,
                Nav::Bottom => self.scroll_back = 0,
                Nav::Top => self.scroll_back = usize::MAX / 2,
                Nav::Left | Nav::Right => return KeyOutcome::Pass,
            }
            return KeyOutcome::Consumed;
        }
        match key.code {
            KeyCode::Char('i') | KeyCode::Enter => {
                let alive = self
                    .ws
                    .borrow()
                    .agent_for_selected()
                    .is_some_and(|a| a.alive || a.stage == Stage::Intake);
                if alive {
                    self.composing = true;
                } else {
                    // Nothing running: typing means picking the story
                    // up, so the chat starts asking.
                    let id = self.ws.borrow().story().and_then(|s| s.id);
                    match id.map(|id| pickup::begin(&self.ws, id)) {
                        Some(Ok(())) => {
                            self.history_for = None;
                            self.composing = true;
                        }
                        Some(Err(e)) => self.ws.borrow_mut().error(e),
                        None => self.ws.borrow_mut().error("no story selected"),
                    }
                }
            }
            KeyCode::Char('s') => match pickup::pick_up(&self.ws) {
                Ok(pickup::Step::Intake) => {
                    self.history_for = None;
                    self.composing = true;
                }
                Ok(_) => self.composing = false,
                Err(e) => self.ws.borrow_mut().error(e),
            },
            KeyCode::Char('c') => {
                let mut ws = self.ws.borrow_mut();
                if let Some(a) = ws.agent.as_mut() {
                    a.cancel();
                }
            }
            KeyCode::Char('x') => {
                let alive = self
                    .ws
                    .borrow()
                    .agent_for_selected()
                    .is_some_and(|a| a.alive);
                if !alive {
                    return KeyOutcome::Consumed;
                }
                let tx = self.tx.clone();
                return KeyOutcome::Overlay(Box::new(Confirm::posting(
                    "stop agent",
                    "Stop the agent? Its edits stay on the branch; the transcript is kept.",
                    true,
                    tx,
                    Msg::Confirm(ConfirmId::StopAgent, true),
                )));
            }
            KeyCode::Char('y') => self.answer(&["allow_once", "allow_always"]),
            KeyCode::Char('Y') => self.answer(&["allow_always", "allow_once"]),
            KeyCode::Char('n') => self.answer(&["reject_once", "reject_always"]),
            _ => return KeyOutcome::Pass,
        }
        KeyOutcome::Consumed
    }

    fn on_paste(&mut self, s: &str) -> bool {
        if self.composing {
            self.input.insert(&s.replace('\n', " "));
            return true;
        }
        false
    }

    fn on_msg(&mut self, msg: &Msg) -> bool {
        match msg {
            Msg::Work(WorkEvent::Agent(ev)) => {
                let mut ws = self.ws.borrow_mut();
                let crate::tui::workspace::Workspace { agent, db, .. } = &mut *ws;
                let Some(a) = agent.as_mut() else {
                    return true;
                };
                let notice = a.apply(db, ev);
                if let Some(n) = notice {
                    ws.notice(n);
                }
                if matches!(ev, crate::work::acp::AgentEvent::Exited) {
                    self.history_for = None;
                }
                true
            }
            Msg::PickUp(id) => {
                let mut ws = self.ws.borrow_mut();
                if ws.story().and_then(|s| s.id) == Some(*id) {
                    // The keyboard goes to the chat, not the list.
                    ws.wside.focus = false;
                    self.history_for = None;
                    self.composing = true;
                    self.scroll_back = 0;
                    self.goto = Some(AGENT);
                }
                true
            }
            Msg::Confirm(ConfirmId::StopAgent, true) => {
                let mut ws = self.ws.borrow_mut();
                if let Some(a) = ws.agent.as_mut() {
                    a.stop();
                }
                ws.notice("agent stopped");
                true
            }
            Msg::Reload => {
                self.history_for = None;
                false
            }
            _ => false,
        }
    }

    fn quit_guard(&self) -> Option<String> {
        let ws = self.ws.borrow();
        ws.agent
            .as_ref()
            .filter(|a| a.alive && a.busy)
            .map(|_| "The agent is still working; quitting stops it.".to_string())
    }
}
