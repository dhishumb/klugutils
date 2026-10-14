//! Run tab: the launch picker (apps, env, mode, pre-flight) until a run
//! starts, then the dashboard of that run. `n` on a finished run goes
//! back to the picker; `R` relaunches from the dashboard as before.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{Frame, layout::Rect};

use crate::tui::{
    app::{KeyOutcome, View},
    event::{LogLine, UiSender},
    msg::Msg,
    theme::Theme,
    widgets::plain,
    workspace::Shared,
};

use super::{dashboard::DashboardView, launch::LaunchView};

pub struct RunTab {
    ws: Shared,
    launch: LaunchView,
    dash: DashboardView,
    /// Show the picker although a (finished) run exists.
    picker: bool,
}

impl RunTab {
    pub fn new(ws: Shared, tx: UiSender<Msg>) -> Self {
        Self {
            launch: LaunchView::new(ws.clone(), tx.clone()),
            dash: DashboardView::new(ws.clone(), tx),
            ws,
            picker: false,
        }
    }

    fn showing_dash(&self) -> bool {
        self.ws.borrow().run.is_some() && !self.picker
    }
}

impl View<Msg> for RunTab {
    fn title(&self) -> &str {
        "run"
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        if self.showing_dash() {
            let mut h = self.dash.hints();
            if !self.ws.borrow().run.as_ref().is_some_and(|r| r.is_active()) {
                h.push(("n", "new launch"));
            }
            h
        } else {
            let mut h = self.launch.hints();
            if self.ws.borrow().run.is_some() {
                h.push(("Esc", "back to the run"));
            }
            h
        }
    }

    fn captures_input(&self) -> bool {
        if self.showing_dash() {
            self.dash.captures_input()
        } else {
            self.launch.captures_input()
        }
    }

    fn quit_guard(&self) -> Option<String> {
        self.dash.quit_guard()
    }

    fn render(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        if self.showing_dash() {
            self.dash.render(f, area, theme);
        } else {
            self.launch.render(f, area, theme);
        }
    }

    fn on_key(&mut self, key: KeyEvent) -> KeyOutcome<Msg> {
        if self.showing_dash() {
            let active = self.ws.borrow().run.as_ref().is_some_and(|r| r.is_active());
            if plain(&key)
                && key.code == KeyCode::Char('n')
                && !active
                && !self.dash.captures_input()
            {
                self.picker = true;
                return KeyOutcome::Consumed;
            }
            return self.dash.on_key(key);
        }
        if key.code == KeyCode::Esc
            && self.ws.borrow().run.is_some()
            && !self.launch.captures_input()
        {
            self.picker = false;
            return KeyOutcome::Consumed;
        }
        let out = self.launch.on_key(key);
        // A started launch lands on the dashboard.
        if matches!(out, KeyOutcome::Goto(i) if i == super::RUN) {
            self.picker = false;
            return KeyOutcome::Consumed;
        }
        out
    }

    fn on_paste(&mut self, s: &str) -> bool {
        self.launch.on_paste(s) | self.dash.on_paste(s)
    }

    fn on_log(&mut self, line: &LogLine) -> bool {
        self.dash.on_log(line) | self.launch.on_log(line)
    }

    fn on_tick(&mut self) {
        self.launch.on_tick();
        self.dash.on_tick();
    }

    fn poll(&mut self) -> bool {
        self.launch.poll() | self.dash.poll()
    }

    fn on_msg(&mut self, msg: &Msg) -> bool {
        let a = self.launch.on_msg(msg);
        let b = self.dash.on_msg(msg);
        if matches!(msg, Msg::Run(crate::launch::RunEvent::Planned { .. })) {
            self.picker = false;
        }
        a | b
    }

    fn take_overlay(&mut self) -> Option<Box<dyn View<Msg>>> {
        self.launch
            .take_overlay()
            .or_else(|| self.dash.take_overlay())
    }
}
