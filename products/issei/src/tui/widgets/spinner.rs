//! A braille spinner advanced once per tick.

use ratatui::{buffer::Buffer, layout::Rect, style::Style, widgets::Widget};

/// The frames, in order.
pub const FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// Owned by a view; call [`Spinner::tick`] from [`crate::tui::View::on_tick`]
/// (the shell redraws on every tick anyway, so the spinner animates at
/// the loop's tick rate without asking for extra frames).
#[derive(Clone, Debug, Default)]
pub struct Spinner {
    frame: usize,
    pub label: Option<String>,
    pub style: Style,
}

impl Spinner {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    /// Advance one frame.
    pub fn tick(&mut self) {
        self.frame = (self.frame + 1) % FRAMES.len();
    }

    pub fn symbol(&self) -> &'static str {
        FRAMES[self.frame]
    }
}

impl Widget for &Spinner {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.is_empty() {
            return;
        }
        let s = match &self.label {
            Some(l) => format!("{} {l}", self.symbol()),
            None => self.symbol().to_string(),
        };
        buf.set_stringn(area.x, area.y, s, area.width as usize, self.style);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticks_cycle_through_the_frames() {
        let mut s = Spinner::new().label("transcribing");
        assert_eq!(s.symbol(), "⠋");
        s.tick();
        assert_eq!(s.symbol(), "⠙");
        for _ in 0..FRAMES.len() {
            s.tick();
        }
        assert_eq!(s.symbol(), "⠙", "wraps around");
        let mut buf = Buffer::empty(Rect::new(0, 0, 8, 1));
        (&s).render(buf.area, &mut buf);
        let row: String = (0..8).map(|x| buf[(x, 0)].symbol()).collect();
        assert_eq!(row, "⠙ transc");
    }
}
