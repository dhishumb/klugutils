//! 3.44.0: what the preview pane shows for a Google search's text results
//! (`text.rs`): "i dont expect it to have full graphical views. just
//! information is the point right. having it showin in presentable view
//! just is leaps and bounds ahead of just showing one part of it", and
//! "when rendering results maybe use the same background as git repo word
//! search. it gives more room to present results than standard browser
//! link in pluck" (the user). The level lists the answer blocks, the AI
//! Overview and the results; the pane beside it (Repos' `/word` layout,
//! `app/preview.rs`) shows the highlighted one whole, as lines of text in
//! the pane's monospace font:
//!
//! ```text
//! Standings                     table · 20 rows
//! Rank  Club          MP   W  D  L  GF  GA  GD  Pts  Last 5
//! ────  ────────────  ──  ──  ─  ─  ──  ──  ──  ───  ──────────────
//!    1  Arsenal       13   9  3  1  20  10  10   30  Win · Win · D…
//! ```
//!
//! A table's columns are as wide as their widest cell by display width
//! (`unicode-width`: a CJK character takes two), numbers right-aligned;
//! when they do not fit the pane the widest give way first, down to
//! `MIN_COL`, a cut cell ending in `…`; a row with fewer cells than the
//! header leaves the rest empty, one with more shows them under no
//! header. Prose wraps at spaces to the pane, a list's items and a fact's
//! value hang under their first line. Built from what the search holds,
//! once per row and width, never per frame.

#[cfg(test)]
use crate::sources::kludge::code::Preview;
use crate::sources::{Span, Tone};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// A column is never cut narrower than this (or its widest cell, if
/// narrower).
const MIN_COL: usize = 4;
/// A column is never wider than this, however long a cell.
const MAX_COL: usize = 40;
/// Between two columns.
const GAP: usize = 2;
/// A fact's label column at most.
const LABEL_MAX: usize = 24;

/// Display width.
pub fn width(s: &str) -> usize {
    UnicodeWidthStr::width(s)
}

/// `s` in at most `w` columns, its end cut to `…`.
pub fn cut(s: &str, w: usize) -> String {
    if width(s) <= w {
        return s.to_string();
    }
    if w == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        let cw = c.width().unwrap_or(0);
        if used + cw > w - 1 {
            break;
        }
        out.push(c);
        used += cw;
    }
    out.push('…');
    out
}

/// `s` and spaces to `w` columns (left), or spaces first (right).
fn pad(s: &str, w: usize, right: bool) -> String {
    let fill = " ".repeat(w.saturating_sub(width(s)));
    if right {
        format!("{fill}{s}")
    } else {
        format!("{s}{fill}")
    }
}

/// `text` in lines of at most `w` columns, broken at spaces (a longer word
/// is cut into pieces), its own line breaks kept.
pub fn wrap(text: &str, w: usize) -> Vec<String> {
    let w = w.max(8);
    let mut out = Vec::new();
    for para in text.lines() {
        let mut line = String::new();
        for word in para.split_whitespace() {
            let mut word = word.to_string();
            while width(&word) > w {
                if !line.is_empty() {
                    out.push(std::mem::take(&mut line));
                }
                let mut head = String::new();
                let mut used = 0;
                let mut rest = String::new();
                for c in word.chars() {
                    let cw = c.width().unwrap_or(0);
                    if rest.is_empty() && used + cw <= w {
                        head.push(c);
                        used += cw;
                    } else {
                        rest.push(c);
                    }
                }
                if head.is_empty() {
                    // One character wider than the line: on its own.
                    let mut cs = rest.chars();
                    head.extend(cs.next());
                    rest = cs.collect();
                }
                out.push(head);
                word = rest;
            }
            if word.is_empty() {
                continue;
            }
            if !line.is_empty() && width(&line) + 1 + width(&word) > w {
                out.push(std::mem::take(&mut line));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(&word);
        }
        if !line.is_empty() {
            out.push(line);
        }
    }
    out
}

/// `text` wrapped to `w`, each line its own row; a line that starts a list
/// item (`• `, `- `, `1. `) hangs its continuation under its words.
pub fn prose(text: &str, w: usize) -> Vec<Vec<Span>> {
    let mut out = Vec::new();
    for para in text.lines() {
        let hang = bullet(para);
        let first = wrap(para, w);
        let mut it = first.into_iter();
        let Some(head) = it.next() else {
            continue;
        };
        out.push(vec![Span::plain(head)]);
        if hang == 0 {
            out.extend(it.map(|l| vec![Span::plain(l)]));
            continue;
        }
        // The rest again, narrower, under the item's words.
        let rest: Vec<String> = it.collect();
        for l in wrap(&rest.join(" "), w.saturating_sub(hang)) {
            out.push(vec![Span::plain(format!("{}{l}", " ".repeat(hang)))]);
        }
    }
    out
}

/// How wide a list item's mark is (`• `, `- `, `12. `), 0 for none.
fn bullet(line: &str) -> usize {
    for mark in ["• ", "- ", "* "] {
        if line.starts_with(mark) {
            return width(mark);
        }
    }
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if digits > 0 && digits < 4 && line[digits..].starts_with(". ") {
        return digits + 2;
    }
    0
}

/// A list: each item a `• ` line, its continuation under its words.
pub fn list(items: &[String], w: usize) -> Vec<Vec<Span>> {
    let mut out = Vec::new();
    for item in items {
        let lines = wrap(item, w.saturating_sub(2));
        for (i, l) in lines.into_iter().enumerate() {
            let mark = if i == 0 { "• " } else { "  " };
            out.push(vec![Span::dim(mark), Span::plain(l)]);
        }
    }
    out
}

/// Facts: `label  value`, the labels in a column (the accent), a long
/// value wrapped under itself.
pub fn facts(facts: &[(String, String)], w: usize) -> Vec<Vec<Span>> {
    let lw = facts
        .iter()
        .map(|(l, _)| width(l) + 1)
        .max()
        .unwrap_or(0)
        .min(LABEL_MAX + 1);
    // A narrow pane: the value under its label.
    let under = w < lw + GAP + 16;
    let mut out = Vec::new();
    for (label, value) in facts {
        let label = format!("{}:", cut(label, LABEL_MAX));
        if under {
            out.push(vec![Span::toned(label, Tone::Key)]);
            out.extend(
                wrap(value, w.saturating_sub(2))
                    .into_iter()
                    .map(|l| vec![Span::plain(format!("  {l}"))]),
            );
            continue;
        }
        let vw = w.saturating_sub(lw + GAP);
        for (i, l) in wrap(value, vw).into_iter().enumerate() {
            let head = if i == 0 {
                pad(&label, lw + GAP, false)
            } else {
                " ".repeat(lw + GAP)
            };
            out.push(vec![Span::toned(head, Tone::Key), Span::plain(l)]);
        }
    }
    out
}

/// Whether `s` reads as a number (`12`, `-3`, `1,083`, `92.32`, `45%`).
fn numeric(s: &str) -> bool {
    let t = s.trim().trim_end_matches('%');
    let t = t.strip_prefix(['-', '+', '−']).unwrap_or(t);
    !t.is_empty()
        && t.chars().next().is_some_and(|c| c.is_ascii_digit())
        && t.chars()
            .all(|c| c.is_ascii_digit() || c == ',' || c == '.')
}

/// The columns' widths for `natural` widths in `room` columns: the widest
/// give way first, none under `MIN_COL` (or its natural width).
pub fn fit_columns(natural: &[usize], room: usize) -> Vec<usize> {
    let mut w: Vec<usize> = natural.iter().map(|&n| n.min(MAX_COL)).collect();
    let total = |w: &[usize]| w.iter().sum::<usize>() + GAP * w.len().saturating_sub(1);
    while total(&w) > room {
        let Some((i, _)) = w
            .iter()
            .enumerate()
            .filter(|(i, x)| **x > MIN_COL.min(natural[*i]))
            .max_by_key(|(_, x)| **x)
        else {
            break;
        };
        w[i] -= 1;
    }
    w
}

/// A table in `room` columns: the header (the accent) over a rule, then
/// the rows; ragged rows never panic.
pub fn table(columns: &[String], rows: &[Vec<String>], room: usize) -> Vec<Vec<Span>> {
    let n = rows
        .iter()
        .map(Vec::len)
        .chain(std::iter::once(columns.len()))
        .max()
        .unwrap_or(0);
    if n == 0 {
        return Vec::new();
    }
    let cell = |r: &[String], i: usize| r.get(i).map_or(String::new(), |s| s.trim().to_string());
    let natural: Vec<usize> = (0..n)
        .map(|i| {
            rows.iter()
                .map(|r| width(&cell(r, i)))
                .chain(std::iter::once(width(&cell(columns, i))))
                .max()
                .unwrap_or(0)
                .max(1)
        })
        .collect();
    // A column of numbers is right-aligned.
    let right: Vec<bool> = (0..n)
        .map(|i| {
            let vals: Vec<String> = rows
                .iter()
                .map(|r| cell(r, i))
                .filter(|c| !c.is_empty())
                .collect();
            !vals.is_empty() && vals.iter().all(|v| numeric(v))
        })
        .collect();
    let w = fit_columns(&natural, room);
    let line = |r: &[String]| -> String {
        let mut s = String::new();
        for i in 0..n {
            if i > 0 {
                s.push_str(&" ".repeat(GAP));
            }
            s.push_str(&pad(&cut(&cell(r, i), w[i]), w[i], right[i]));
        }
        s.trim_end().to_string()
    };
    let mut out = Vec::new();
    if columns.iter().any(|c| !c.trim().is_empty()) {
        out.push(vec![Span::toned(line(columns), Tone::Key)]);
        let rule: Vec<String> = w.iter().map(|&x| "─".repeat(x)).collect();
        out.push(vec![Span::dim(rule.join(&" ".repeat(GAP)))]);
    }
    for r in rows {
        out.push(vec![Span::plain(line(r))]);
    }
    out
}

/// What the pane shows, as plain text: the header line, then at most
/// `rows` lines and `… N more lines` as the pane draws it (tests, and the
/// renders shown to the user).
#[cfg(test)]
pub fn plain(p: &Preview, rows: usize) -> String {
    let mut out = String::new();
    out.push_str(&p.symbol);
    if !p.kind.is_empty() {
        out.push_str(&format!("  {}", p.kind));
    }
    out.push('\n');
    let (n, more) = p.fit(rows);
    for l in p.lines.iter().take(n) {
        let s: String = l.iter().map(|s| s.text.as_str()).collect();
        out.push_str(s.trim_end());
        out.push('\n');
    }
    if more > 0 {
        out.push_str(&format!(
            "… {more} more {}\n",
            if more == 1 { "line" } else { "lines" }
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(lines: &[Vec<Span>]) -> Vec<String> {
        lines
            .iter()
            .map(|l| l.iter().map(|s| s.text.as_str()).collect::<String>())
            .collect()
    }

    #[test]
    fn a_table_aligns_by_display_width_and_right_aligns_numbers() {
        let cols = vec!["Club".to_string(), "Pts".into()];
        let rows = vec![
            vec!["Arsenal".to_string(), "30".into()],
            vec!["東京".to_string(), "7".into()],
        ];
        let t = text(&table(&cols, &rows, 80));
        assert_eq!(t[0], "Club     Pts");
        assert_eq!(t[1], "───────  ───");
        assert_eq!(t[2], "Arsenal   30");
        assert_eq!(t[3], "東京       7", "two columns per CJK character");
        for l in &t {
            assert_eq!(width(l.trim_end()), width(&t[0]).max(width(l.trim_end())));
        }
    }

    #[test]
    fn a_ragged_or_empty_table_never_panics() {
        let rows = vec![
            vec!["a".to_string()],
            vec![],
            vec!["b".to_string(), "c".into(), "d".into()],
        ];
        let t = text(&table(&["x".to_string()], &rows, 20));
        assert_eq!(t[0], "x");
        assert_eq!(t[2], "a");
        assert_eq!(t[3], "");
        assert_eq!(t[4], "b  c  d");
        assert!(table(&[], &[], 20).is_empty());
        assert!(table(&[], &[vec![]], 20).is_empty());
        assert_eq!(
            text(&table(&[], &[vec!["a".into()]], 0)),
            ["a"],
            "no room: as it is"
        );
    }

    #[test]
    fn a_wide_table_gives_way_from_its_widest_column() {
        let rows = vec![vec![
            "1".to_string(),
            "A very long club name indeed".into(),
            "Win · Win · Draw · Draw · Draw".into(),
        ]];
        let t = text(&table(&[], &rows, 40));
        assert!(width(&t[0]) <= 40, "{:?}", t[0]);
        assert!(t[0].starts_with("1  A very long"), "{:?}", t[0]);
        assert!(t[0].contains('…'));
        assert_eq!(fit_columns(&[3, 50, 50], 20), vec![3, 7, 6]);
        assert_eq!(
            fit_columns(&[10, 10, 10], 5),
            vec![4, 4, 4],
            "never under the minimum"
        );
    }

    #[test]
    fn prose_wraps_and_list_items_hang() {
        let p = text(&prose(
            "• one two three four five six\nplain words here",
            14,
        ));
        assert_eq!(
            p,
            [
                "• one two",
                "  three four",
                "  five six",
                "plain words",
                "here"
            ]
        );
        let l = text(&list(&["alpha beta gamma delta".to_string()], 12));
        assert_eq!(l, ["• alpha beta", "  gamma", "  delta"]);
        let f = text(&facts(
            &[("Height".to_string(), "984′, 1,083′ to tip".to_string())],
            60,
        ));
        assert_eq!(f, ["Height:  984′, 1,083′ to tip"]);
        let narrow = text(&facts(&[("Height".to_string(), "984′".to_string())], 12));
        assert_eq!(narrow, ["Height:", "  984′"]);
        assert_eq!(cut("abcdef", 4), "abc…");
        assert_eq!(cut("東京都", 4), "東…");
        assert_eq!(wrap(&"x".repeat(20), 8), ["xxxxxxxx", "xxxxxxxx", "xxxx"]);
    }
}
