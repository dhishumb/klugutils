//! Work tab 2: the agent on the selected story. The chat on the left
//! (you, the agent, issei's notes, the changes made), on the right the
//! plan file (`.issei/<KEY>.md`, once written) over the activity feed
//! (the agent's plan, tool calls as they run, diffs, files, its
//! stderr), and an input line. Before the agent runs the chat is
//! issei's and walks the pick-up's stages (see [`super::pickup`]):
//! repos, the planning questions, the plan, then `s` starts the agent.
//! `i` types, Enter sends, Esc stops typing; `l` / `h` move between the
//! chat and the plan, `e` edits the plan in place (Esc saves it); `c`
//! cancels the turn, `x` stops the agent; `y` / `n` answer a permission
//! request (`Y` = allow always).

use crate::tui::keys::{Key, TYPE, Table, k, quiet};
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Paragraph},
};

use std::path::PathBuf;

use crate::sweep::Stamp;

use crate::{
    model::{Story, TurnRole},
    tui::{
        app::{KeyOutcome, View},
        event::UiSender,
        msg::{ConfirmId, Msg},
        theme::Theme,
        widgets::{Confirm, LineEdit, TextArea, plain},
        workspace::Shared,
    },
    work::{
        WorkEvent, intake, plan,
        session::{ActKind, CHAT_CAP, ChatLine, Stage, turn_lines},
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
    /// Stored transcript shown when no agent runs on the story: its last
    /// [`CHAT_CAP`] turns (older ones come with `older`).
    history: Vec<ChatLine>,
    history_for: Option<i64>,
    /// The first turn in `history`: before it, the store.
    history_floor: Option<i64>,
    /// When the chat was last drawn (the age rule: a day undrawn, what
    /// this view read from the store is dropped and read again when it
    /// is drawn).
    shown: Stamp,
    /// Lines read back from the store above the chat, while it is
    /// scrolled up past what is in memory; dropped at the bottom, on
    /// another story, or after a day undrawn.
    older: Older,
    /// A tab switch asked for by a message (`PickUp`, `PlanReady`).
    goto: Option<usize>,
    /// The selected story's plan file, as last read from disk.
    plan: Option<PlanPane>,
    /// The story `plan` was looked up for; `None` = look again.
    plan_for: Option<i64>,
    /// The keyboard is on the plan pane (else the chat).
    on_plan: bool,
    /// The plan pane is being edited.
    editing: bool,
}

/// Turns read back from the store per page.
const OLDER_PAGE: usize = 200;
/// The chat's top line while older turns are still in the store.
const MORE_ABOVE: &str = "↑ older turns in the store: ↑ or g reads the next page";

/// The transcript above what the chat keeps in memory, read a page at
/// a time as the chat is scrolled up to it. `lines` are exactly the
/// stored turns from `floor` up to (not including) `base`, and `base`
/// follows the chat's own floor, so the two meet with no turn missing
/// or shown twice.
#[derive(Default)]
struct Older {
    story: Option<i64>,
    lines: Vec<ChatLine>,
    /// The first turn of `lines` (the next page is before it); `None`
    /// until a page was read.
    floor: Option<i64>,
    /// Where `lines` end: the chat's floor when they were last brought
    /// level with it.
    base: Option<i64>,
    /// Nothing older in the store than `floor`.
    done: bool,
}

/// The plan file in the pane.
struct PlanPane {
    root: PathBuf,
    key: String,
    area: TextArea,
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
            history_floor: None,
            shown: Stamp::new(std::time::Instant::now()),
            older: Older::default(),
            goto: None,
            plan: None,
            plan_for: None,
            on_plan: false,
            editing: false,
        }
    }

    /// Read the selected story's plan file when the selection moved or
    /// it was asked for again (never while it is being edited). A small
    /// local file, read on a selection change or a message, not per
    /// frame.
    fn load_plan(&mut self) {
        if self.editing {
            return;
        }
        let ws = self.ws.borrow();
        let Some(story) = ws.story() else {
            self.plan = None;
            self.plan_for = None;
            return;
        };
        if story.id.is_some() && story.id == self.plan_for {
            return;
        }
        self.plan_for = story.id;
        // The same story read again keeps its scroll position.
        let keep = self
            .plan
            .take()
            .filter(|p| p.key == story.key)
            .map(|p| p.area);
        self.plan = story.repos.first().and_then(|r| {
            let path = plan::path(&r.root, &story.key);
            let text = std::fs::read_to_string(&path).ok()?;
            let area = match keep {
                Some(a) if a.text() == text => a,
                _ => TextArea::new(&text),
            };
            Some(PlanPane {
                root: r.root.clone(),
                key: story.key.clone(),
                area,
            })
        });
        if self.plan.is_none() {
            self.on_plan = false;
        }
    }

    /// Esc while editing: the pane's text goes to the file.
    fn save_plan(&mut self) {
        self.editing = false;
        let Some(p) = &self.plan else {
            return;
        };
        let rel = plan::rel(&p.key);
        let r = plan::write(&p.root, &p.key, &p.area.text());
        let mut ws = self.ws.borrow_mut();
        match r {
            Ok(_) => ws.notice(format!("saved {rel}")),
            Err(e) => ws.error(format!("{rel}: {e:#}")),
        }
    }

    /// Where the selected story is in the pick-up, for the chat's title.
    fn stage(&self, story: &Story) -> String {
        if story.repos.is_empty() {
            return "step 1 of 4: which repos".into();
        }
        if let Some(i) = intake::first_missing(&story.notes) {
            return format!(
                "step 2 of 4: planning question {} of {}",
                i + 1,
                intake::QUESTIONS.len()
            );
        }
        if self.plan.is_none() {
            return "step 3 of 4: the plan".into();
        }
        // Not started yet: the input line says so (`ready`).
        "step 4 of 4: the agent".into()
    }

    /// The plan is written and nothing runs: `s` starts the agent.
    fn ready(&self) -> bool {
        let ws = self.ws.borrow();
        let alive = ws.agent_for_selected().is_some_and(|a| a.alive);
        self.plan.is_some()
            && !alive
            && ws
                .story()
                .is_some_and(|s| !s.repos.is_empty() && intake::first_missing(&s.notes).is_none())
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
        let turns = id
            .and_then(|i| ws.db.recent_turns(i, CHAT_CAP).ok())
            .unwrap_or_default();
        self.history_floor = turns.first().map(|t| t.id);
        self.history = turn_lines(turns, false);
        self.scroll_back = 0;
    }

    /// The age rule: what this view read from the store and has not
    /// drawn for a day goes; drawing it again reads it again.
    fn sweep(&mut self, now: std::time::Instant) {
        if self.shown.stale(now) {
            self.history = Vec::new();
            self.history_for = None;
            self.history_floor = None;
            self.older = Older::default();
        }
    }

    /// The lines above the chat: dropped when they are not wanted (the
    /// bottom, another story), the gap filled when the chat let more go
    /// since, and one more page read when the chat is scrolled past its
    /// top (`want`). `base` is the chat's own floor, `tools` whether it
    /// shows change lines.
    fn older_lines(
        older: &mut Older,
        db: &crate::db::Db,
        story: Option<i64>,
        base: Option<i64>,
        tools: bool,
        bottom: bool,
        want: bool,
    ) {
        if older.story != story || bottom {
            *older = Older {
                story,
                ..Older::default()
            };
        }
        let Some(story) = story else { return };
        // Level with the chat's floor: the turns it let go since are
        // read; a floor that moved back (a new session on the story)
        // takes back what it holds again.
        match (older.base, base) {
            (Some(from), Some(to)) if to > from => {
                let gap = db.turns_between(story, from, to).unwrap_or_default();
                older.lines.extend(turn_lines(gap, tools));
                older.base = Some(to);
            }
            (Some(from), Some(to)) if to < from => {
                older.lines.retain(|l| l.turn.is_some_and(|t| t < to));
                older.floor = older.floor.map(|f| f.min(to));
                older.base = Some(to);
            }
            // The chat holds everything again: nothing is above it.
            (Some(_), None) => {
                *older = Older {
                    story: Some(story),
                    ..Older::default()
                }
            }
            _ => {}
        }
        // Nothing stored before the chat: nothing to read.
        let Some(base) = base else { return };
        if !want || older.done {
            return;
        }
        let floor = older.floor.unwrap_or(base);
        // One more than a page: whether anything is left above is known,
        // not guessed from a full page.
        let mut page = db
            .turns_before(story, floor, OLDER_PAGE + 1)
            .unwrap_or_default();
        older.done = page.len() <= OLDER_PAGE;
        if !older.done {
            page.remove(0);
        }
        older.floor = Some(page.first().map_or(floor, |t| t.id));
        older.base = older.base.or(Some(base));
        let mut lines = turn_lines(page, tools);
        lines.append(&mut older.lines);
        older.lines = lines;
    }

    /// Older turns are known to be left in the store above what is
    /// shown (said on the chat's top line).
    fn more_above(&self, base: Option<i64>) -> bool {
        base.is_some() && self.older.floor.is_some() && !self.older.done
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

    fn chat_lines<'b>(
        &self,
        chat: impl Iterator<Item = &'b ChatLine>,
        width: usize,
        theme: &Theme,
    ) -> Vec<Line<'static>> {
        let text_w = width.saturating_sub(GUTTER).max(8);
        let mut out = Vec::new();
        for (i, l) in chat.enumerate() {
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
        let ready = self.ready();
        let ws = self.ws.borrow();
        let agent = ws.agent_for_selected();
        let key = ws.story().map(|s| s.key.clone()).unwrap_or_default();
        let stage = ws.story().map(|s| self.stage(s)).unwrap_or_default();
        let (chat, title): (&[ChatLine], String) = match agent {
            Some(a) if a.stage == Stage::Intake => {
                (&a.chat, format!(" picking up {key} — {stage} "))
            }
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
            None => (&self.history, format!(" {key} — {stage} ")),
        };
        let [log_area, input_area] =
            Layout::vertical([Constraint::Min(3), Constraint::Length(3)]).areas(area);
        let block = Block::bordered()
            .title(crate::tui::text::truncate(
                &title,
                log_area.width.saturating_sub(2) as usize,
            ))
            .border_style(Style::default().fg(
                if agent.is_some_and(|a| a.busy) || (!self.on_plan && self.plan.is_some()) {
                    theme.accent
                } else {
                    theme.muted
                },
            ));
        let inner = block.inner(log_area);
        f.render_widget(block, log_area);
        // What the chat holds in memory, and before it the store's
        // turns, read a page at a time when scrolled up past its top.
        self.shown.touch(std::time::Instant::now());
        let (base, tools) = match agent {
            Some(a) => (a.earlier, true),
            None => (self.history_floor, false),
        };
        let story = ws.story().and_then(|s| s.id);
        let (width, h) = (inner.width as usize, inner.height as usize);
        let mut want = false;
        let lines = loop {
            Self::older_lines(
                &mut self.older,
                &ws.db,
                story,
                base,
                tools,
                self.scroll_back == 0,
                want,
            );
            let mut lines = Vec::new();
            if self.more_above(base) {
                lines.push(Line::from(Span::styled(
                    MORE_ABOVE,
                    Style::default().fg(theme.muted),
                )));
                lines.push(Line::from(""));
            }
            lines.extend(self.chat_lines(self.older.lines.iter().chain(chat), width, theme));
            let max_back = lines.len().saturating_sub(h);
            if self.scroll_back > max_back && !want && base.is_some() && !self.older.done {
                want = true;
                continue;
            }
            break lines;
        };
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
                (true, true, true) => " your answer (Enter; every question needs one; Esc stops typing) ",
                (true, true, false) => " a repo or an instruction (Enter adds, an empty line moves on, Esc stops typing) ",
                (true, false, _) => " message (Enter sends, Esc stops) ",
                (false, ..) if ready => " the agent has not started — press s to start ",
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

    /// The plan pane over the activity feed (the plan alone before the
    /// agent runs).
    fn render_right(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        if self.plan.is_none() {
            self.render_activity(f, area, theme);
            return;
        }
        let running = self
            .ws
            .borrow()
            .agent_for_selected()
            .is_some_and(|a| a.stage == Stage::Agent);
        let (plan_area, act) = if running {
            let [p, a] =
                Layout::vertical([Constraint::Percentage(50), Constraint::Min(5)]).areas(area);
            (p, Some(a))
        } else {
            (area, None)
        };
        let focused = self.on_plan || self.editing;
        let title = match &self.plan {
            Some(p) if self.editing => format!(" {} — editing; Esc saves ", plan::rel(&p.key)),
            Some(p) => format!(" {} — e edits ", plan::rel(&p.key)),
            None => String::new(),
        };
        let block = Block::bordered()
            .title(crate::tui::text::truncate(
                &title,
                plan_area.width.saturating_sub(2) as usize,
            ))
            .border_style(Style::default().fg(if focused { theme.accent } else { theme.muted }));
        let inner = block.inner(plan_area);
        f.render_widget(block, plan_area);
        let editing = self.editing;
        if let Some(p) = self.plan.as_mut() {
            p.area.render(f, inner, Style::default(), editing);
        }
        if let Some(a) = act {
            self.render_activity(f, a, theme);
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
            empty_hint(
                f,
                inner,
                "the plan file, then the agent's tool calls and diffs, show here",
                theme,
            );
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
            // The answer keys, as the table names them.
            let has_always = p.option("allow_always").is_some();
            let answers: Vec<String> = ["y", "Y", "n"]
                .into_iter()
                .filter(|k| has_always || *k != "Y")
                .filter_map(|k| CHAT.row(k).map(|r| format!("{k} {}", r.short)))
                .collect();
            text.push(Line::from(Span::styled(answers.join("   "), muted)));
            f.render_widget(Paragraph::new(text), inner);
        }
    }
}

const AGENT_ROWS: &[Key] = &[
    k(
        "i, Enter",
        "type",
        "write to the agent (picks the story up first)",
    ),
    k(
        "s",
        "start",
        "pick up the story, the next step, or start the agent",
    ),
    k("y", "allow", "allow what the agent asks"),
    k("Y", "always", "allow it always"),
    k("n", "reject", "reject what the agent asks"),
    k("c", "cancel", "cancel the agent's turn"),
    k("x", "stop", "stop the agent (asks first)"),
    k("e", "edit plan", "edit the plan here (Esc saves)"),
];

const CHAT_ROWS: &[Key] = &[
    k("l, Right", "plan", "the plan pane"),
    k("h, Left, Esc", "list", "back to the stories list"),
];

const PLAN_ROWS: &[Key] = &[
    k("h, Left", "chat", "back to the chat"),
    k("Esc", "list", "back to the stories list"),
];

const COMPOSE_ROWS: &[Key] = &[
    k(
        TYPE,
        "message",
        "a repo, a note or an answer; to the agent once it runs",
    ),
    k("Enter", "send", "send the line (an empty one moves on)"),
    k("Esc", "stop", "stop typing"),
    quiet("Backspace", "delete the character before the cursor"),
];

/// The agent pane: the chat.
pub static CHAT: Table = Table {
    here: "stories › agent",
    parts: &[AGENT_ROWS, CHAT_ROWS, super::stories::PANE],
};

/// The agent pane: the plan.
pub static PLAN: Table = Table {
    here: "stories › agent plan",
    parts: &[AGENT_ROWS, PLAN_ROWS, super::stories::PANE],
};

/// The agent pane: a line being typed.
pub static COMPOSE: Table = Table {
    here: "stories › agent typing",
    parts: &[COMPOSE_ROWS],
};

/// The plan being edited.
pub static PLAN_EDIT: Table = Table {
    here: "stories › plan text",
    parts: &[super::story::TEXT_ROWS],
};

impl View<Msg> for AgentView {
    fn title(&self) -> &str {
        "agent"
    }

    fn take_goto(&mut self) -> Option<usize> {
        self.goto.take()
    }

    fn keys(&self) -> &'static Table {
        if self.editing {
            &PLAN_EDIT
        } else if self.composing {
            &COMPOSE
        } else if self.on_plan && self.plan.is_some() {
            &PLAN
        } else {
            &CHAT
        }
    }

    fn captures_input(&self) -> bool {
        self.composing || self.editing
    }

    fn on_tick(&mut self) {
        self.sweep(std::time::Instant::now());
    }

    fn render(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        self.load_history();
        self.load_plan();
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
        self.render_right(f, act, theme);
    }

    fn on_key(&mut self, key: KeyEvent) -> KeyOutcome<Msg> {
        if self.editing {
            if key.code == KeyCode::Esc {
                self.save_plan();
            } else if let Some(p) = self.plan.as_mut() {
                p.area.on_key(key);
            }
            return KeyOutcome::Consumed;
        }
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
        if let Some(nv) = nav(&key)
            && self.on_plan
            && let Some(p) = self.plan.as_mut()
        {
            let page = p.area.page() as isize;
            match nv {
                Nav::Down => p.area.scroll(1),
                Nav::Up => p.area.scroll(-1),
                Nav::PageDown => p.area.scroll(page),
                Nav::PageUp => p.area.scroll(-page),
                Nav::Top => p.area.scroll_top(),
                Nav::Bottom => p.area.scroll_bottom(),
                Nav::Left => self.on_plan = false,
                Nav::Right => {}
            }
            return KeyOutcome::Consumed;
        }
        if let Some(nv) = nav(&key) {
            match nv {
                // Right is the plan pane's key, with or without a plan.
                Nav::Right => self.on_plan = self.plan.is_some(),
                Nav::Down => self.scroll_back = self.scroll_back.saturating_sub(1),
                Nav::Up => self.scroll_back += 1,
                Nav::PageDown => self.scroll_back = self.scroll_back.saturating_sub(PAGE),
                Nav::PageUp => self.scroll_back += PAGE,
                Nav::Bottom => self.scroll_back = 0,
                Nav::Top => self.scroll_back = usize::MAX / 2,
                Nav::Left => return KeyOutcome::Pass,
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
            KeyCode::Char('s') => match pickup::pick_up(&self.ws, &self.tx) {
                Ok(pickup::Step::Intake) => {
                    self.history_for = None;
                    self.composing = true;
                }
                Ok(_) => self.composing = false,
                Err(e) => self.ws.borrow_mut().error(e),
            },
            KeyCode::Char('e') => {
                if self.plan.is_some() {
                    self.editing = true;
                    self.on_plan = true;
                } else {
                    self.ws
                        .borrow_mut()
                        .error("no plan file yet: s writes it after the planning questions");
                }
            }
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
                    "Stop the agent? Its edits stay in the repos; the transcript is kept.",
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
        if self.editing
            && let Some(p) = self.plan.as_mut()
        {
            p.area.insert(s);
            return true;
        }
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
                // The agent may have written its steps into the plan.
                if matches!(
                    ev,
                    crate::work::acp::AgentEvent::Exited
                        | crate::work::acp::AgentEvent::TurnDone { .. }
                ) {
                    self.plan_for = None;
                }
                true
            }
            Msg::Work(WorkEvent::Suggested { story_id, result }) => {
                pickup::suggested(&self.ws, *story_id, result);
                true
            }
            Msg::PlanReady(id) => {
                let mut ws = self.ws.borrow_mut();
                self.plan_for = None;
                if ws.story().and_then(|s| s.id) == Some(*id) {
                    // The plan is shown: the keyboard goes to it.
                    ws.wside.focus = false;
                    self.composing = false;
                    self.on_plan = true;
                    self.goto = Some(AGENT);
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
                self.plan_for = None;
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

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::{
        db::Db, model::Story, tui::EventBus, tui::workspace::Workspace, work::session::AgentState,
    };

    /// The transcript this view read from the store goes after a day
    /// undrawn, and is read again (whole) when it is drawn.
    #[test]
    fn the_stored_transcript_read_for_the_view_goes_after_a_day_undrawn() {
        let h = Duration::from_secs(3600);
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(dir.path()).unwrap();
        let mut s = Story::new("OLD-1");
        db.insert_story(&mut s).unwrap();
        for i in 0..10 {
            db.add_turn(s.id.unwrap(), TurnRole::User, &format!("t{i}"))
                .unwrap();
        }
        let ws = Workspace::with_db(db).unwrap().shared();
        ws.borrow_mut().reload().unwrap();
        let bus: EventBus<Msg> = EventBus::new();
        let mut v = AgentView::new(ws.clone(), bus.sender());
        let t0 = Instant::now();
        v.load_history();
        assert_eq!(v.history.len(), 10);
        v.sweep(t0 + 23 * h);
        assert_eq!(v.history.len(), 10, "drawn within the day");
        v.shown.touch(t0 + 20 * h);
        v.sweep(t0 + 30 * h);
        assert_eq!(v.history.len(), 10, "drawn at 20 h");
        v.sweep(t0 + 45 * h);
        assert!(v.history.is_empty() && v.history_for.is_none());
        v.load_history();
        assert_eq!(v.history.len(), 10, "read again when drawn");
    }

    /// One agent turn as the agent sends it: text, two files written
    /// (one change line in the chat, two stored turns), more text, and
    /// the end of the turn unless `open`.
    fn turn(st: &mut AgentState, db: &Db, k: usize, open: bool) {
        use crate::work::acp::AgentEvent;
        st.said(db, &format!("you {k}"));
        st.apply(db, &AgentEvent::Text(format!("looking {k}")));
        st.apply(db, &AgentEvent::FileWritten(format!("/r/a{k}.rs").into()));
        st.apply(db, &AgentEvent::FileWritten(format!("/r/b{k}.rs").into()));
        st.apply(db, &AgentEvent::Text(format!("done {k}")));
        if !open {
            st.apply(
                db,
                &AgentEvent::TurnDone {
                    stop_reason: "end_turn".into(),
                    input_tokens: None,
                    output_tokens: None,
                },
            );
        }
    }

    /// Everything the chat shows, from its top, as stored turns: a change
    /// line stands for one turn per line of it; a line still streaming
    /// (not stored yet) is left out.
    fn shown(v: &AgentView) -> Vec<(TurnRole, String)> {
        let ws = v.ws.borrow();
        let chat = &ws.agent_for_selected().unwrap().chat;
        v.older
            .lines
            .iter()
            .chain(chat)
            .filter(|l| !l.streaming)
            .flat_map(|l| match l.role {
                TurnRole::Tool => l
                    .text
                    .lines()
                    .map(|t| (l.role, t.to_string()))
                    .collect::<Vec<_>>(),
                _ => vec![(l.role, l.text.clone())],
            })
            .collect()
    }

    fn stored(v: &AgentView, sid: i64) -> Vec<(TurnRole, String)> {
        let ws = v.ws.borrow();
        let turns = ws.db.list_turns(sid).unwrap();
        turns.into_iter().map(|t| (t.role, t.body)).collect()
    }

    /// What is shown is what is stored, or the first place it is not.
    #[track_caller]
    fn same(v: &AgentView, sid: i64) {
        let (a, b) = (shown(v), stored(v, sid));
        if let Some(i) = (0..a.len().max(b.len())).find(|&i| a.get(i) != b.get(i)) {
            let w =
                |x: &[(TurnRole, String)]| x[i.saturating_sub(2)..(i + 3).min(x.len())].to_vec();
            panic!(
                "shown {} turns, stored {}; first difference at {i}:\n shown  {:?}\n stored {:?}",
                a.len(),
                b.len(),
                w(&a),
                w(&b)
            );
        }
    }

    fn draw(v: &mut AgentView) -> Vec<String> {
        use ratatui::{Terminal, backend::TestBackend};
        let (w, h) = (80u16, 30u16);
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| v.render_chat(f, f.area(), &Theme::default()))
            .unwrap();
        let buf = term.backend().buffer();
        (0..h)
            .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>())
            .collect()
    }

    /// `g` until the top of the whole transcript is on screen; the
    /// number of presses.
    fn to_top(v: &mut AgentView) -> usize {
        let g = KeyEvent::new(KeyCode::Char('g'), crossterm::event::KeyModifiers::NONE);
        for presses in 1..100 {
            v.on_key(g);
            let screen = draw(v);
            // Not at the real top: the top row says that more is coming
            // (a missing line here shows as a missing turn in `same`).
            if !screen[1].contains(MORE_ABOVE) {
                return presses;
            }
            // And it is true: there is a turn above the first shown.
            let ws = v.ws.borrow();
            let (story, floor) = (v.older.story.unwrap(), v.older.floor.unwrap());
            assert!(!ws.db.turns_before(story, floor, 1).unwrap().is_empty());
        }
        panic!("never reached the top");
    }

    /// Scrolled from the bottom to the very top, the chat shows every
    /// stored turn once, in the store's order - whatever the chat let go
    /// and when: while scrolled up, while the agent's text streams
    /// between the changes it makes, and after the day-idle trim.
    #[test]
    fn scrolled_to_the_top_the_chat_shows_every_stored_turn_once_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(dir.path()).unwrap();
        let mut s = Story::new("LONG-2");
        db.insert_story(&mut s).unwrap();
        let sid = s.id.unwrap();
        let ws = Workspace::with_db(db).unwrap().shared();
        ws.borrow_mut().reload().unwrap();
        ws.borrow_mut().agent = Some(AgentState::new(sid, Vec::new()));
        let bus: EventBus<Msg> = EventBus::new();
        let mut v = AgentView::new(ws.clone(), bus.sender());
        let run = |ws: &Shared, from: usize, to: usize, open_last: bool| {
            let mut w = ws.borrow_mut();
            let crate::tui::workspace::Workspace { agent, db, .. } = &mut *w;
            let st = agent.as_mut().unwrap();
            for k in from..to {
                turn(st, db, k, open_last && k + 1 == to);
            }
        };
        // Long enough for the chat to let lines go (4 lines a turn).
        run(&ws, 0, 200, false);
        draw(&mut v);
        let top = to_top(&mut v);
        same(&v, sid);
        assert!(top > 1, "the first press cannot hold it all");
        // Scrolled up a little, more turns arrive and the chat lets more
        // go; the last one still streaming.
        v.on_key(KeyEvent::new(
            KeyCode::Char('G'),
            crossterm::event::KeyModifiers::NONE,
        ));
        draw(&mut v);
        v.on_key(KeyEvent::new(
            KeyCode::Up,
            crossterm::event::KeyModifiers::NONE,
        ));
        draw(&mut v);
        run(&ws, 200, 330, true);
        draw(&mut v);
        to_top(&mut v);
        same(&v, sid);
        // The turn ends; a day later the chat keeps 50 lines.
        {
            let mut w = ws.borrow_mut();
            let crate::tui::workspace::Workspace { agent, db, .. } = &mut *w;
            let st = agent.as_mut().unwrap();
            st.apply(
                db,
                &crate::work::acp::AgentEvent::TurnDone {
                    stop_reason: "end_turn".into(),
                    input_tokens: None,
                    output_tokens: None,
                },
            );
            let later = Instant::now() + Duration::from_secs(25 * 3600);
            assert!(st.sweep(later));
            assert_eq!(st.chat.len(), crate::work::session::IDLE_CHAT);
        }
        draw(&mut v);
        to_top(&mut v);
        same(&v, sid);
        // Still scrolled up, the story is picked up again: a new session
        // holds the last page, more than the trimmed one did.
        {
            let mut w = ws.borrow_mut();
            let history = w.db.recent_turns(sid, CHAT_CAP).unwrap();
            w.agent = Some(AgentState::new(sid, history));
        }
        draw(&mut v);
        same(&v, sid);
        to_top(&mut v);
        same(&v, sid);
        // From the bottom again: the same.
        v.on_key(KeyEvent::new(
            KeyCode::Char('G'),
            crossterm::event::KeyModifiers::NONE,
        ));
        draw(&mut v);
        to_top(&mut v);
        same(&v, sid);
    }

    /// A page read says exactly whether anything is left above it, also
    /// when what is left is a whole number of pages.
    #[test]
    fn the_last_full_page_is_known_to_be_the_last() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(dir.path()).unwrap();
        let mut s = Story::new("PAGES-1");
        db.insert_story(&mut s).unwrap();
        let sid = s.id.unwrap();
        let ids: Vec<i64> = (0..2 * OLDER_PAGE + 5)
            .map(|i| db.add_turn(sid, TurnRole::User, &format!("t{i}")).unwrap())
            .collect();
        let base = Some(ids[2 * OLDER_PAGE]);
        let mut older = Older::default();
        AgentView::older_lines(&mut older, &db, Some(sid), base, true, false, true);
        assert!(!older.done && older.lines.len() == OLDER_PAGE);
        AgentView::older_lines(&mut older, &db, Some(sid), base, true, false, true);
        assert_eq!(older.lines.len(), 2 * OLDER_PAGE);
        assert!(older.done, "two whole pages were all there was");
        assert_eq!(older.lines[0].text, "t0");
    }

    /// A short chat scrolled to its top (nothing older to read) and kept
    /// there while it grows past what it keeps: the lines it lets go
    /// are shown above it, none lost - a new story's chat, and one
    /// picked up with a few turns.
    #[test]
    fn a_short_chat_scrolled_up_while_it_grows_loses_no_turn() {
        for picked_up in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let db = Db::open(dir.path()).unwrap();
            let mut s = Story::new("GROW-1");
            db.insert_story(&mut s).unwrap();
            let sid = s.id.unwrap();
            let history = if picked_up {
                for i in 0..3 {
                    db.add_turn(sid, TurnRole::User, &format!("before {i}"))
                        .unwrap();
                }
                db.list_turns(sid).unwrap()
            } else {
                Vec::new()
            };
            let ws = Workspace::with_db(db).unwrap().shared();
            ws.borrow_mut().reload().unwrap();
            ws.borrow_mut().agent = Some(AgentState::new(sid, history));
            let bus: EventBus<Msg> = EventBus::new();
            let mut v = AgentView::new(ws.clone(), bus.sender());
            // More than a screen, less than the chat lets go.
            {
                let mut w = ws.borrow_mut();
                let crate::tui::workspace::Workspace { agent, db, .. } = &mut *w;
                for k in 0..10 {
                    turn(agent.as_mut().unwrap(), db, k, false);
                }
            }
            draw(&mut v);
            to_top(&mut v);
            assert!(v.scroll_back > 0, "scrolled up");
            same(&v, sid);
            {
                let mut w = ws.borrow_mut();
                let crate::tui::workspace::Workspace { agent, db, .. } = &mut *w;
                for k in 10..200 {
                    turn(agent.as_mut().unwrap(), db, k, false);
                }
            }
            draw(&mut v);
            to_top(&mut v);
            same(&v, sid);
        }
    }
}
