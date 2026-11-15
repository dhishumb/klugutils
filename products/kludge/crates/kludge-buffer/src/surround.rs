//! vim-surround over edtui's text: `ys{motion}{char}`, `yss{char}`,
//! `cs{old}{new}`, `ds{char}`, visual `S{char}`.
//!
//! Delimiters follow vim-surround: an opening bracket pads with a space
//! (`ysiw(` -> `( word )`), a closing one is tight (`ysiw)` -> `(word)`);
//! `b B r a` alias `) } ] >`; quotes and any other character wrap as
//! themselves; `t` / `<` take a tag typed after them (`<div class="x">`).
//! The key grammar lives in `vim.rs`; these functions edit `Lines` and
//! the caller wraps them in one undo snapshot.

use edtui::actions::kludge::Span;
use edtui::{Index2, Lines, RowIndex};

/// What to wrap with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wrap {
    /// A delimiter character as typed (`(`, `)`, `"`, `b`, ...).
    Char(char),
    /// A tag, as typed between `<` and `>` (`div class="x"`).
    Tag(String),
}

/// The `(open, close)` strings for `w`.
#[must_use]
pub fn delimiters(w: &Wrap) -> (String, String) {
    match w {
        Wrap::Tag(t) => {
            let name: String = t.split_whitespace().next().unwrap_or("").to_string();
            (format!("<{t}>"), format!("</{name}>"))
        }
        Wrap::Char(c) => match c {
            '(' => ("( ".into(), " )".into()),
            '[' => ("[ ".into(), " ]".into()),
            '{' => ("{ ".into(), " }".into()),
            ')' | 'b' => ("(".into(), ")".into()),
            ']' | 'r' => ("[".into(), "]".into()),
            '}' | 'B' => ("{".into(), "}".into()),
            '>' | 'a' => ("<".into(), ">".into()),
            c => (c.to_string(), c.to_string()),
        },
    }
}

/// The bracket pair a target character names for `ds` / `cs`, if any.
#[must_use]
pub fn bracket_pair(c: char) -> Option<(char, char)> {
    match c {
        '(' | ')' | 'b' => Some(('(', ')')),
        '[' | ']' | 'r' => Some(('[', ']')),
        '{' | '}' | 'B' => Some(('{', '}')),
        '<' | '>' | 'a' => Some(('<', '>')),
        _ => None,
    }
}

/// Whether `c` names the opening form of a pair (which trims / pads the
/// inner whitespace).
#[must_use]
pub fn is_opening(c: char) -> bool {
    matches!(c, '(' | '[' | '{' | '<')
}

fn row(lines: &Lines, r: usize) -> Vec<char> {
    lines.get(RowIndex::new(r)).cloned().unwrap_or_default()
}

fn set_row(lines: &mut Lines, r: usize, v: Vec<char>) {
    if let Some(x) = lines.get_mut(RowIndex::new(r)) {
        *x = v;
    }
}

/// Insert `s` at `p` (single-row text only).
fn insert_at(lines: &mut Lines, p: Index2, s: &str) {
    let mut v = row(lines, p.row);
    let at = p.col.min(v.len());
    let tail = v.split_off(at);
    v.extend(s.chars());
    v.extend(tail);
    set_row(lines, p.row, v);
}

/// Wrap a charwise `span` (inclusive end) with `w`. A linewise span wraps
/// the text from the first row's first non-blank to the last row's end.
/// Returns where the cursor goes (on the opener).
pub fn add(lines: &mut Lines, span: &Span, w: &Wrap) -> Index2 {
    let (open, close) = delimiters(w);
    let (start, end_after) = if span.linewise {
        let r0 = span.start.row;
        let first = row(lines, r0)
            .iter()
            .take_while(|c| c.is_whitespace())
            .count();
        let r1 = span.end.row;
        (
            Index2::new(r0, first),
            Index2::new(r1, row(lines, r1).len()),
        )
    } else {
        let e = span.end;
        let len = row(lines, e.row).len();
        (span.start, Index2::new(e.row, (e.col + 1).min(len)))
    };
    // Close first, so the open's insertion doesn't shift it.
    insert_at(lines, end_after, &close);
    insert_at(lines, start, &open);
    start
}

/// The positions of the opener and closer a `ds` / `cs` target names
/// around `cur`: brackets via `pair_span` (an `a(`-style span: opener at
/// `start`, closer at `end`), quotes on the cursor's row.
#[must_use]
pub fn quote_positions(lines: &Lines, cur: Index2, q: char) -> Option<(Index2, Index2)> {
    let chars = row(lines, cur.row);
    let quotes: Vec<usize> = chars
        .iter()
        .enumerate()
        .filter(|(i, c)| **c == q && (*i == 0 || chars[i - 1] != '\\'))
        .map(|(i, _)| i)
        .collect();
    let col = cur.col;
    let (a, b) = if let Some(k) = quotes.iter().position(|&i| i == col) {
        if k % 2 == 0 {
            (quotes[k], *quotes.get(k + 1)?)
        } else {
            (quotes[k - 1], quotes[k])
        }
    } else {
        let before = quotes.iter().rev().find(|&&i| i < col).copied()?;
        let after = quotes.iter().find(|&&i| i > col).copied()?;
        (before, after)
    };
    Some((Index2::new(cur.row, a), Index2::new(cur.row, b)))
}

/// Remove the delimiters at `open` (`open_len` chars) and `close`
/// (`close_len` chars); `trim` also drops blanks just inside them.
/// Positions are on the original text; `close` must come after `open`.
pub fn delete_pair(
    lines: &mut Lines,
    open: Index2,
    open_len: usize,
    close: Index2,
    close_len: usize,
    trim: bool,
) {
    // Closer first.
    let mut v = row(lines, close.row);
    let mut cs = close.col.min(v.len());
    let ce = (cs + close_len).min(v.len());
    if trim {
        while cs > 0 && v[cs - 1] == ' ' && !(close.row == open.row && cs - 1 < open.col + open_len)
        {
            cs -= 1;
        }
    }
    v.drain(cs..ce);
    set_row(lines, close.row, v);
    let mut v = row(lines, open.row);
    let os = open.col.min(v.len());
    let mut oe = (os + open_len).min(v.len());
    if trim {
        while oe < v.len() && v[oe] == ' ' {
            oe += 1;
        }
    }
    v.drain(os..oe);
    set_row(lines, open.row, v);
}

/// Replace the delimiters at `open` / `close` (lengths as in
/// [`delete_pair`]) with `w`'s. `trim` drops the old inner padding first
/// (`cs(]` on `( a )`).
pub fn replace_pair(
    lines: &mut Lines,
    open: Index2,
    open_len: usize,
    close: Index2,
    close_len: usize,
    trim: bool,
    w: &Wrap,
) {
    let (o, c) = delimiters(w);
    let mut v = row(lines, close.row);
    let mut cs = close.col.min(v.len());
    let ce = (cs + close_len).min(v.len());
    if trim {
        while cs > 0 && v[cs - 1] == ' ' && !(close.row == open.row && cs - 1 < open.col + open_len)
        {
            cs -= 1;
        }
    }
    v.splice(cs..ce, c.chars());
    set_row(lines, close.row, v);
    let mut v = row(lines, open.row);
    let os = open.col.min(v.len());
    let mut oe = (os + open_len).min(v.len());
    if trim {
        while oe < v.len() && v[oe] == ' ' {
            oe += 1;
        }
    }
    v.splice(os..oe, o.chars());
    set_row(lines, open.row, v);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(l: &Lines) -> String {
        String::from(l.clone())
    }

    fn span(r0: usize, c0: usize, r1: usize, c1: usize) -> Span {
        Span {
            start: Index2::new(r0, c0),
            end: Index2::new(r1, c1),
            linewise: false,
            empty: false,
        }
    }

    #[test]
    fn add_pads_openers_and_tags() {
        let mut l = Lines::from("say hi now");
        add(&mut l, &span(0, 4, 0, 5), &Wrap::Char(')'));
        assert_eq!(text(&l), "say (hi) now");
        let mut l = Lines::from("say hi now");
        add(&mut l, &span(0, 4, 0, 5), &Wrap::Char('('));
        assert_eq!(text(&l), "say ( hi ) now");
        let mut l = Lines::from("hi");
        add(
            &mut l,
            &span(0, 0, 0, 1),
            &Wrap::Tag("p class=\"x\"".into()),
        );
        assert_eq!(text(&l), "<p class=\"x\">hi</p>");
    }

    #[test]
    fn delete_and_replace() {
        let mut l = Lines::from("f( a )");
        delete_pair(&mut l, Index2::new(0, 1), 1, Index2::new(0, 5), 1, true);
        assert_eq!(text(&l), "fa");
        let mut l = Lines::from("x \"a\" y");
        replace_pair(
            &mut l,
            Index2::new(0, 2),
            1,
            Index2::new(0, 4),
            1,
            false,
            &Wrap::Char('\''),
        );
        assert_eq!(text(&l), "x 'a' y");
        assert_eq!(
            quote_positions(&Lines::from("a \"bc\" d"), Index2::new(0, 4), '"'),
            Some((Index2::new(0, 2), Index2::new(0, 5)))
        );
    }
}
