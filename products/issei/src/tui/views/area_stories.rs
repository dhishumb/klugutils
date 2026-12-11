//! Tab 4, **stories**: the stories list on the left, the selected
//! story's page on the right in two panes, `Tab` switching them:
//!
//! - **Work**: the story, its repos, notes and plan ([`StoryView`]).
//! - **Agent**: the coding agent's chat and activity ([`AgentView`]).
//!
//! Each pane is the old tab as it was, around the one stories list
//! ([`StoryTab`]; the Work one is the primary that owns the story
//! bookkeeping messages, the Agent view alone folds agent events). The
//! list has the keyboard after `h` / Esc, the pane after `l` / Enter. A
//! view that hands over to the agent (`s` in the story, a plan just
//! written) shows the Agent pane.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{Frame, layout::Rect};

use crate::tui::{
    app::{KeyOutcome, SuspendJob, View},
    event::{LogLine, UiSender},
    msg::Msg,
    theme::Theme,
    workspace::Shared,
};

use super::{AGENT, agent::AgentView, legend, stories::StoryTab, story::StoryView};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pane {
    Work,
    Agent,
}

pub struct StoriesArea {
    ws: Shared,
    work: StoryTab,
    agent: StoryTab,
    pane: Pane,
}

impl StoriesArea {
    pub fn new(ws: Shared, tx: UiSender<Msg>) -> Self {
        Self {
            work: StoryTab::new(
                ws.clone(),
                tx.clone(),
                Box::new(StoryView::new(ws.clone(), tx.clone())),
                true,
            ),
            agent: StoryTab::new(
                ws.clone(),
                tx.clone(),
                Box::new(AgentView::new(ws.clone(), tx.clone())),
                false,
            ),
            ws,
            pane: Pane::Work,
        }
    }

    pub fn pane(&self) -> Pane {
        self.pane
    }

    fn shown(&self) -> &StoryTab {
        match self.pane {
            Pane::Work => &self.work,
            Pane::Agent => &self.agent,
        }
    }

    fn shown_mut(&mut self) -> &mut StoryTab {
        match self.pane {
            Pane::Work => &mut self.work,
            Pane::Agent => &mut self.agent,
        }
    }

    fn show_agent(&mut self) {
        self.pane = Pane::Agent;
        self.ws.borrow_mut().wside.focus = false;
    }

    fn legend_keys(&self) -> Vec<(&'static str, &'static str)> {
        if self.ws.borrow().wside.focus {
            return vec![
                ("l", "open"),
                ("a", "add (Jira)"),
                ("n", "new"),
                ("d", "remove"),
                ("r", "fetch again"),
                ("f", "your Jira"),
                ("Tab", "work/agent"),
            ];
        }
        let mut k = match self.pane {
            Pane::Work => vec![
                ("s", "pick up"),
                ("p", "repos"),
                ("e", "edit"),
                ("w", "plan"),
                ("b", "git"),
            ],
            Pane::Agent => vec![("s", "start / next"), ("i", "type"), ("c", "cancel turn")],
        };
        k.push(("h", "list"));
        k.push(("Tab", "work/agent"));
        k
    }
}

impl View<Msg> for StoriesArea {
    fn title(&self) -> &str {
        "stories"
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        let mut h: Vec<(&'static str, &'static str)> = self
            .shown()
            .hints()
            .into_iter()
            .filter(|(k, _)| *k != "Tab")
            .map(|(k, v)| if k == "h / Tab" { ("h", v) } else { (k, v) })
            .collect();
        if !self.captures_input() {
            h.push(("Tab", "work ↔ agent pane"));
        }
        h
    }

    fn captures_input(&self) -> bool {
        self.shown().captures_input()
    }

    fn quit_guard(&self) -> Option<String> {
        self.agent.quit_guard().or_else(|| self.work.quit_guard())
    }

    fn render(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let list = self.ws.borrow().wside.focus;
        let place = [
            ("stories", true),
            ("list", list),
            ("work", !list && self.pane == Pane::Work),
            ("agent", !list && self.pane == Pane::Agent),
        ];
        let keys = self.legend_keys();
        let area = legend(f, area, &place, &keys, theme);
        self.shown_mut().render(f, area, theme);
    }

    fn on_key(&mut self, key: KeyEvent) -> KeyOutcome<Msg> {
        if matches!(key.code, KeyCode::Tab | KeyCode::BackTab) && !self.captures_input() {
            self.pane = match self.pane {
                Pane::Work => Pane::Agent,
                Pane::Agent => Pane::Work,
            };
            return KeyOutcome::Consumed;
        }
        let out = self.shown_mut().on_key(key);
        if matches!(out, KeyOutcome::Goto(i) if i == AGENT) {
            self.show_agent();
            return KeyOutcome::Consumed;
        }
        out
    }

    fn on_paste(&mut self, s: &str) -> bool {
        self.shown_mut().on_paste(s)
    }

    fn on_log(&mut self, line: &LogLine) -> bool {
        self.work.on_log(line) | self.agent.on_log(line)
    }

    fn on_tick(&mut self) {
        self.work.on_tick();
        self.agent.on_tick();
    }

    fn poll(&mut self) -> bool {
        self.work.poll() | self.agent.poll()
    }

    fn on_msg(&mut self, msg: &Msg) -> bool {
        self.work.on_msg(msg) | self.agent.on_msg(msg)
    }

    fn take_overlay(&mut self) -> Option<Box<dyn View<Msg>>> {
        self.work
            .take_overlay()
            .or_else(|| self.agent.take_overlay())
    }

    fn take_suspend(&mut self) -> Option<SuspendJob<Msg>> {
        self.work
            .take_suspend()
            .or_else(|| self.agent.take_suspend())
    }

    fn take_goto(&mut self) -> Option<usize> {
        let mut out = None;
        for g in [self.work.take_goto(), self.agent.take_goto()]
            .into_iter()
            .flatten()
        {
            if g == AGENT {
                self.show_agent();
                // Show the stories tab itself, where the pane now is.
                out = Some(super::STORIES);
            } else {
                out = Some(g);
            }
        }
        out
    }
}
