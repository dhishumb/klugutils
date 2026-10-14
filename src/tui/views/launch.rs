//! Placeholder until its milestone.

use ratatui::{Frame, layout::Rect};

use crate::tui::{app::View, event::UiSender, msg::Msg, theme::Theme, workspace::Shared};

pub struct LaunchView {
    #[allow(dead_code)]
    ws: Shared,
    #[allow(dead_code)]
    tx: UiSender<Msg>,
}

impl LaunchView {
    pub fn new(ws: Shared, tx: UiSender<Msg>) -> Self {
        Self { ws, tx }
    }
}

impl View<Msg> for LaunchView {
    fn title(&self) -> &str {
        "launch"
    }

    fn render(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        super::empty_hint(f, area, "coming soon", theme);
    }
}
