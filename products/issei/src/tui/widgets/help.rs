//! The `?` overlay: every key the focused view and the shell offer.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::Rect,
    style::Style,
    widgets::{Block, Padding},
};

use super::{KvTable, plain};
use crate::tui::{
    app::{KeyOutcome, View},
    overlay,
    theme::Theme,
};

/// A centred key/action table. `?`, `q`, Esc or Enter close it; every
/// other key is swallowed so it cannot act on the view underneath.
pub struct Help {
    title: String,
    hints: Vec<(&'static str, &'static str)>,
}

impl Help {
    pub fn new(title: impl Into<String>, hints: Vec<(&'static str, &'static str)>) -> Self {
        Self {
            title: title.into(),
            hints,
        }
    }

    pub fn hints(&self) -> &[(&'static str, &'static str)] {
        &self.hints
    }
}

impl<M> View<M> for Help {
    fn title(&self) -> &str {
        &self.title
    }

    fn render(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let table = KvTable::new(*theme)
            .rows(self.hints.iter().copied())
            .keys_right(true);
        // Borders (2) + padding (2), at least wide enough for the title.
        let w = (table.natural_width() + 4).max(self.title.len() + 6);
        let h = self.hints.len() + 2;
        let r = overlay::centered(
            area,
            w.min(u16::MAX as usize) as u16,
            h.min(u16::MAX as usize) as u16,
        );
        overlay::clear(f, r, theme);
        let block = Block::bordered()
            .title(format!(" {} ", self.title))
            .border_style(Style::default().fg(theme.accent))
            .padding(Padding::horizontal(1));
        let inner = block.inner(r);
        f.render_widget(block, r);
        f.render_widget(table, inner);
    }

    fn on_key(&mut self, key: KeyEvent) -> KeyOutcome<M> {
        if plain(&key)
            && matches!(
                key.code,
                KeyCode::Esc | KeyCode::Enter | KeyCode::Char('?' | 'q')
            )
        {
            KeyOutcome::Close
        } else {
            KeyOutcome::Consumed
        }
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        vec![("Esc", "close")]
    }
}
