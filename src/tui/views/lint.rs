//! Placeholder until its milestone.

use ratatui::{Frame, layout::Rect};

use crate::tui::{app::View, event::UiSender, msg::Msg, theme::Theme, workspace::Shared};

pub struct LintView {
    #[allow(dead_code)]
    ws: Shared,
    #[allow(dead_code)]
    tx: UiSender<Msg>,
}

impl LintView {
    pub fn new(ws: Shared, tx: UiSender<Msg>) -> Self {
        Self { ws, tx }
    }
}

impl View<Msg> for LintView {
    fn title(&self) -> &str {
        "lint"
    }

    fn render(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        super::empty_hint(f, area, "coming soon", theme);
    }
}
