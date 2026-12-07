//! The `?` help: the key table laid out by `klug_help`, over the screen it
//! was opened on, narrowed by what you type.

use klug_help::{Help, Line as HelpLine};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
};

/// The open help: the filter typed so far and how far it is scrolled.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HelpView {
    pub query: String,
    pub scroll: usize,
}

impl HelpView {
    /// A printable key: more filter.
    pub fn push(&mut self, c: char) {
        self.query.push(c);
        self.scroll = 0;
    }

    pub fn pop(&mut self) {
        self.query.pop();
        self.scroll = 0;
    }

    /// Esc: clear the filter, or (when there is none) close; true to close.
    pub fn escape(&mut self) -> bool {
        if self.query.is_empty() {
            return true;
        }
        self.query.clear();
        self.scroll = 0;
        false
    }

    pub fn down(&mut self, n: usize) {
        self.scroll = self.scroll.saturating_add(n);
    }

    pub fn up(&mut self, n: usize) {
        self.scroll = self.scroll.saturating_sub(n);
    }
}

/// `help` as styled lines at most `width` wide.
fn body(help: &Help, width: usize) -> Vec<Line<'static>> {
    let text = help.render(width);
    text.lines()
        .zip(help.lines())
        .map(|(t, l)| {
            let style = match l {
                HelpLine::Heading(_) => Style::default()
                    .fg(Color::Magenta)
                    .add_modifier(Modifier::BOLD),
                HelpLine::Group(_) => Style::default().fg(Color::Cyan),
                HelpLine::Key { .. } => Style::default(),
            };
            Line::from(Span::styled(t.to_string(), style))
        })
        .collect()
}

pub fn render(f: &mut Frame, area: Rect, help: &Help, view: &mut HelpView) {
    let popup = inset(area);
    f.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .title(" help ")
        .title_bottom(Line::from(" type to filter  ↑/↓ scroll  Esc clear / close ").right_aligned())
        .border_style(Style::default().fg(Color::Magenta));
    let inner = block.inner(popup);
    f.render_widget(block, popup);

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(2), Constraint::Min(1)])
        .split(inner);

    let filter = Line::from(vec![
        Span::styled("filter: ", Style::default().fg(Color::DarkGray)),
        Span::raw(view.query.clone()),
        Span::styled("_", Style::default().fg(Color::Magenta)),
    ]);
    f.render_widget(Paragraph::new(filter), rows[0]);

    let shown = help.filter(&view.query);
    let lines = if shown.is_empty() {
        vec![Line::from(Span::styled(
            "nothing matches",
            Style::default().fg(Color::DarkGray),
        ))]
    } else {
        body(&shown, rows[1].width as usize)
    };
    let max = lines.len().saturating_sub(rows[1].height as usize);
    view.scroll = view.scroll.min(max);
    let p = Paragraph::new(lines).scroll((view.scroll.min(u16::MAX as usize) as u16, 0));
    f.render_widget(p, rows[1]);
}

/// The help's box: most of the screen, a margin all round.
fn inset(area: Rect) -> Rect {
    let mx = (area.width / 10).min(6);
    let my = (area.height / 12).min(2);
    Rect {
        x: area.x + mx,
        y: area.y + my,
        width: area.width.saturating_sub(2 * mx),
        height: area.height.saturating_sub(2 * my),
    }
}
