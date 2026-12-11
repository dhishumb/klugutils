//! The `?` help, the drill-down every klugutils product shares
//! (`klug_help::HelpNav`, Kludge's modal the model): it opens on **Here**,
//! the keys of the screen it was opened from; the topics (Type, Shared,
//! one per screen) are listed with their counts; Right / Left / Tab switch
//! topic; typing filters across every topic, each hit naming its topic;
//! Esc clears the filter, then closes.

use crate::keys::{self, Scope};
use klug_help::{Help, HelpNav};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
};

/// The open help: the table, where it stands, and how far the rows are
/// scrolled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelpView {
    pub help: Help,
    pub nav: HelpNav,
    pub scroll: usize,
}

impl HelpView {
    /// The help opened from `here`: on its topic.
    pub fn open(here: Scope) -> Self {
        Self {
            help: keys::help(),
            nav: HelpNav::new(Some(here.title())),
            scroll: 0,
        }
    }
}

/// Below this many columns inside the box the topics are one line over
/// the rows instead of a column beside them.
const SIDE_MIN: u16 = 72;
/// Room for the longest topic name (27) and its count.
const SIDE_WIDTH: u16 = 34;
/// The widest the key column gets.
const KEY_COL_MAX: usize = 22;

fn width(s: &str) -> usize {
    s.chars().count()
}

/// `s` at most `max` columns, cut with `...`.
fn cut(s: &str, max: usize) -> String {
    if width(s) <= max {
        return s.to_string();
    }
    let mut t: String = s.chars().take(max.saturating_sub(3)).collect();
    t.push_str("...");
    t
}

pub fn render(f: &mut Frame, area: Rect, view: &mut HelpView, page: usize) {
    let popup = inset(area);
    f.render_widget(Clear, popup);
    let v = view.nav.visible(&view.help);
    let filtering = view.nav.filtering();
    let total = view.help.rows().len();
    let title = if filtering {
        format!(" keys - {} of {total} match ", v.rows.len())
    } else {
        format!(" keys - {total} in {} topics ", v.topics.len())
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .title(title)
        .border_style(Style::default().fg(Color::Magenta));
    let inner = block.inner(popup);
    f.render_widget(block, popup);

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(inner);

    let filter = Line::from(vec![
        Span::styled("filter: ", Style::default().fg(Color::DarkGray)),
        Span::raw(view.nav.filter.clone()),
        Span::styled("_", Style::default().fg(Color::Magenta)),
    ]);
    f.render_widget(Paragraph::new(filter), rows[0]);

    let dim = Style::default().fg(Color::DarkGray);
    let picked = Style::default()
        .fg(Color::Black)
        .bg(Color::Magenta)
        .add_modifier(Modifier::BOLD);
    let body = rows[1];
    let list_area = if body.width >= SIDE_MIN {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Length(SIDE_WIDTH), Constraint::Min(1)])
            .split(body);
        let name_w = SIDE_WIDTH as usize - 7;
        let side: Vec<Line> = v
            .topics
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let style = if v.topic == Some(i) {
                    picked
                } else if t.count == 0 {
                    dim
                } else {
                    Style::default()
                };
                Line::from(Span::styled(
                    format!(" {:<name_w$} {:>3} ", cut(&t.title, name_w), t.count),
                    style,
                ))
            })
            .collect();
        f.render_widget(
            Paragraph::new(side).block(Block::default().borders(Borders::RIGHT).border_style(dim)),
            cols[0],
        );
        Rect {
            x: cols[1].x + 1,
            width: cols[1].width.saturating_sub(1),
            ..cols[1]
        }
    } else {
        // Narrow: the topic on one line, Right / Left to the others.
        let split = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(1), Constraint::Min(1)])
            .split(body);
        let line = match v.topic {
            Some(i) => format!(
                "< {} ({}) >  {}/{}",
                v.topics[i].title,
                v.topics[i].count,
                i + 1,
                v.topics.len()
            ),
            None => "every topic".to_string(),
        };
        f.render_widget(
            Paragraph::new(Span::styled(cut(&line, split[0].width as usize), picked)),
            split[0],
        );
        split[1]
    };

    let w = list_area.width as usize;
    let h = (list_area.height as usize).max(1);
    let key_w = v
        .rows
        .iter()
        .map(|r| width(&r.row.keys))
        .max()
        .unwrap_or(0)
        .min(KEY_COL_MAX);
    if v.row < view.scroll {
        view.scroll = v.row;
    } else if v.row >= view.scroll + h {
        view.scroll = v.row + 1 - h;
    }
    let lines: Vec<Line> = if v.rows.is_empty() {
        vec![Line::from(Span::styled("nothing matches", dim))]
    } else {
        v.rows
            .iter()
            .enumerate()
            .skip(view.scroll)
            .take(h)
            .map(|(i, hit)| {
                let mark = if i == v.row { "> " } else { "  " };
                let keys = cut(&hit.row.keys, key_w);
                let pad = key_w - width(&keys);
                // A hit names its topic before its text, so a long text
                // cannot push it off the line.
                let topic = if filtering {
                    format!("[{}] ", hit.topic)
                } else {
                    String::new()
                };
                let text = format!("{mark}{keys}{}  {topic}{}", " ".repeat(pad), hit.row.what);
                let style = if i == v.row {
                    Style::default().fg(Color::Magenta)
                } else {
                    Style::default()
                };
                Line::from(Span::styled(cut(&text, w), style))
            })
            .collect()
    };
    f.render_widget(Paragraph::new(lines), list_area);

    let foot = keys::footer(Scope::Help, rows[2].width as usize, page, None);
    f.render_widget(Paragraph::new(foot).style(dim), rows[2]);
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
