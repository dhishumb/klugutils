//! Visual block mode (`<leader> v`; vim's Ctrl-V, which kludge can't
//! bind): a rectangle from an anchor to the cursor, `$` extending every
//! row to its end. edtui's selection is charwise / linewise only, so the
//! buffer keeps the rectangle itself (edtui stays in visual mode for the
//! motions, with no selection of its own) and paints it as highlights.
//! These are the rectangle edits; the buffer wraps them in one undo step.

use edtui::{Index2, Lines, RowIndex};

/// A block selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Block {
    pub anchor: Index2,
    /// `$`: every row to its end.
    pub to_eol: bool,
}

/// The rectangle between `anchor` and `cursor`: rows `top..=bottom`,
/// columns `left..=right` (`right = usize::MAX` with `to_eol`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub top: usize,
    pub bottom: usize,
    pub left: usize,
    pub right: usize,
}

impl Block {
    /// The rectangle with the cursor at `cursor`.
    #[must_use]
    pub fn rect(&self, cursor: Index2) -> Rect {
        let (top, bottom) = (
            self.anchor.row.min(cursor.row),
            self.anchor.row.max(cursor.row),
        );
        let (left, right) = (
            self.anchor.col.min(cursor.col),
            self.anchor.col.max(cursor.col),
        );
        Rect {
            top,
            bottom,
            left,
            right: if self.to_eol { usize::MAX } else { right },
        }
    }
}

fn row(lines: &Lines, r: usize) -> Vec<char> {
    lines.get(RowIndex::new(r)).cloned().unwrap_or_default()
}

fn set_row(lines: &mut Lines, r: usize, v: Vec<char>) {
    if let Some(x) = lines.get_mut(RowIndex::new(r)) {
        *x = v;
    }
}

/// The rectangle's text, one line per row (vim's blockwise yank).
#[must_use]
pub fn yank(lines: &Lines, r: Rect) -> String {
    (r.top..=r.bottom)
        .map(|i| {
            let v = row(lines, i);
            let a = r.left.min(v.len());
            let b = r.right.saturating_add(1).min(v.len());
            v[a..b.max(a)].iter().collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Delete the rectangle; returns its text.
pub fn delete(lines: &mut Lines, r: Rect) -> String {
    let text = yank(lines, r);
    for i in r.top..=r.bottom {
        let mut v = row(lines, i);
        let a = r.left.min(v.len());
        let b = r.right.saturating_add(1).min(v.len());
        if b > a {
            v.drain(a..b);
            set_row(lines, i, v);
        }
    }
    text
}

/// Insert `text` at column `col` of rows `rows` (skipping `skip`, the row
/// the user typed on). With `pad`, a short row is padded with spaces to
/// reach `col` (`A`); without it a short row is left alone (`I`). `col =
/// usize::MAX` appends at each row's end (`$A`).
pub fn insert(
    lines: &mut Lines,
    rows: std::ops::RangeInclusive<usize>,
    skip: usize,
    col: usize,
    text: &str,
    pad: bool,
) {
    for i in rows {
        if i == skip {
            continue;
        }
        let mut v = row(lines, i);
        let at = if col == usize::MAX { v.len() } else { col };
        if v.len() < at {
            if !pad {
                continue;
            }
            v.resize(at, ' ');
        }
        let tail = v.split_off(at);
        v.extend(text.chars());
        v.extend(tail);
        set_row(lines, i, v);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(l: &Lines) -> String {
        String::from(l.clone())
    }

    #[test]
    fn rectangles_yank_delete_insert() {
        let mut l = Lines::from("abcd\nefgh\nij");
        let b = Block {
            anchor: Index2::new(0, 1),
            to_eol: false,
        };
        let r = b.rect(Index2::new(2, 2));
        assert_eq!(yank(&l, r), "bc\nfg\nj");
        delete(&mut l, r);
        assert_eq!(text(&l), "ad\neh\ni");
        let mut l = Lines::from("ab\ncd\ne");
        insert(&mut l, 0..=2, 0, 1, "X", false);
        assert_eq!(text(&l), "ab\ncXd\neX");
        let mut l = Lines::from("ab\nc");
        insert(&mut l, 0..=1, 9, 2, "!", true);
        assert_eq!(text(&l), "ab!\nc !");
        let mut l = Lines::from("ab\nc");
        insert(&mut l, 0..=1, 9, usize::MAX, ";", false);
        assert_eq!(text(&l), "ab;\nc;");
        let eol = Block {
            anchor: Index2::new(0, 1),
            to_eol: true,
        };
        let mut l = Lines::from("abcd\nef");
        delete(&mut l, eol.rect(Index2::new(1, 1)));
        assert_eq!(text(&l), "a\ne");
    }
}
