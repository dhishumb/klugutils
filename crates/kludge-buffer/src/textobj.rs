//! Text objects edtui doesn't have: `ip` / `ap` (paragraph), `it` / `at`
//! (an XML / HTML element), `ia` / `aa` (a function argument). `i<` /
//! `a<` and `` i` `` are edtui's (`TextObject::Block` / `Quote`).
//!
//! Each resolves to an edtui [`Span`] (inclusive end; `linewise` for the
//! paragraph), which the buffer hands to `Operate` as `Target::Span`, to a
//! visual selection, or to `gc` / surround.

use edtui::actions::kludge::Span;
use edtui::{Index2, Lines, RowIndex};

/// The objects this module resolves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KObject {
    Paragraph,
    Tag,
    Argument,
}

impl KObject {
    /// The object a key after `i` / `a` names, if it is one of these.
    #[must_use]
    pub fn from_key(c: char) -> Option<Self> {
        match c {
            'p' => Some(Self::Paragraph),
            't' => Some(Self::Tag),
            'a' => Some(Self::Argument),
            _ => None,
        }
    }
}

fn row(lines: &Lines, r: usize) -> &[char] {
    lines.get(RowIndex::new(r)).map_or(&[][..], Vec::as_slice)
}

fn blank(lines: &Lines, r: usize) -> bool {
    row(lines, r).iter().all(|c| c.is_whitespace())
}

fn row_end(lines: &Lines, r: usize) -> usize {
    row(lines, r).len()
}

/// Resolve `obj` at `cur`, `count` levels / paragraphs out.
#[must_use]
pub fn span(lines: &Lines, cur: Index2, obj: KObject, around: bool, count: usize) -> Option<Span> {
    if lines.is_empty() {
        return None;
    }
    match obj {
        KObject::Paragraph => paragraph(lines, cur.row, around, count.max(1)),
        KObject::Tag => {
            let flat = Flat::new(lines);
            let at = flat.offset(cur)?;
            let (a, b) = tag_range(&flat.chars, at, around, count.max(1))?;
            flat.span(a, b)
        }
        KObject::Argument => {
            let flat = Flat::new(lines);
            let at = flat.offset(cur)?;
            let (a, b) = argument_range(&flat.chars, at, around)?;
            flat.span(a, b)
        }
    }
}

// ---------------------------------------------------------------------
// Paragraph
// ---------------------------------------------------------------------

fn paragraph(lines: &Lines, cur: usize, around: bool, count: usize) -> Option<Span> {
    let n = lines.len();
    let cur = cur.min(n - 1);
    let kind = blank(lines, cur);
    let mut start = cur;
    while start > 0 && blank(lines, start - 1) == kind {
        start -= 1;
    }
    let run_end = |from: usize| {
        let k = blank(lines, from);
        let mut e = from;
        while e + 1 < n && blank(lines, e + 1) == k {
            e += 1;
        }
        e
    };
    let mut end = run_end(cur);
    for _ in 1..count {
        if end + 1 >= n {
            break;
        }
        end = run_end(end + 1);
    }
    if around {
        if end + 1 < n {
            end = run_end(end + 1);
        } else {
            // No blank run after: take the one before, like vim.
            while start > 0 && blank(lines, start - 1) != kind {
                start -= 1;
            }
        }
    }
    Some(Span {
        start: Index2::new(start, 0),
        end: Index2::new(end, row_end(lines, end)),
        linewise: true,
        empty: false,
    })
}

// ---------------------------------------------------------------------
// Flat text (rows joined by `\n`) for the scanners
// ---------------------------------------------------------------------

struct Flat {
    chars: Vec<char>,
    /// Offset of each row's first char.
    starts: Vec<usize>,
}

impl Flat {
    fn new(lines: &Lines) -> Self {
        let mut chars = Vec::new();
        let mut starts = Vec::with_capacity(lines.len());
        for (i, r) in lines.iter_row().enumerate() {
            if i > 0 {
                chars.push('\n');
            }
            starts.push(chars.len());
            chars.extend(r.iter());
        }
        Self { chars, starts }
    }

    fn offset(&self, p: Index2) -> Option<usize> {
        let s = *self.starts.get(p.row)?;
        let end = self
            .starts
            .get(p.row + 1)
            .map_or(self.chars.len(), |n| n - 1);
        Some((s + p.col).min(end))
    }

    fn pos(&self, off: usize) -> Index2 {
        let r = match self.starts.binary_search(&off) {
            Ok(r) => r,
            Err(r) => r - 1,
        };
        Index2::new(r, off - self.starts[r])
    }

    /// An inclusive `a..=b` range; `b < a` is an empty object at `a`.
    fn span(&self, a: usize, b: usize) -> Option<Span> {
        if b < a {
            let p = self.pos(a);
            return Some(Span {
                start: p,
                end: p,
                linewise: false,
                empty: true,
            });
        }
        Some(Span {
            start: self.pos(a),
            end: self.pos(b),
            linewise: false,
            empty: false,
        })
    }
}

// ---------------------------------------------------------------------
// Tags
// ---------------------------------------------------------------------

/// One element: the open tag `o0..=o1` and the close tag `c0..=c1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Element {
    pub o0: usize,
    pub o1: usize,
    pub c0: usize,
    pub c1: usize,
}

fn tag_name_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '-' | '_' | ':' | '.')
}

/// Every matched element in `chars`, innermost last per nesting.
#[must_use]
pub fn elements(chars: &[char]) -> Vec<Element> {
    let mut out = Vec::new();
    let mut stack: Vec<(String, usize, usize)> = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '<' {
            i += 1;
            continue;
        }
        // Comments.
        if chars[i..].starts_with(&['<', '!', '-', '-']) {
            let mut j = i + 4;
            while j + 2 < chars.len()
                && !(chars[j] == '-' && chars[j + 1] == '-' && chars[j + 2] == '>')
            {
                j += 1;
            }
            i = j + 3;
            continue;
        }
        let closing = chars.get(i + 1) == Some(&'/');
        let name_at = i + 1 + usize::from(closing);
        let mut j = name_at;
        while j < chars.len() && tag_name_char(chars[j]) {
            j += 1;
        }
        if j == name_at || !chars[name_at].is_alphabetic() {
            i += 1;
            continue;
        }
        let name: String = chars[name_at..j].iter().collect();
        // To the `>` (quotes in attributes may hold one).
        let mut quote: Option<char> = None;
        while j < chars.len() {
            match (quote, chars[j]) {
                (None, q @ ('"' | '\'')) => quote = Some(q),
                (Some(q), c) if c == q => quote = None,
                (None, '>') => break,
                _ => {}
            }
            j += 1;
        }
        if j >= chars.len() {
            break;
        }
        let self_closing = chars[j - 1] == '/';
        if closing {
            if let Some(k) = stack.iter().rposition(|(n, _, _)| *n == name) {
                let (_, o0, o1) = stack[k].clone();
                stack.truncate(k);
                out.push(Element {
                    o0,
                    o1,
                    c0: i,
                    c1: j,
                });
            }
        } else if !self_closing {
            stack.push((name, i, j));
        }
        i = j + 1;
    }
    out
}

/// The `it` / `at` range around offset `at`, `count` elements out.
fn tag_range(chars: &[char], at: usize, around: bool, count: usize) -> Option<(usize, usize)> {
    let mut around_cursor: Vec<Element> = elements(chars)
        .into_iter()
        .filter(|e| e.o0 <= at && at <= e.c1)
        .collect();
    // Innermost first: the latest opener.
    around_cursor.sort_by_key(|e| std::cmp::Reverse(e.o0));
    let e = around_cursor.get(count - 1)?;
    if around {
        Some((e.o0, e.c1))
    } else {
        Some((e.o1 + 1, e.c0.saturating_sub(1)))
    }
}

/// The enclosing element at `at` (for `cst` / `dst`).
#[must_use]
pub fn enclosing_element(lines: &Lines, cur: Index2) -> Option<(Element, Vec<char>)> {
    let flat = Flat::new(lines);
    let at = flat.offset(cur)?;
    let mut els: Vec<Element> = elements(&flat.chars)
        .into_iter()
        .filter(|e| e.o0 <= at && at <= e.c1)
        .collect();
    els.sort_by_key(|e| std::cmp::Reverse(e.o0));
    els.first().map(|e| (*e, flat.chars.clone()))
}

/// Convert a flat offset back to a position, for callers of
/// [`enclosing_element`].
#[must_use]
pub fn flat_pos(lines: &Lines, off: usize) -> Index2 {
    Flat::new(lines).pos(off)
}

// ---------------------------------------------------------------------
// Arguments
// ---------------------------------------------------------------------

fn argument_range(chars: &[char], at: usize, around: bool) -> Option<(usize, usize)> {
    // The enclosing `(` at depth zero (any bracket kind nests).
    let mut depth = 0i32;
    let mut open = None;
    let mut i = at.min(chars.len().saturating_sub(1)) as isize;
    if chars.get(at) == Some(&'(') {
        i -= 1;
    }
    while i >= 0 {
        match chars[i as usize] {
            ')' | ']' | '}' => depth += 1,
            c @ ('(' | '[' | '{') => {
                if depth == 0 {
                    if c == '(' {
                        open = Some(i as usize);
                        break;
                    }
                    // Inside a `[` / `{` that isn't ours: keep looking out.
                } else {
                    depth -= 1;
                }
            }
            _ => {}
        }
        i -= 1;
    }
    let open = open?;
    // Split the contents at depth-zero commas, up to the matching `)`.
    let mut seps: Vec<usize> = vec![open];
    let mut depth = 0i32;
    let mut close = None;
    let mut j = open + 1;
    let mut quote: Option<char> = None;
    while j < chars.len() {
        let c = chars[j];
        match (quote, c) {
            (Some(q), _) if c == q && chars.get(j.wrapping_sub(1)) != Some(&'\\') => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '(' | '[' | '{') => depth += 1,
            (None, ')') if depth == 0 => {
                close = Some(j);
                break;
            }
            (None, ')' | ']' | '}') => depth -= 1,
            (None, ',') if depth == 0 => seps.push(j),
            _ => {}
        }
        j += 1;
    }
    let close = close?;
    seps.push(close);
    if close == open + 1 {
        return None;
    }
    // The segment holding the cursor; a comma belongs to the one before.
    let k = (0..seps.len() - 1)
        .find(|&k| at > seps[k] && at <= seps[k + 1])
        .unwrap_or(0);
    let (lo, hi) = (seps[k] + 1, seps[k + 1]); // segment = lo..hi
    let ws = |c: char| c.is_whitespace();
    let mut a = lo;
    while a < hi && ws(chars[a]) {
        a += 1;
    }
    let mut b = hi;
    while b > a && ws(chars[b - 1]) {
        b -= 1;
    }
    if a >= b {
        return None;
    }
    if !around {
        return Some((a, b - 1));
    }
    let last = k + 2 == seps.len();
    if !last {
        // Through the comma and the blanks after it.
        let mut e = hi + 1;
        while e < close && ws(chars[e]) {
            e += 1;
        }
        Some((a, e - 1))
    } else if k > 0 {
        // The last argument: from the comma before it.
        Some((seps[k], b - 1))
    } else {
        Some((a, b - 1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_of(lines: &Lines, s: &Span) -> String {
        let flat = Flat::new(lines);
        let a = flat.offset(s.start).unwrap();
        let b = flat.offset(s.end).unwrap();
        flat.chars[a..=b].iter().collect()
    }

    #[test]
    fn paragraphs_inner_and_around() {
        let l = Lines::from("a\nb\n\n\nc\nd");
        let s = span(&l, Index2::new(1, 0), KObject::Paragraph, false, 1).unwrap();
        assert_eq!((s.start.row, s.end.row, s.linewise), (0, 1, true));
        let s = span(&l, Index2::new(0, 0), KObject::Paragraph, true, 1).unwrap();
        assert_eq!((s.start.row, s.end.row), (0, 3));
        let s = span(&l, Index2::new(5, 0), KObject::Paragraph, true, 1).unwrap();
        assert_eq!(
            (s.start.row, s.end.row),
            (2, 5),
            "last paragraph takes the blanks before"
        );
    }

    #[test]
    fn nested_tags_pick_the_innermost() {
        let l = Lines::from("<div><p>hi <b>x</b></p></div>");
        let s = span(&l, Index2::new(0, 9), KObject::Tag, false, 1).unwrap();
        assert_eq!(text_of(&l, &s), "hi <b>x</b>");
        let s = span(&l, Index2::new(0, 9), KObject::Tag, true, 1).unwrap();
        assert_eq!(text_of(&l, &s), "<p>hi <b>x</b></p>");
        let s = span(&l, Index2::new(0, 9), KObject::Tag, false, 2).unwrap();
        assert_eq!(text_of(&l, &s), "<p>hi <b>x</b></p>");
        let l = Lines::from("<a href=\"x>y\">t</a>");
        let s = span(&l, Index2::new(0, 15), KObject::Tag, false, 1).unwrap();
        assert_eq!(text_of(&l, &s), "t");
    }

    #[test]
    fn arguments_inner_and_around() {
        let l = Lines::from("f(a, g(b, c), d)");
        let s = span(&l, Index2::new(0, 5), KObject::Argument, false, 1).unwrap();
        assert_eq!(text_of(&l, &s), "g(b, c)");
        let s = span(&l, Index2::new(0, 5), KObject::Argument, true, 1).unwrap();
        assert_eq!(text_of(&l, &s), "g(b, c), ");
        let s = span(&l, Index2::new(0, 14), KObject::Argument, true, 1).unwrap();
        assert_eq!(text_of(&l, &s), ", d", "the last takes the comma before");
        let s = span(&l, Index2::new(0, 7), KObject::Argument, false, 1).unwrap();
        assert_eq!(text_of(&l, &s), "b", "nested call's own argument");
    }
}
