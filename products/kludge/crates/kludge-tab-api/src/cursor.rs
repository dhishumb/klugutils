//! The real terminal cursor.
//!
//! Every text input places the terminal's own (blinking) cursor with
//! [`place_cursor`] instead of painting a reversed cell. ratatui keeps
//! the *last* `Frame::set_cursor_position` of a draw and hides the
//! cursor when nothing set one, so the rules are:
//!
//! - an input calls [`place_cursor`] only while it is the thing
//!   receiving keys;
//! - the shell renders the tab body (and anything else that does not
//!   have the keys right now) inside [`without_cursor`], so a tab never
//!   has to know that chat or an overlay took focus;
//! - overlays render last, so an open overlay's input wins.
//!
//! The suppression is a thread-local: a session renders on one thread,
//! and nested hosts (the Notes tab drawing the DB view) inherit it.

use std::cell::Cell;

use ratatui::{Frame, layout::Rect};

thread_local! {
    static SUPPRESSED: Cell<bool> = const { Cell::new(false) };
}

/// Put the terminal cursor at `(x, y)`, clamped inside `area`. Does
/// nothing for an empty `area` or inside [`without_cursor`].
pub fn place_cursor(frame: &mut Frame, area: Rect, x: u16, y: u16) {
    if area.width == 0 || area.height == 0 || SUPPRESSED.with(Cell::get) {
        return;
    }
    let x = x.clamp(area.x, area.right() - 1);
    let y = y.clamp(area.y, area.bottom() - 1);
    frame.set_cursor_position((x, y));
}

/// Put the terminal cursor `col` cells right of `area`'s top-left (a
/// one-row prompt: `col` is the width of what is drawn before it).
pub fn place_cursor_at_col(frame: &mut Frame, area: Rect, col: usize) {
    let x = area
        .x
        .saturating_add(u16::try_from(col).unwrap_or(u16::MAX));
    place_cursor(frame, area, x, area.y);
}

/// The display width of `spans`, in cells: where a cursor after them
/// goes.
pub fn spans_width(spans: &[ratatui::text::Span]) -> usize {
    spans.iter().map(ratatui::text::Span::width).sum()
}

/// The style only [`cursor_mark`] carries: a modifier both added and
/// removed, which no builder call produces.
const MARK_STYLE: ratatui::style::Style = ratatui::style::Style {
    fg: None,
    bg: None,
    underline_color: None,
    add_modifier: ratatui::style::Modifier::HIDDEN,
    sub_modifier: ratatui::style::Modifier::HIDDEN,
};

/// A zero-width span marking where the terminal cursor goes inside a
/// line that is built before it is drawn (a field edited in a list of
/// rows). Draws nothing; [`place_cursor_at_mark`] finds it.
pub fn cursor_mark() -> ratatui::text::Span<'static> {
    ratatui::text::Span::styled("", MARK_STYLE)
}

/// `(row, col)` of the first [`cursor_mark`] in `lines`: the line index
/// and the cells before the mark on it.
pub fn find_mark(lines: &[ratatui::text::Line]) -> Option<(usize, usize)> {
    lines.iter().enumerate().find_map(|(row, line)| {
        let at = line
            .spans
            .iter()
            .position(|s| s.content.is_empty() && s.style == MARK_STYLE)?;
        Some((row, spans_width(&line.spans[..at])))
    })
}

/// Place the terminal cursor on the [`cursor_mark`] in `lines`, drawn
/// from the top of `area` (`wrapped`: by a wrapping `Paragraph`; a
/// wrapped row is measured as `ceil(width / area.width)` rows). Nothing
/// without a mark.
pub fn place_cursor_at_mark(
    frame: &mut Frame,
    area: Rect,
    lines: &[ratatui::text::Line],
    wrapped: bool,
) {
    let Some((row, col)) = find_mark(lines) else {
        return;
    };
    let w = usize::from(area.width.max(1));
    let (dy, dx) = if wrapped {
        let above: usize = lines[..row]
            .iter()
            .map(|l| l.width().div_ceil(w).max(1))
            .sum();
        (above + col / w, col % w)
    } else {
        (row, col)
    };
    let x = area.x.saturating_add(u16::try_from(dx).unwrap_or(u16::MAX));
    let y = area.y.saturating_add(u16::try_from(dy).unwrap_or(u16::MAX));
    place_cursor(frame, area, x, y);
}

/// Run `f` with [`place_cursor`] turned off when `suppress` holds (the
/// shell, for whatever does not have the keys). Nests; restores on
/// unwind.
pub fn without_cursor<R>(suppress: bool, f: impl FnOnce() -> R) -> R {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            SUPPRESSED.with(|s| s.set(self.0));
        }
    }
    let prev = SUPPRESSED.with(|s| s.replace(s.get() || suppress));
    let _restore = Restore(prev);
    f()
}

/// [`place_cursor`] is off right now (inside [`without_cursor`]).
pub fn cursor_suppressed() -> bool {
    SUPPRESSED.with(Cell::get)
}

/// A [`TestBackend`](ratatui::backend::TestBackend) that also reports
/// whether the last draw showed the cursor - for tests that assert
/// where (or whether) an input put it.
pub struct CursorProbe {
    inner: ratatui::backend::TestBackend,
    visible: bool,
}

impl CursorProbe {
    /// A `w` x `h` probe; wrap it in a `Terminal`.
    pub fn new(w: u16, h: u16) -> Self {
        Self {
            inner: ratatui::backend::TestBackend::new(w, h),
            visible: false,
        }
    }

    /// Where the last draw left the cursor, `None` when it hid it.
    pub fn cursor(&mut self) -> Option<(u16, u16)> {
        use ratatui::backend::Backend;
        let p = self.inner.get_cursor_position().ok()?;
        self.visible.then_some((p.x, p.y))
    }

    /// The drawn cells.
    pub fn buffer(&self) -> &ratatui::buffer::Buffer {
        self.inner.buffer()
    }
}

impl ratatui::backend::Backend for CursorProbe {
    type Error = std::convert::Infallible;

    fn draw<'a, I>(&mut self, content: I) -> Result<(), Self::Error>
    where
        I: Iterator<Item = (u16, u16, &'a ratatui::buffer::Cell)>,
    {
        self.inner.draw(content)
    }
    fn hide_cursor(&mut self) -> Result<(), Self::Error> {
        self.visible = false;
        self.inner.hide_cursor()
    }
    fn show_cursor(&mut self) -> Result<(), Self::Error> {
        self.visible = true;
        self.inner.show_cursor()
    }
    fn get_cursor_position(&mut self) -> Result<ratatui::layout::Position, Self::Error> {
        self.inner.get_cursor_position()
    }
    fn set_cursor_position<P: Into<ratatui::layout::Position>>(
        &mut self,
        position: P,
    ) -> Result<(), Self::Error> {
        self.inner.set_cursor_position(position)
    }
    fn clear(&mut self) -> Result<(), Self::Error> {
        self.inner.clear()
    }
    fn clear_region(&mut self, t: ratatui::backend::ClearType) -> Result<(), Self::Error> {
        self.inner.clear_region(t)
    }
    fn size(&self) -> Result<ratatui::layout::Size, Self::Error> {
        self.inner.size()
    }
    fn window_size(&mut self) -> Result<ratatui::backend::WindowSize, Self::Error> {
        self.inner.window_size()
    }
    fn flush(&mut self) -> Result<(), Self::Error> {
        self.inner.flush()
    }
}

/// Draw once with `f` on a `w` x `h` [`CursorProbe`] and return where
/// the cursor ended up (`None`: hidden). A test helper.
pub fn cursor_of(w: u16, h: u16, f: impl FnOnce(&mut Frame)) -> Option<(u16, u16)> {
    let mut t = ratatui::Terminal::new(CursorProbe::new(w, h)).ok()?;
    t.draw(f).ok()?;
    t.backend_mut().cursor()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::layout::Position;

    fn cursor_after(f: impl FnOnce(&mut Frame)) -> Option<Position> {
        cursor_of(20, 5, f).map(|(x, y)| Position::new(x, y))
    }

    #[test]
    fn places_clamped_inside_the_area() {
        let area = Rect::new(2, 1, 5, 2);
        assert_eq!(
            cursor_after(|f| place_cursor(f, area, 3, 1)),
            Some(Position::new(3, 1))
        );
        assert_eq!(
            cursor_after(|f| place_cursor(f, area, 40, 9)),
            Some(Position::new(6, 2))
        );
        assert_eq!(
            cursor_after(|f| place_cursor(f, area, 0, 0)),
            Some(Position::new(2, 1))
        );
        assert_eq!(
            cursor_after(|f| place_cursor(f, Rect::default(), 1, 1)),
            None
        );
    }

    #[test]
    fn a_mark_in_built_lines_places_the_cursor() {
        use ratatui::text::{Line, Span};
        let lines = vec![
            Line::raw("header"),
            Line::from(vec![
                Span::raw("> key  "),
                Span::raw("ab"),
                cursor_mark(),
                Span::raw("c"),
            ]),
        ];
        assert_eq!(find_mark(&lines), Some((1, 9)));
        let area = Rect::new(1, 1, 18, 4);
        assert_eq!(
            cursor_after(|f| place_cursor_at_mark(f, area, &lines, false)),
            Some(Position::new(10, 2))
        );
        // Wrapped: a 30-cell first row takes two rows of 18.
        let long = vec![Line::raw("x".repeat(30)), lines[1].clone()];
        assert_eq!(
            cursor_after(|f| place_cursor_at_mark(f, area, &long, true)),
            Some(Position::new(10, 3))
        );
        assert_eq!(find_mark(&[Line::raw("")]), None);
        // The mark draws nothing.
        assert_eq!(cursor_mark().width(), 0);
    }

    #[test]
    fn without_cursor_suppresses_nests_and_restores() {
        let area = Rect::new(0, 0, 20, 5);
        assert_eq!(
            cursor_after(|f| without_cursor(true, || place_cursor(f, area, 1, 1))),
            None
        );
        without_cursor(true, || {
            without_cursor(false, || assert!(cursor_suppressed()));
            assert!(cursor_suppressed());
        });
        assert!(!cursor_suppressed());
        let _ = std::panic::catch_unwind(|| without_cursor(true, || panic!("x")));
        assert!(!cursor_suppressed());
        assert_eq!(
            cursor_after(|f| without_cursor(false, || place_cursor(f, area, 1, 1))),
            Some(Position::new(1, 1))
        );
    }
}
