//! The which-key sheet as text: the pure half of every backend's overlay.
//! `compose` lays an `OverlayContent` out as styled monospaced runs and
//! says where each row landed, so a backend only draws runs and maps a
//! click back through `Layout::row_at`.

use crate::platform::OverlayContent;

const ARROW: &str = " → ";
const LIST_SEP: &str = "  ";
const GAP: usize = 3;
const DESC_MAX: usize = 28;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Style {
    Title,
    Dim,
    Key,
    Desc,
    Prefix,
}

/// (r, g, b) per style, in `Style` order.
pub const COLORS: [(f64, f64, f64); 5] = [
    (0.45, 0.72, 1.0),
    (0.55, 0.55, 0.60),
    (0.45, 0.72, 1.0),
    (0.90, 0.90, 0.92),
    (0.86, 0.52, 0.96),
];

/// Columns of item indices, filled top to bottom then left to right, in at
/// most `max_cols` columns of at most `max_rows` rows; overflow is dropped.
pub fn pack(n: usize, max_cols: usize, max_rows: usize) -> Vec<Vec<usize>> {
    if n == 0 {
        return Vec::new();
    }
    let cols = max_cols.max(1);
    let rows = n.div_ceil(cols).clamp(1, max_rows.max(1));
    let idx: Vec<usize> = (0..n.min(rows * cols)).collect();
    idx.chunks(rows).map(<[usize]>::to_vec).collect()
}

pub(crate) fn width(s: &str) -> usize {
    s.chars().count()
}

pub(crate) fn truncate(s: &str, max: usize) -> String {
    if width(s) <= max {
        return s.to_owned();
    }
    let mut t: String = s.chars().take(max.saturating_sub(1)).collect();
    t.push('…');
    t
}

#[derive(Default)]
struct Runs(Vec<(Style, String)>);

impl Runs {
    fn push(&mut self, style: Style, s: &str) {
        match self.0.last_mut() {
            Some((st, t)) if *st == style => t.push_str(s),
            _ => self.0.push((style, s.to_owned())),
        }
    }

    /// Spaces carry no colour, so they join whatever run is open.
    fn pad(&mut self, n: usize) {
        match self.0.last_mut() {
            Some((_, t)) => t.extend(std::iter::repeat_n(' ', n)),
            None => self.0.push((Style::Dim, " ".repeat(n))),
        }
    }
}

/// Where `compose` put the rows: body line `r + 1` holds `cols[c][r]` in
/// column `c`, which starts at character `c * (cell + GAP)`.
#[derive(Default, Debug, PartialEq)]
pub struct Layout {
    cols: Vec<Vec<usize>>,
    cell: usize,
}

impl Layout {
    /// The row index under character `col_char` of text line `line` (0 is the
    /// header); `None` on the header, a column gap or past the rows.
    pub fn row_at(&self, line: usize, col_char: usize) -> Option<usize> {
        let r = line.checked_sub(1)?;
        let stride = self.cell + GAP;
        if col_char % stride >= self.cell {
            return None;
        }
        self.cols.get(col_char / stride)?.get(r).copied()
    }

    pub fn lines(&self) -> usize {
        1 + self.cols.first().map_or(0, Vec::len)
    }
}

/// The sheet as styled text, `cols_chars` wide at most, body at most
/// `max_rows` lines, and where its rows landed.
pub fn compose(
    c: &OverlayContent,
    cols_chars: usize,
    max_rows: usize,
) -> (Vec<(Style, String)>, Layout) {
    let key_w = c.rows.iter().map(|r| width(&r.key)).max().unwrap_or(0);
    let desc_w = c
        .rows
        .iter()
        .map(|r| width(&r.desc))
        .max()
        .unwrap_or(0)
        .min(c.max_desc.unwrap_or(DESC_MAX));
    let sep = if c.list { LIST_SEP } else { ARROW };
    let cell = key_w + width(sep) + desc_w;
    let fit = (cols_chars + GAP) / (cell + GAP);
    let fit = match c.columns {
        Some(n) => n.min(fit).max(1),
        // A list (the key help) is read down: as few columns as hold it.
        None if c.list => fit.min(c.rows.len().div_ceil(max_rows.max(1)).max(1)),
        None => fit,
    };
    let cols = pack(c.rows.len(), fit, max_rows);
    let body_w = (cols.len() * (cell + GAP)).saturating_sub(GAP);

    let mut out = Runs::default();
    // Header: title left, exit hint right, title truncated first.
    let hint_w = width(&c.exit_hint);
    let line_w = body_w
        .max(width(&c.title) + 2 + hint_w)
        .min(cols_chars.max(hint_w + 3));
    let title = truncate(&c.title, line_w.saturating_sub(hint_w + 2));
    out.push(Style::Title, &title);
    out.pad(line_w - width(&title) - hint_w);
    out.push(Style::Dim, &c.exit_hint);

    let nrows = cols.first().map_or(0, Vec::len);
    for r in 0..nrows {
        out.push(Style::Dim, "\n");
        for (ci, col) in cols.iter().enumerate() {
            let Some(&i) = col.get(r) else { break };
            let row = &c.rows[i];
            if ci > 0 {
                out.pad(GAP);
            }
            out.pad(key_w - width(&row.key));
            out.push(Style::Key, &row.key);
            out.push(Style::Dim, sep);
            let desc = truncate(&row.desc, c.max_desc.unwrap_or(DESC_MAX));
            out.push(
                if row.dim {
                    Style::Dim
                } else if row.prefix {
                    Style::Prefix
                } else {
                    Style::Desc
                },
                &desc,
            );
            if cols.get(ci + 1).is_some_and(|next| next.len() > r) {
                out.pad(desc_w - width(&desc));
            }
        }
    }
    (out.0, Layout { cols, cell })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::OverlayRow;

    #[test]
    fn pack_fills_columns_top_to_bottom() {
        assert!(pack(0, 4, 10).is_empty());
        assert_eq!(pack(5, 2, 10), vec![vec![0, 1, 2], vec![3, 4]]);
        assert_eq!(
            pack(14, 6, 10),
            vec![
                vec![0, 1, 2],
                vec![3, 4, 5],
                vec![6, 7, 8],
                vec![9, 10, 11],
                vec![12, 13]
            ]
        );
        // Row cap drops the overflow; zero fit still yields one column.
        assert_eq!(pack(7, 2, 2), vec![vec![0, 1], vec![2, 3]]);
        assert_eq!(pack(3, 0, 10), vec![vec![0, 1, 2]]);
    }

    fn row(key: &str, desc: &str, prefix: bool) -> OverlayRow {
        OverlayRow {
            dim: false,
            key: key.into(),
            desc: desc.into(),
            prefix,
            command: Vec::new(),
        }
    }

    fn plain(runs: &[(Style, String)]) -> String {
        runs.iter().map(|(_, s)| s.as_str()).collect()
    }

    #[test]
    fn compose_aligns_keys_and_descs() {
        let c = OverlayContent {
            title: "⌥".into(),
            exit_hint: "Esc  back".into(),
            rows: vec![
                row("h", "focus left", false),
                row("tab", "workspace back and forth", false),
                row("r", "+resize", true),
            ],
            columns: None,
            max_desc: None,
            list: false,
            info: None,
        };
        // Cell = 3 + 3 + 24 = 30; 63 chars fit two columns.
        let (runs, _) = compose(&c, 63, 10);
        let text = plain(&runs);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].starts_with('⌥') && lines[0].ends_with("Esc  back"));
        assert_eq!(width(lines[0]), 63);
        // "focus left" padded to 24, the 3-space gap, then "r" right-aligned to 3.
        let pad = " ".repeat(24 - 10 + 3 + 2);
        assert_eq!(lines[1], format!("  h → focus left{pad}r → +resize"));
        assert_eq!(lines[2], "tab → workspace back and forth");
        assert!(runs.contains(&(Style::Prefix, "+resize".into())));
    }

    #[test]
    fn a_dim_row_is_drawn_dim_even_as_a_prefix() {
        let mut empty = row("", "notes  (empty)", true);
        empty.dim = true;
        let c = OverlayContent {
            title: "desk".into(),
            exit_hint: String::new(),
            rows: vec![row("", "web  Google Chrome", true), empty],
            columns: Some(1),
            max_desc: Some(60),
            list: true,
            info: None,
        };
        let (runs, _) = compose(&c, 72, 10);
        // Runs of one style merge (the dim gap before the text included).
        let style_of = |text: &str| runs.iter().find(|(_, s)| s.contains(text)).map(|r| r.0);
        assert_eq!(style_of("notes  (empty)"), Some(Style::Dim));
        assert_eq!(style_of("web  Google Chrome"), Some(Style::Prefix));
    }

    #[test]
    fn a_list_has_no_arrows_and_keeps_its_rows_aligned() {
        let c = OverlayContent {
            title: "desk".into(),
            exit_hint: String::new(),
            rows: vec![
                row("▾", "▶ 1  Display", true),
                row("", "   workspace 1 *", true),
                row("a", "  ▶ Code — lib.rs", false),
            ],
            columns: Some(1),
            max_desc: Some(80),
            list: true,
            info: None,
        };
        let text = plain(&compose(&c, 120, 20).0);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[1], "▾  ▶ 1  Display");
        assert_eq!(lines[2], "      workspace 1 *");
        assert_eq!(lines[3], "a    ▶ Code — lib.rs");
        assert!(!text.contains('→'));
    }

    #[test]
    fn a_list_without_a_column_count_takes_as_few_as_hold_it() {
        let rows: Vec<OverlayRow> = (0..25).map(|i| row("", &format!("r{i}"), false)).collect();
        let c = OverlayContent {
            title: "keys".into(),
            exit_hint: String::new(),
            rows,
            columns: None,
            max_desc: Some(80),
            list: true,
            info: None,
        };
        // Room for many columns; 25 rows fit in one of 30.
        assert_eq!(compose(&c, 200, 30).1.cols.len(), 1);
        // 25 rows of at most 20: two columns, nothing dropped.
        let (_, layout) = compose(&c, 200, 20);
        assert_eq!(layout.cols.len(), 2);
        assert_eq!(layout.cols.iter().map(Vec::len).sum::<usize>(), 25);
        // A sheet (not a list) still spreads out.
        let sheet = OverlayContent { list: false, ..c };
        assert!(compose(&sheet, 200, 30).1.cols.len() > 1);
    }

    #[test]
    fn compose_truncates_long_descs() {
        let c = OverlayContent {
            title: "t".into(),
            exit_hint: String::new(),
            rows: vec![row("a", &"x".repeat(40), false)],
            columns: None,
            max_desc: None,
            list: false,
            info: None,
        };
        let text = plain(&compose(&c, 200, 10).0);
        let body = text.lines().nth(1).unwrap();
        assert_eq!(width(body), 1 + 3 + DESC_MAX);
        assert!(body.ends_with('…'));
    }

    #[test]
    fn row_at_maps_lines_and_columns_back_to_rows() {
        let rows: Vec<OverlayRow> = (0..7)
            .map(|i| row(&format!("k{i}"), &format!("row {i}"), false))
            .collect();
        let c = OverlayContent {
            title: "t".into(),
            exit_hint: String::new(),
            rows,
            columns: Some(3),
            max_desc: None,
            list: false,
            info: None,
        };
        let (runs, layout) = compose(&c, 200, 10);
        // 7 rows in 3 columns: [0,1,2] [3,4,5] [6].
        assert_eq!(layout.cols, vec![vec![0, 1, 2], vec![3, 4, 5], vec![6]]);
        let text = plain(&runs);
        // Every character of every row's key and description maps to that row.
        let mut seen = 0;
        for (line, s) in text.lines().enumerate().skip(1) {
            for (i, r) in c.rows.iter().enumerate() {
                let Some(at) = s.find(&r.desc) else { continue };
                let start = s[..at].chars().count();
                for x in start..start + width(&r.desc) {
                    assert_eq!(layout.row_at(line, x), Some(i), "{s:?} at {x}");
                }
                let key = s.find(&r.key).map(|b| s[..b].chars().count()).unwrap();
                assert_eq!(layout.row_at(line, key), Some(i));
                seen += 1;
            }
        }
        assert_eq!(seen, c.rows.len());
        // Header, the gaps between columns, below the rows and past the last column.
        assert_eq!(layout.row_at(0, 0), None);
        assert_eq!(layout.row_at(1, layout.cell), None);
        assert_eq!(layout.row_at(1, layout.cell + GAP - 1), None);
        assert_eq!(layout.row_at(1, layout.cell + GAP), Some(3));
        assert_eq!(layout.row_at(2, 2 * (layout.cell + GAP)), None);
        assert_eq!(layout.row_at(4, 0), None);
        assert_eq!(layout.row_at(1, 3 * (layout.cell + GAP)), None);
        assert_eq!(layout.lines(), 4);
    }
}
