//! The store tab: what issei keeps in its own SQLite file, read-only.
//! The tables on the left (name and row count), the selected table's
//! rows on the right, one line each; Enter on a row opens every column
//! of it. Secrets are masked by [`crate::db::browse`].

use crate::tui::keys::{Key, Table as Keys, k, quiet};
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, List, ListItem, ListState, Padding, Paragraph, Row, Table, TableState},
};

use crate::{
    db::browse,
    tui::{
        app::{KeyOutcome, View},
        event::UiSender,
        msg::Msg,
        overlay,
        text::{truncate, width},
        theme::Theme,
        widgets::plain,
        workspace::Shared,
    },
};

use super::{Nav, empty_hint, nav, step, with_notice, wrap_words};

/// Width of the tables list, like the projects sidebar.
const LIST_WIDTH: u16 = 26;
/// Rows read per table.
const LIMIT: usize = 500;
/// No column is laid out wider than this while others want room.
const MAX_COL: usize = 40;

pub struct StoreView {
    ws: Shared,
    #[allow(dead_code)]
    tx: UiSender<Msg>,
    loaded: bool,
    tables: Vec<(String, i64)>,
    table: usize,
    columns: Vec<String>,
    rows: Vec<Vec<String>>,
    row: usize,
    /// The keyboard is on the rows (else on the tables list).
    on_rows: bool,
}

impl StoreView {
    pub fn new(ws: Shared, tx: UiSender<Msg>) -> Self {
        Self {
            ws,
            tx,
            loaded: false,
            tables: Vec::new(),
            table: 0,
            columns: Vec::new(),
            rows: Vec::new(),
            row: 0,
            on_rows: false,
        }
    }

    fn ensure_loaded(&mut self) {
        if !self.loaded {
            self.reload();
        }
    }

    /// Re-read the table list and the selected table, keeping the
    /// selection by name where it still exists.
    fn reload(&mut self) {
        self.loaded = true;
        let keep = self.tables.get(self.table).map(|(n, _)| n.clone());
        let got = browse::tables(&self.ws.borrow().db);
        match got {
            Ok(t) => self.tables = t,
            Err(e) => {
                self.ws.borrow_mut().error(format!("store: {e}"));
                self.tables.clear();
            }
        }
        self.table = keep
            .and_then(|k| self.tables.iter().position(|(n, _)| *n == k))
            .unwrap_or(0);
        self.load_rows();
        if self.tables.is_empty() {
            self.on_rows = false;
        }
    }

    /// Read the selected table's columns and rows; the row cursor is
    /// clamped to what is there.
    fn load_rows(&mut self) {
        self.columns.clear();
        self.rows.clear();
        let Some((name, _)) = self.tables.get(self.table) else {
            self.row = 0;
            return;
        };
        let read = {
            let ws = self.ws.borrow();
            browse::columns(&ws.db, name).and_then(|c| Ok((c, browse::rows(&ws.db, name, LIMIT)?)))
        };
        match read {
            Ok((c, r)) => {
                self.columns = c;
                self.rows = r;
            }
            Err(e) => self.ws.borrow_mut().error(format!("store: {name}: {e}")),
        }
        self.row = self.row.min(self.rows.len().saturating_sub(1));
    }

    fn select_table(&mut self, i: usize) {
        if i != self.table {
            self.table = i;
            self.row = 0;
            self.load_rows();
        }
    }

    fn total(&self) -> i64 {
        self.tables.get(self.table).map_or(0, |(_, n)| *n)
    }

    fn render_tables(&self, f: &mut Frame, area: Rect, theme: &Theme) {
        let focused = !self.on_rows;
        let border = if focused { theme.accent } else { theme.muted };
        let block = Block::bordered()
            .title(Span::styled(
                " tables ",
                Style::default().fg(border).add_modifier(if focused {
                    Modifier::BOLD
                } else {
                    Modifier::empty()
                }),
            ))
            .border_style(Style::default().fg(border));
        let inner = block.inner(area);
        f.render_widget(block, area);
        let w = inner.width as usize;
        let items: Vec<ListItem> = self
            .tables
            .iter()
            .map(|(name, n)| {
                let count = n.to_string();
                let name_w = w.saturating_sub(count.len() + 1);
                ListItem::new(Line::from(vec![
                    Span::raw(format!("{:<name_w$}", truncate(name, name_w))),
                    Span::styled(format!(" {count}"), Style::default().fg(theme.muted)),
                ]))
            })
            .collect();
        let highlight = if focused {
            Style::default().bg(theme.selection)
        } else {
            Style::default().fg(theme.accent)
        };
        let mut st = ListState::default().with_selected(Some(self.table));
        f.render_stateful_widget(List::new(items).highlight_style(highlight), inner, &mut st);
    }

    fn render_rows(&self, f: &mut Frame, area: Rect, theme: &Theme) {
        let focused = self.on_rows;
        let border = if focused { theme.accent } else { theme.muted };
        let name = self.tables.get(self.table).map_or("", |(n, _)| n.as_str());
        let total = self.total();
        let title = if (self.rows.len() as i64) < total {
            format!(" {name} — rows 1-{} of {total} ", self.rows.len())
        } else {
            format!(" {name} — {} row(s) ", self.rows.len())
        };
        let block = Block::bordered()
            .title(Span::styled(title, Style::default().fg(border)))
            .border_style(Style::default().fg(border));
        let inner = block.inner(area);
        f.render_widget(block, area);
        if self.columns.is_empty() {
            return;
        }
        let natural: Vec<usize> = self
            .columns
            .iter()
            .enumerate()
            .map(|(i, c)| {
                self.rows
                    .iter()
                    .map(|r| width(&one_line(&r[i])))
                    .chain([width(c)])
                    .max()
                    .unwrap_or(1)
                    .max(1)
            })
            .collect();
        let gaps = self.columns.len().saturating_sub(1);
        let widths = fit_widths(&natural, (inner.width as usize).saturating_sub(gaps));
        let cut = |s: &str, i: usize| truncate(&one_line(s), widths[i]);
        let header = Row::new(
            self.columns
                .iter()
                .enumerate()
                .map(|(i, c)| cut(c, i))
                .collect::<Vec<_>>(),
        )
        .style(
            Style::default()
                .fg(theme.muted)
                .add_modifier(Modifier::BOLD),
        );
        let rows: Vec<Row> = self
            .rows
            .iter()
            .map(|r| {
                Row::new(
                    r.iter()
                        .enumerate()
                        .map(|(i, v)| cut(v, i))
                        .collect::<Vec<_>>(),
                )
            })
            .collect();
        let mut table =
            Table::new(rows, widths.iter().map(|w| Constraint::Length(*w as u16))).header(header);
        if focused {
            table = table.row_highlight_style(Style::default().bg(theme.selection));
        }
        let mut st = TableState::default().with_selected(Some(self.row));
        f.render_stateful_widget(table, inner, &mut st);
        if self.rows.is_empty() && inner.height > 2 {
            let [_, rest] =
                Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(inner);
            empty_hint(f, rest, "no rows", theme);
        }
    }

    fn open_row(&self) -> Option<Box<dyn View<Msg>>> {
        let row = self.rows.get(self.row)?;
        let name = &self.tables.get(self.table)?.0;
        Some(Box::new(RowDetail::new(
            format!("{name} row {} of {}", self.row + 1, self.rows.len()),
            self.columns
                .iter()
                .cloned()
                .zip(row.iter().cloned())
                .collect(),
        )))
    }
}

/// `s` on one line: line breaks and tabs become spaces.
fn one_line(s: &str) -> String {
    s.replace(['\r', '\n', '\t'], " ")
}

/// Column widths for `natural` widths in `avail` columns: every column
/// is capped at [`MAX_COL`] while others still want room, and when they
/// do not all fit the narrow ones keep their width and the wide ones
/// share the rest equally.
fn fit_widths(natural: &[usize], avail: usize) -> Vec<usize> {
    let want: Vec<usize> = natural.iter().map(|w| (*w).clamp(1, MAX_COL)).collect();
    let mut out = vec![0; want.len()];
    let mut order: Vec<usize> = (0..want.len()).collect();
    order.sort_by_key(|i| want[*i]);
    let mut left = avail;
    for (k, &i) in order.iter().enumerate() {
        let share = left / (want.len() - k);
        out[i] = want[i].min(share);
        left -= out[i];
    }
    // Room to spare: give the widest-wanting columns their full width.
    for (i, w) in natural.iter().enumerate() {
        let more = (*w).saturating_sub(out[i]).min(left);
        out[i] += more;
        left -= more;
    }
    out
}

const TABLE_ROWS: &[Key] = &[
    k("l, Right, Enter", "rows", "the table's rows"),
    k("r", "reload", "read the store again"),
];

const ROW_ROWS: &[Key] = &[
    k("Enter", "open", "the row in full, every column"),
    k("h, Left, Esc", "tables", "back to the tables"),
    k("r", "reload", "read the store again"),
];

const DETAIL_ROWS: &[Key] = &[
    k("Esc, Enter, q, h, Left", "close", "close the row"),
    quiet("j/k, Down/Up, g/G, Home/End, J/K, PgDn/PgUp", "scroll"),
];

/// The store tab, on its tables.
pub static TABLES: Keys = Keys {
    here: "store › tables",
    parts: &[TABLE_ROWS],
};

/// The store tab, on a table's rows.
pub static ROWS: Keys = Keys {
    here: "store › rows",
    parts: &[ROW_ROWS],
};

/// One row in full.
pub static ROW: Keys = Keys {
    here: "store › row",
    parts: &[DETAIL_ROWS],
};

impl View<Msg> for StoreView {
    fn title(&self) -> &str {
        "store"
    }

    fn keys(&self) -> &'static Keys {
        if self.on_rows { &ROWS } else { &TABLES }
    }

    fn render(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        self.ensure_loaded();
        let area = {
            let ws = self.ws.borrow();
            with_notice(f, area, &ws, theme)
        };
        if self.tables.is_empty() {
            empty_hint(f, area, "the store has no tables", theme);
            return;
        }
        let [side, content] = Layout::horizontal([
            Constraint::Length(LIST_WIDTH.min(area.width / 3)),
            Constraint::Min(10),
        ])
        .areas(area);
        self.render_tables(f, side, theme);
        self.render_rows(f, content, theme);
    }

    fn on_key(&mut self, key: KeyEvent) -> KeyOutcome<Msg> {
        if !plain(&key) {
            return KeyOutcome::Pass;
        }
        self.ensure_loaded();
        if let Some(nv) = nav(&key) {
            if self.on_rows {
                match nv {
                    Nav::Left => self.on_rows = false,
                    Nav::Right => {}
                    _ => self.row = step(self.row, self.rows.len(), nv).unwrap_or(self.row),
                }
                return KeyOutcome::Consumed;
            }
            return match nv {
                Nav::Left => KeyOutcome::Pass,
                Nav::Right => {
                    self.on_rows = !self.tables.is_empty();
                    KeyOutcome::Consumed
                }
                _ => {
                    if let Some(i) = step(self.table, self.tables.len(), nv) {
                        self.select_table(i);
                    }
                    KeyOutcome::Consumed
                }
            };
        }
        match key.code {
            KeyCode::Char('r') => self.reload(),
            KeyCode::Enter if self.on_rows => {
                if let Some(v) = self.open_row() {
                    return KeyOutcome::Overlay(v);
                }
            }
            KeyCode::Enter => self.on_rows = !self.tables.is_empty(),
            KeyCode::Esc if self.on_rows => self.on_rows = false,
            _ => return KeyOutcome::Pass,
        }
        KeyOutcome::Consumed
    }

    fn on_msg(&mut self, msg: &Msg) -> bool {
        if matches!(msg, Msg::Reload) {
            self.loaded = false;
            return true;
        }
        false
    }
}

/// One row, every column on its own line, in a centred popup. Read
/// only: `j`/`k` scroll, Esc / `q` / Enter / `h` close.
pub struct RowDetail {
    title: String,
    fields: Vec<(String, String)>,
    scroll: usize,
    /// Lines the last render produced and how many fit, for clamping.
    lines: usize,
    shown: usize,
}

impl RowDetail {
    pub fn new(title: String, fields: Vec<(String, String)>) -> Self {
        Self {
            title,
            fields,
            scroll: 0,
            lines: 0,
            shown: 0,
        }
    }

    /// The popup's lines at `w` columns: `column: value`, the names
    /// padded to one width, a long or multi-line value wrapped under
    /// its own indent.
    fn lines(&self, w: usize, theme: &Theme) -> Vec<Line<'static>> {
        let name_w = self.fields.iter().map(|(c, _)| width(c)).max().unwrap_or(0);
        let value_w = w.saturating_sub(name_w + 2).max(8);
        let mut out = Vec::new();
        for (c, v) in &self.fields {
            for (k, part) in wrap_words(v, value_w).into_iter().enumerate() {
                let label = if k == 0 {
                    format!("{c:>name_w$}: ")
                } else {
                    " ".repeat(name_w + 2)
                };
                out.push(Line::from(vec![
                    Span::styled(label, Style::default().fg(theme.muted)),
                    Span::raw(part),
                ]));
            }
        }
        out
    }
}

impl View<Msg> for RowDetail {
    fn title(&self) -> &str {
        &self.title
    }

    fn keys(&self) -> &'static Keys {
        &ROW
    }

    fn render(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let w = (area.width as usize * 4 / 5)
            .max(40)
            .min(area.width as usize);
        // Borders (2) + padding (2).
        let text_w = w.saturating_sub(4);
        let lines = self.lines(text_w, theme);
        let h = (lines.len() + 2).min(area.height.saturating_sub(2) as usize);
        let r = overlay::centered(area, w as u16, h as u16);
        overlay::clear(f, r, theme);
        let block = Block::bordered()
            .title(format!(" {} ", self.title))
            .border_style(Style::default().fg(theme.accent))
            .padding(Padding::horizontal(1));
        let inner = block.inner(r);
        f.render_widget(block, r);
        self.lines = lines.len();
        self.shown = inner.height as usize;
        self.scroll = self.scroll.min(self.lines.saturating_sub(self.shown));
        f.render_widget(
            Paragraph::new(lines).scroll((self.scroll.min(u16::MAX as usize) as u16, 0)),
            inner,
        );
    }

    fn on_key(&mut self, key: KeyEvent) -> KeyOutcome<Msg> {
        if !plain(&key) {
            return KeyOutcome::Consumed;
        }
        if matches!(key.code, KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q')) {
            return KeyOutcome::Close;
        }
        let last = self.lines.saturating_sub(self.shown);
        match nav(&key) {
            Some(Nav::Left) => return KeyOutcome::Close,
            Some(nv) => {
                if let Some(s) = step(self.scroll, last + 1, nv) {
                    self.scroll = s;
                }
            }
            None => {}
        }
        KeyOutcome::Consumed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widths_fit_and_keep_narrow_columns_whole() {
        // Everything fits: natural widths, a long one capped then given
        // the spare room.
        assert_eq!(fit_widths(&[3, 5, 60], 100), vec![3, 5, 60]);
        // Too wide: narrow ones keep their width, wide ones share.
        let w = fit_widths(&[2, 4, 50, 50], 40);
        assert_eq!(&w[..2], &[2, 4]);
        assert_eq!(w.iter().sum::<usize>(), 40);
        assert_eq!(w[2], 17);
        // No room at all.
        assert_eq!(fit_widths(&[5, 5], 0), vec![0, 0]);
    }
}
