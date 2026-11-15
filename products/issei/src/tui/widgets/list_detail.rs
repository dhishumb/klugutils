//! A filterable list on the left, the selected item's detail on the
//! right (sessions, takes, transcripts).

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    buffer::Buffer,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Text},
    widgets::{Block, Paragraph, StatefulWidget, Widget, Wrap},
};

use super::plain;
use crate::tui::theme::Theme;

/// Below this many columns the detail pane is dropped and the list gets
/// the whole width.
pub const COLLAPSE_BELOW: u16 = 60;

/// The widget. The host supplies plain functions for a row and for the
/// detail so the widget stays generic and allocation-light; filtering
/// matches against the row's text.
pub struct ListDetail<'a, T> {
    items: &'a [T],
    row: fn(&T) -> Line<'_>,
    detail: fn(&T) -> Text<'_>,
    theme: Theme,
    title: &'a str,
}

impl<'a, T> ListDetail<'a, T> {
    pub fn new(
        items: &'a [T],
        row: fn(&T) -> Line<'_>,
        detail: fn(&T) -> Text<'_>,
        theme: Theme,
    ) -> Self {
        Self {
            items,
            row,
            detail,
            theme,
            title: "",
        }
    }

    pub fn title(mut self, title: &'a str) -> Self {
        self.title = title;
        self
    }
}

/// Selection, scroll offset and the inline `/` filter.
#[derive(Clone, Debug, Default)]
pub struct ListDetailState {
    /// Position in `visible`.
    selected: usize,
    offset: usize,
    filter: String,
    filtering: bool,
    /// Item indices passing the filter, from the last [`Self::sync`].
    visible: Vec<usize>,
    last_height: usize,
}

fn line_text(line: &Line<'_>) -> String {
    line.spans.iter().map(|s| s.content.as_ref()).collect()
}

impl ListDetailState {
    /// The selected item's index into the host's slice.
    pub fn selected(&self) -> Option<usize> {
        self.visible.get(self.selected).copied()
    }

    /// Select by position in the (filtered) list.
    pub fn select(&mut self, pos: usize) {
        self.selected = pos;
        self.clamp();
    }

    pub fn filter(&self) -> &str {
        &self.filter
    }

    /// True while `/` is typing into the filter: the host view should
    /// return this from [`crate::tui::View::captures_input`] so the shell
    /// does not treat the letters as global keys.
    pub fn is_filtering(&self) -> bool {
        self.filtering
    }

    /// Recompute which items pass the filter. [`ListDetail`] does this
    /// on every render; call it directly to handle keys before the
    /// first frame.
    pub fn sync<T>(&mut self, items: &[T], row: fn(&T) -> Line<'_>) {
        let needle = self.filter.to_lowercase();
        self.visible = items
            .iter()
            .enumerate()
            .filter(|(_, it)| {
                needle.is_empty() || line_text(&row(it)).to_lowercase().contains(&needle)
            })
            .map(|(i, _)| i)
            .collect();
        self.clamp();
    }

    fn clamp(&mut self) {
        self.selected = self.selected.min(self.visible.len().saturating_sub(1));
    }

    /// `j/k`/arrows move, `g`/`G` jump to the ends, PageUp/PageDown move
    /// a screen, `/` starts typing a filter (Enter keeps it, Esc clears
    /// it; Esc outside typing clears a kept filter). Returns whether the
    /// key was used.
    pub fn on_key(&mut self, key: KeyEvent) -> bool {
        if self.filtering {
            match key.code {
                KeyCode::Char(c) if plain(&key) => {
                    self.filter.push(c);
                    self.selected = 0;
                }
                KeyCode::Backspace => {
                    self.filter.pop();
                    self.selected = 0;
                }
                KeyCode::Enter => self.filtering = false,
                KeyCode::Esc => {
                    self.filter.clear();
                    self.filtering = false;
                }
                _ => return false,
            }
            return true;
        }
        if !plain(&key) {
            return false;
        }
        let last = self.visible.len().saturating_sub(1);
        let page = self.last_height.max(1);
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => self.selected = (self.selected + 1).min(last),
            KeyCode::Char('k') | KeyCode::Up => self.selected = self.selected.saturating_sub(1),
            KeyCode::PageDown => self.selected = (self.selected + page).min(last),
            KeyCode::PageUp => self.selected = self.selected.saturating_sub(page),
            KeyCode::Char('g') | KeyCode::Home => self.selected = 0,
            KeyCode::Char('G') | KeyCode::End => self.selected = last,
            KeyCode::Char('/') => self.filtering = true,
            KeyCode::Esc if !self.filter.is_empty() => {
                self.filter.clear();
                self.selected = 0;
            }
            _ => return false,
        }
        true
    }
}

impl<T> StatefulWidget for ListDetail<'_, T> {
    type State = ListDetailState;

    fn render(self, area: Rect, buf: &mut Buffer, state: &mut ListDetailState) {
        state.sync(self.items, self.row);
        let t = self.theme;
        let (list_area, detail_area) = if area.width < COLLAPSE_BELOW {
            (area, None)
        } else {
            let [l, d] =
                Layout::horizontal([Constraint::Percentage(35), Constraint::Percentage(65)])
                    .areas(area);
            (l, Some(d))
        };

        let title = if state.filtering {
            format!(" {} /{}▏ ", self.title, state.filter)
        } else if !state.filter.is_empty() {
            format!(" {} /{} ", self.title, state.filter)
        } else {
            format!(" {} ", self.title)
        };
        let block = Block::bordered()
            .title(title)
            .border_style(Style::default().fg(t.muted));
        let inner = block.inner(list_area);
        block.render(list_area, buf);

        let h = inner.height as usize;
        state.last_height = h;
        if state.selected < state.offset {
            state.offset = state.selected;
        } else if h > 0 && state.selected >= state.offset + h {
            state.offset = state.selected + 1 - h;
        }
        if state.visible.is_empty() {
            buf.set_stringn(
                inner.x,
                inner.y,
                "(nothing)",
                inner.width as usize,
                Style::default().fg(t.muted),
            );
        }
        for (pos, &idx) in state.visible.iter().enumerate().skip(state.offset).take(h) {
            let y = inner.y + (pos - state.offset) as u16;
            let line = (self.row)(&self.items[idx]);
            if pos == state.selected {
                let r = Rect::new(inner.x, y, inner.width, 1);
                buf.set_style(
                    r,
                    Style::default()
                        .bg(t.selection)
                        .add_modifier(Modifier::BOLD),
                );
            }
            buf.set_line(inner.x, y, &line, inner.width);
        }

        if let Some(d) = detail_area {
            let block = Block::bordered().border_style(Style::default().fg(t.muted));
            let body = state
                .selected()
                .map(|i| (self.detail)(&self.items[i]))
                .unwrap_or_default();
            Paragraph::new(body)
                .wrap(Wrap { trim: false })
                .block(block)
                .render(d, buf);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;
    use ratatui::{Terminal, backend::TestBackend};

    struct Take {
        name: &'static str,
        notes: &'static str,
    }

    const TAKES: [Take; 3] = [
        Take {
            name: "intro",
            notes: "DETAIL-intro",
        },
        Take {
            name: "login flow",
            notes: "DETAIL-login",
        },
        Take {
            name: "outro",
            notes: "DETAIL-outro",
        },
    ];

    fn row(t: &Take) -> Line<'_> {
        Line::from(t.name)
    }

    fn detail(t: &Take) -> Text<'_> {
        Text::from(t.notes)
    }

    fn draw(w: u16, st: &mut ListDetailState) -> String {
        let mut term = Terminal::new(TestBackend::new(w, 8)).unwrap();
        term.draw(|f| {
            let ld = ListDetail::new(&TAKES, row, detail, Theme::default()).title("takes");
            f.render_stateful_widget(ld, f.area(), st);
        })
        .unwrap();
        let buf = term.backend().buffer();
        (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn key(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    #[test]
    fn detail_shown_wide_and_collapsed_below_60_cols() {
        let mut st = ListDetailState::default();
        let wide = draw(100, &mut st);
        assert!(
            wide.contains("intro") && wide.contains("DETAIL-intro"),
            "{wide}"
        );
        let narrow = draw(59, &mut st);
        assert!(narrow.contains("intro"), "{narrow}");
        assert!(!narrow.contains("DETAIL"), "{narrow}");
        let edge = draw(60, &mut st);
        assert!(edge.contains("DETAIL-intro"), "{edge}");
    }

    #[test]
    fn j_k_move_the_selection() {
        let mut st = ListDetailState::default();
        st.sync(&TAKES, row);
        assert_eq!(st.selected(), Some(0));
        assert!(st.on_key(key('j')));
        assert_eq!(st.selected(), Some(1));
        assert!(draw(100, &mut st).contains("DETAIL-login"));
        st.on_key(key('j'));
        st.on_key(key('j'));
        assert_eq!(st.selected(), Some(2), "clamped at the end");
        st.on_key(key('k'));
        assert_eq!(st.selected(), Some(1));
        st.on_key(key('g'));
        assert_eq!(st.selected(), Some(0));
        st.on_key(key('G'));
        assert_eq!(st.selected(), Some(2));
        assert!(!st.on_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::ALT)));
    }

    #[test]
    fn slash_filters_inline() {
        let mut st = ListDetailState::default();
        st.sync(&TAKES, row);
        st.on_key(key('/'));
        assert!(st.is_filtering());
        for c in "OUT".chars() {
            st.on_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::SHIFT));
        }
        let s = draw(100, &mut st);
        assert!(s.contains("DETAIL-outro") && !s.contains("login"), "{s}");
        assert_eq!(st.selected(), Some(2));
        st.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(!st.is_filtering());
        assert_eq!(st.filter(), "OUT");
        st.on_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        st.sync(&TAKES, row);
        assert_eq!(st.filter(), "");
        assert_eq!(st.selected(), Some(0));
    }
}
