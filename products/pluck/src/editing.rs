//! The note editor's text operations (3.19.0): "a quick way to reference
//! things copy paste and get things that require me to open a complete
//! editor. so some basic stuff would be nice" (the user). egui's
//! `TextEdit` already moves by word and line, selects all, undoes and
//! redoes, and cuts, copies and pastes a selection; what it lacks is here,
//! as pure functions on `(text, selection) -> (text, selection)` so the
//! tests drive them without a window.
//!
//! Positions are in characters (egui's `CCursor` counts chars, not
//! bytes). A selection that ends at the very start of a line does not take
//! that line (selecting two whole lines with Shift+Down acts on two).

use std::ops::Range;

/// One indent step: two spaces (a note's font may be proportional, where
/// a tab is wide and uneven).
pub const INDENT: &str = "  ";

/// A selection: `anchor` stays put, `head` is where the caret is. Equal
/// when nothing is selected.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sel {
    pub anchor: usize,
    pub head: usize,
}

impl Sel {
    pub fn caret(at: usize) -> Sel {
        Sel {
            anchor: at,
            head: at,
        }
    }

    pub fn new(anchor: usize, head: usize) -> Sel {
        Sel { anchor, head }
    }

    pub fn start(&self) -> usize {
        self.anchor.min(self.head)
    }

    pub fn end(&self) -> usize {
        self.anchor.max(self.head)
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    pub fn len(&self) -> usize {
        self.end() - self.start()
    }

    /// Both ends moved by `d` (never below 0).
    fn shift(self, d: isize) -> Sel {
        let m = |p: usize| p.saturating_add_signed(d);
        Sel::new(m(self.anchor), m(self.head))
    }

    /// Both ends kept inside `0..=n`.
    pub fn clamp_to(self, n: usize) -> Sel {
        Sel::new(self.anchor.min(n), self.head.min(n))
    }
}

/// The byte offset of char `c` in `s` (its length past the end).
pub fn byte_at(s: &str, c: usize) -> usize {
    s.char_indices().nth(c).map_or(s.len(), |(b, _)| b)
}

fn chars(s: &str) -> usize {
    s.chars().count()
}

/// The lines `sel` touches, in chars: from the first one's start to the
/// last one's end (before its newline).
fn lines_of(text: &str, sel: Sel) -> Range<usize> {
    let cs: Vec<char> = text.chars().collect();
    let mut last = sel.end().min(cs.len());
    // A selection ending at a line's start leaves that line alone.
    if !sel.is_empty() && last > sel.start() && last > 0 && cs[last - 1] == '\n' {
        last -= 1;
    }
    let start = cs[..sel.start().min(cs.len())]
        .iter()
        .rposition(|&c| c == '\n')
        .map_or(0, |i| i + 1);
    let end = cs[last..]
        .iter()
        .position(|&c| c == '\n')
        .map_or(cs.len(), |i| last + i);
    start..end
}

/// `text` with chars `r` replaced by `with`.
fn splice(text: &str, r: Range<usize>, with: &str) -> String {
    let (a, b) = (byte_at(text, r.start), byte_at(text, r.end));
    let mut out = String::with_capacity(text.len() + with.len());
    out.push_str(&text[..a]);
    out.push_str(with);
    out.push_str(&text[b..]);
    out
}

fn slice(text: &str, r: Range<usize>) -> &str {
    &text[byte_at(text, r.start)..byte_at(text, r.end)]
}

/// The selection replaced by `with` (a cut, a paste); the caret after it.
pub fn replace_range(text: &str, sel: Sel, with: &str) -> (String, Sel) {
    let out = splice(text, sel.start()..sel.end(), with);
    (out, Sel::caret(sel.start() + chars(with)))
}

// ───────────────────────── lines ─────────────────────────

/// The caret's line with its newline: what the copy key copies when
/// nothing is selected.
pub fn line_text(text: &str, sel: Sel) -> String {
    let r = lines_of(text, Sel::caret(sel.head));
    format!("{}\n", slice(text, r))
}

/// The lines the selection touches, once more below them; the selection
/// moves onto the copy.
pub fn duplicate(text: &str, sel: Sel) -> (String, Sel) {
    let r = lines_of(text, sel);
    let block = slice(text, r.clone()).to_string();
    let out = splice(text, r.end..r.end, &format!("\n{block}"));
    (out, sel.shift(chars(&block) as isize + 1))
}

/// The lines the selection touches, gone (with their newline); the caret
/// at the start of the line that took their place.
pub fn delete_lines(text: &str, sel: Sel) -> (String, Sel) {
    let r = lines_of(text, sel);
    let n = chars(text);
    let gone = if r.end < n {
        r.start..r.end + 1
    } else if r.start > 0 {
        // The last line: the newline before it goes instead.
        r.start - 1..r.end
    } else {
        r.clone()
    };
    let out = splice(text, gone.clone(), "");
    let at = if r.end < n {
        r.start
    } else {
        // Onto the start of the line that is now last.
        let head = gone.start;
        lines_of(&out, Sel::caret(head)).start
    };
    (out, Sel::caret(at))
}

/// The lines the selection touches, swapped with the line above (`up`) or
/// below; the selection goes with them. At the top (or bottom) nothing
/// changes.
pub fn move_lines(text: &str, sel: Sel, up: bool) -> (String, Sel) {
    let r = lines_of(text, sel);
    let n = chars(text);
    if up {
        if r.start == 0 {
            return (text.to_string(), sel);
        }
        let above = lines_of(text, Sel::caret(r.start - 1));
        let block = slice(text, r.clone());
        let line = slice(text, above.clone());
        let out = splice(text, above.start..r.end, &format!("{block}\n{line}"));
        (out, sel.shift(-(chars(line) as isize + 1)))
    } else {
        if r.end >= n {
            return (text.to_string(), sel);
        }
        let below = lines_of(text, Sel::caret(r.end + 1));
        let block = slice(text, r.clone());
        let line = slice(text, below.clone());
        let out = splice(text, r.start..below.end, &format!("{line}\n{block}"));
        (out, sel.shift(chars(line) as isize + 1))
    }
}

/// The start of each line in `r` (chars), first to last.
fn starts(text: &str, r: Range<usize>) -> Vec<usize> {
    let mut v = vec![r.start];
    for (i, c) in text.chars().enumerate().skip(r.start).take(r.end - r.start) {
        if c == '\n' {
            v.push(i + 1);
        }
    }
    v
}

/// Tab: with nothing selected, an indent at the caret; else every line
/// the selection touches indented one step.
pub fn indent(text: &str, sel: Sel) -> (String, Sel) {
    if sel.is_empty() {
        let out = splice(text, sel.head..sel.head, INDENT);
        return (out, Sel::caret(sel.head + chars(INDENT)));
    }
    let r = lines_of(text, sel);
    let at = starts(text, r);
    let mut out = text.to_string();
    // From the last line up, so the earlier positions stay right.
    for &s in at.iter().rev() {
        out = splice(&out, s..s, INDENT);
    }
    let step = chars(INDENT);
    let moved = |p: usize| p + step * at.iter().filter(|&&s| s <= p).count();
    let first = at[0];
    // A caret at the very start of the first line stays before the indent.
    let keep = |p: usize| if p == first { p } else { moved(p) };
    (out, Sel::new(keep(sel.anchor), keep(sel.head)))
}

/// Shift+Tab: every line the selection (or the caret) touches loses up to
/// one indent step (two spaces, or a tab).
pub fn outdent(text: &str, sel: Sel) -> (String, Sel) {
    let r = lines_of(text, sel);
    let at = starts(text, r);
    let cs: Vec<char> = text.chars().collect();
    // How much each line loses.
    let cut: Vec<(usize, usize)> = at
        .iter()
        .map(|&s| {
            let n = match cs.get(s) {
                Some('\t') => 1,
                _ => cs[s..]
                    .iter()
                    .take(chars(INDENT))
                    .take_while(|&&c| c == ' ')
                    .count(),
            };
            (s, n)
        })
        .collect();
    let mut out = text.to_string();
    for &(s, n) in cut.iter().rev() {
        out = splice(&out, s..s + n, "");
    }
    let moved = |p: usize| {
        let mut q = p;
        for &(s, n) in &cut {
            if p > s {
                q -= n.min(p - s);
            }
        }
        q
    };
    (out, Sel::new(moved(sel.anchor), moved(sel.head)))
}

/// Enter: the selection replaced by a new line that starts with the
/// current line's indent (its leading spaces and tabs, up to the caret).
pub fn newline(text: &str, sel: Sel) -> (String, Sel) {
    let line = lines_of(text, Sel::caret(sel.start()));
    let lead: String = slice(text, line.start..sel.start())
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect();
    let ins = format!("\n{lead}");
    let out = splice(text, sel.start()..sel.end(), &ins);
    (out, Sel::caret(sel.start() + chars(&ins)))
}

/// What `toggle_marker` puts at a line's start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Marker {
    /// `- `
    Bullet,
    /// `- [ ] `; on a box already there, ticks it (`- [x] `) or unticks it.
    Checkbox,
}

const BOX: &str = "- [ ] ";
const TICKED: &str = "- [x] ";
const BULLET: &str = "- ";

/// Each line the selection touches (after its indent): a bullet added or
/// taken away (a box goes with it); a box added (over a bullet), ticked
/// or unticked.
pub fn toggle_marker(text: &str, sel: Sel, m: Marker) -> (String, Sel) {
    let r = lines_of(text, sel);
    let at = starts(text, r);
    let cs: Vec<char> = text.chars().collect();
    // Per line: where its text starts, how much is replaced, by what.
    let mut edits: Vec<(usize, usize, &str)> = Vec::new();
    for &s in &at {
        let lead = cs[s..]
            .iter()
            .take_while(|&&c| c == ' ' || c == '\t')
            .count();
        let p = s + lead;
        let rest: String = cs[p..].iter().take(TICKED.len()).collect();
        let has = |pre: &str| rest.starts_with(pre);
        let (len, with) = match m {
            Marker::Bullet if has(BOX) || has(TICKED) => (BOX.len(), ""),
            Marker::Bullet if has(BULLET) => (BULLET.len(), ""),
            Marker::Bullet => (0, BULLET),
            Marker::Checkbox if has(BOX) => (BOX.len(), TICKED),
            Marker::Checkbox if has(TICKED) => (TICKED.len(), BOX),
            Marker::Checkbox if has(BULLET) => (BULLET.len(), BOX),
            Marker::Checkbox => (0, BOX),
        };
        edits.push((p, len, with));
    }
    let mut out = text.to_string();
    for &(p, len, with) in edits.iter().rev() {
        out = splice(&out, p..p + len, with);
    }
    let first = at[0];
    let moved = |q: usize| {
        // A selection from the first line's start keeps that end there.
        if !sel.is_empty() && q == first {
            return q;
        }
        let mut d: isize = 0;
        for &(p, len, with) in &edits {
            if q >= p + len {
                d += chars(with) as isize - len as isize;
            } else if q > p {
                // Inside the marker that changed: to the end of the new one.
                d += (p + chars(with)) as isize - q as isize;
            }
        }
        q.saturating_add_signed(d)
    };
    (out, Sel::new(moved(sel.anchor), moved(sel.head)))
}

// ───────────────────────── find and replace ─────────────────────────

/// Every case-insensitive match of `query` in `text`, in chars, in order,
/// not overlapping. None for an empty query.
pub fn find_all(text: &str, query: &str) -> Vec<Range<usize>> {
    let needle: Vec<char> = query.chars().flat_map(char::to_lowercase).collect();
    if needle.is_empty() {
        return Vec::new();
    }
    // Each lowercased char, with the char of `text` it came from.
    let hay: Vec<(char, usize)> = text
        .chars()
        .enumerate()
        .flat_map(|(i, c)| c.to_lowercase().map(move |l| (l, i)))
        .collect();
    let mut out = Vec::new();
    let mut k = 0;
    while k + needle.len() <= hay.len() {
        if hay[k..k + needle.len()]
            .iter()
            .zip(&needle)
            .all(|((h, _), n)| h == n)
        {
            let (s, e) = (hay[k].1, hay[k + needle.len() - 1].1 + 1);
            // A match must start and end on whole chars of `text`.
            let whole = (k == 0 || hay[k - 1].1 != s)
                && hay.get(k + needle.len()).is_none_or(|h| h.1 != e - 1);
            if whole {
                out.push(s..e);
                k += needle.len();
                continue;
            }
        }
        k += 1;
    }
    out
}

/// The match to go to from `sel`: forward, the first starting at or after
/// the selection's end (a match already selected is passed); back, the
/// last ending at or before its start. Wraps around.
pub fn step(matches: &[Range<usize>], sel: Sel, forward: bool) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    if forward {
        let from = if sel.is_empty() { sel.head } else { sel.end() };
        Some(
            matches
                .iter()
                .position(|m| m.start >= from && !(m.start == sel.start() && m.end == sel.end()))
                .unwrap_or(0),
        )
    } else {
        Some(
            matches
                .iter()
                .rposition(|m| m.end <= sel.start())
                .unwrap_or(matches.len() - 1),
        )
    }
}

/// Which match `sel` is on (exactly selected, or the caret inside it).
pub fn current(matches: &[Range<usize>], sel: Sel) -> Option<usize> {
    matches.iter().position(|m| {
        (m.start == sel.start() && m.end == sel.end())
            || (sel.is_empty() && m.start <= sel.head && sel.head < m.end)
    })
}

/// Replace: when the selection is a match, it becomes `with`; then the
/// next match is selected (the first one when none was).
pub fn replace_one(text: &str, sel: Sel, query: &str, with: &str) -> (String, Sel) {
    let ms = find_all(text, query);
    let on = ms
        .iter()
        .find(|m| m.start == sel.start() && m.end == sel.end());
    let (out, after) = match on {
        Some(m) => (
            splice(text, m.clone(), with),
            Sel::caret(m.start + chars(with)),
        ),
        None => (text.to_string(), sel),
    };
    let ms = find_all(&out, query);
    match step(&ms, after, true) {
        Some(i) => {
            let m = &ms[i];
            (out, Sel::new(m.start, m.end))
        }
        None => (out, after),
    }
}

/// Replace all: every match becomes `with`; how many there were. The
/// caret goes to where the selection started (clamped).
pub fn replace_all(text: &str, sel: Sel, query: &str, with: &str) -> (String, Sel, usize) {
    let ms = find_all(text, query);
    let mut out = text.to_string();
    for m in ms.iter().rev() {
        out = splice(&out, m.clone(), with);
    }
    let n = chars(&out);
    (out, Sel::caret(sel.start()).clamp_to(n), ms.len())
}

// ───────────────────────── JSON ─────────────────────────

/// Format JSON: the selection (the whole note when nothing is selected)
/// pretty-printed by HTTP's formatter (two spaces, keys in their order,
/// every string and number as written). None when it is not JSON; the
/// note is then left as it is.
pub fn format_json(text: &str, sel: Sel) -> Option<(String, Sel)> {
    let r = if sel.is_empty() {
        0..chars(text)
    } else {
        sel.start()..sel.end()
    };
    let pretty = crate::sources::http::json::pretty(slice(text, r.clone()))?.text();
    let out = splice(text, r.clone(), &pretty);
    let new = if sel.is_empty() {
        Sel::caret(sel.head.min(chars(&pretty)))
    } else {
        Sel::new(r.start, r.start + chars(&pretty))
    };
    Some((out, new))
}

// ───────────────────────── the footer ─────────────────────────

/// Where the caret is, for the footer: line and column (from 1), the
/// number of lines, and how many chars are selected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    pub line: usize,
    pub col: usize,
    pub lines: usize,
    pub selected: usize,
}

pub fn status(text: &str, sel: Sel) -> Status {
    let before: Vec<char> = text.chars().take(sel.head).collect();
    let line = before.iter().filter(|&&c| c == '\n').count() + 1;
    let col = before.iter().rev().take_while(|&&c| c != '\n').count() + 1;
    Status {
        line,
        col,
        lines: text.matches('\n').count() + 1,
        selected: sel.len(),
    }
}

impl Status {
    /// `Ln 3, Col 7 · 12 lines` and, with a selection, ` · 5 selected`.
    pub fn text(&self) -> String {
        let lines = if self.lines == 1 { "line" } else { "lines" };
        let mut s = format!(
            "Ln {}, Col {} · {} {lines}",
            self.line, self.col, self.lines
        );
        if self.selected > 0 {
            s.push_str(&format!(" · {} selected", self.selected));
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A selection in `marked`: `|` is the caret, `«` `»` the anchor and
    /// the head of a selection made forwards (`»` `«` backwards is not
    /// needed here). Returns the text without the marks.
    fn at(marked: &str) -> (String, Sel) {
        let mut text = String::new();
        let (mut a, mut h) = (None, None);
        for c in marked.chars() {
            let n = text.chars().count();
            match c {
                '|' => {
                    a = Some(n);
                    h = Some(n);
                }
                '«' => a = Some(n),
                '»' => h = Some(n),
                _ => text.push(c),
            }
        }
        (text, Sel::new(a.unwrap(), h.unwrap()))
    }

    /// `text` with `sel` marked the way `at` reads it.
    fn mark(text: &str, sel: Sel) -> String {
        let mut out = String::new();
        for (i, c) in text.chars().chain(std::iter::once('\0')).enumerate() {
            if sel.is_empty() && i == sel.head {
                out.push('|');
            } else if !sel.is_empty() && i == sel.anchor {
                out.push('«');
            } else if !sel.is_empty() && i == sel.head {
                out.push('»');
            }
            if c != '\0' {
                out.push(c);
            }
        }
        out
    }

    fn run(op: impl Fn(&str, Sel) -> (String, Sel), marked: &str) -> String {
        let (t, s) = at(marked);
        let (t, s) = op(&t, s);
        mark(&t, s)
    }

    #[test]
    fn duplicate_a_line_and_a_selection_of_lines() {
        assert_eq!(run(duplicate, "a\nb|c\nd"), "a\nbc\nb|c\nd");
        assert_eq!(run(duplicate, "a\n«b\nc»\nd"), "a\nb\nc\n«b\nc»\nd");
        // Ending at the start of a line leaves that line out.
        assert_eq!(run(duplicate, "«a\n»b"), "a\n«a\n»b");
        assert_eq!(run(duplicate, "|"), "\n|");
        assert_eq!(run(duplicate, "é|ü"), "éü\né|ü");
    }

    #[test]
    fn delete_lines_takes_their_newline() {
        assert_eq!(run(delete_lines, "a\nb|c\nd"), "a\n|d");
        assert_eq!(run(delete_lines, "a\n«b\nc»\nd"), "a\n|d");
        assert_eq!(run(delete_lines, "a\nb|"), "|a");
        assert_eq!(run(delete_lines, "a\n  x\nb|"), "a\n|  x");
        assert_eq!(run(delete_lines, "on|ly"), "|");
    }

    #[test]
    fn move_lines_up_and_down_with_the_selection() {
        let up = |t: &str, s| move_lines(t, s, true);
        let down = |t: &str, s| move_lines(t, s, false);
        assert_eq!(run(up, "a\nb|c\nd"), "b|c\na\nd");
        assert_eq!(run(down, "a\nb|c\nd"), "a\nd\nb|c");
        assert_eq!(run(up, "a|\nb"), "a|\nb", "already at the top");
        assert_eq!(run(down, "a\nb|"), "a\nb|", "already at the bottom");
        assert_eq!(run(down, "«a\nb»\nc"), "c\n«a\nb»");
        assert_eq!(run(up, "x\n«a\nb»"), "«a\nb»\nx");
    }

    #[test]
    fn tab_and_shift_tab_indent_and_outdent() {
        assert_eq!(run(indent, "ab|c"), "ab  |c", "a caret: spaces at it");
        assert_eq!(run(indent, "«a\nb»\nc"), "«  a\n  b»\nc");
        assert_eq!(run(indent, "x«a\nb»"), "  x«a\n  b»");
        assert_eq!(run(outdent, "    a|b"), "  a|b");
        assert_eq!(run(outdent, "\ta|"), "a|");
        assert_eq!(run(outdent, " |a"), "|a");
        assert_eq!(run(outdent, "«  a\n b\nc»"), "«a\nb\nc»");
        assert_eq!(run(outdent, "a|"), "a|", "nothing to take");
    }

    #[test]
    fn enter_keeps_the_indent() {
        assert_eq!(run(newline, "  - a|"), "  - a\n  |");
        assert_eq!(run(newline, "\tx|y"), "\tx\n\t|y");
        assert_eq!(run(newline, "  |a"), "  \n  |a");
        assert_eq!(run(newline, " | a"), " \n | a");
        assert_eq!(run(newline, "  a«bc»d"), "  a\n  |d");
        assert_eq!(run(newline, "a\n|"), "a\n\n|");
    }

    #[test]
    fn bullets_and_boxes_toggle_after_the_indent() {
        let bullet = |t: &str, s| toggle_marker(t, s, Marker::Bullet);
        let check = |t: &str, s| toggle_marker(t, s, Marker::Checkbox);
        assert_eq!(run(bullet, "  milk|"), "  - milk|");
        assert_eq!(run(bullet, "  - milk|"), "  milk|");
        assert_eq!(run(bullet, "- [ ] milk|"), "milk|");
        assert_eq!(run(check, "milk|"), "- [ ] milk|");
        assert_eq!(run(check, "- [ ] milk|"), "- [x] milk|");
        assert_eq!(run(check, "- [x] milk|"), "- [ ] milk|");
        assert_eq!(run(check, "- milk|"), "- [ ] milk|");
        assert_eq!(run(bullet, "«a\nb»"), "«- a\n- b»");
        assert_eq!(
            run(bullet, "|a"),
            "- |a",
            "a caret at the start moves past it"
        );
    }

    #[test]
    fn find_is_case_insensitive_in_chars() {
        assert_eq!(find_all("Foo foo FOO", "foo"), [0..3, 4..7, 8..11]);
        assert_eq!(find_all("aaaa", "aa"), [0..2, 2..4], "not overlapping");
        assert_eq!(find_all("Ünïcode ÜNÏ", "ünï"), [0..3, 8..11]);
        assert!(find_all("abc", "").is_empty());
        assert!(find_all("abc", "x").is_empty());
    }

    #[test]
    fn next_and_previous_wrap_around() {
        let ms = find_all("a x a x a", "a");
        assert_eq!(step(&ms, Sel::caret(0), true), Some(0));
        assert_eq!(
            step(&ms, Sel::new(0, 1), true),
            Some(1),
            "passes the one selected"
        );
        assert_eq!(step(&ms, Sel::new(8, 9), true), Some(0), "wraps");
        assert_eq!(step(&ms, Sel::new(4, 5), false), Some(0));
        assert_eq!(step(&ms, Sel::new(0, 1), false), Some(2), "wraps back");
        assert_eq!(step(&[], Sel::caret(0), true), None);
        assert_eq!(current(&ms, Sel::new(4, 5)), Some(1));
        assert_eq!(current(&ms, Sel::caret(1)), None);
    }

    #[test]
    fn replace_one_then_next_and_replace_all() {
        let (t, s) = at("«cat» Cat cat");
        let (t, s) = replace_one(&t, s, "cat", "dog");
        assert_eq!(mark(&t, s), "dog «Cat» cat");
        let (t, s) = replace_one(&t, s, "cat", "dog");
        assert_eq!(mark(&t, s), "dog dog «cat»");
        // Not on a match: only goes to the next one.
        let (t, s) = at("|a cat");
        let (t, s) = replace_one(&t, s, "cat", "dog");
        assert_eq!(mark(&t, s), "a «cat»");
        let (t, s, n) = replace_all("Cat cat CAT", Sel::caret(5), "cat", "x");
        assert_eq!((t.as_str(), s, n), ("x x x", Sel::caret(5), 3));
        let (t, _, n) = replace_all("abc", Sel::caret(0), "z", "y");
        assert_eq!((t.as_str(), n), ("abc", 0));
    }

    #[test]
    fn format_json_the_selection_or_the_whole_note() {
        let (t, s) = format_json(r#"{"b":1,"a":[true]}"#, Sel::caret(0)).unwrap();
        assert_eq!(t, "{\n  \"b\": 1,\n  \"a\": [\n    true\n  ]\n}");
        assert_eq!(s, Sel::caret(0));
        let t = "body: [{\"z\":1.50}] end";
        let (out, new) = format_json(t, Sel::new(7, 17)).unwrap();
        assert_eq!(out, "body: [{\n  \"z\": 1.50\n}] end");
        assert_eq!(slice(&out, new.start()..new.end()), "{\n  \"z\": 1.50\n}");
        assert_eq!(format_json("not json", Sel::caret(0)), None);
        assert_eq!(format_json("{\"a\":", Sel::caret(0)), None);
    }

    #[test]
    fn status_counts_lines_columns_and_the_selection() {
        let (t, s) = at("ab\nc|d\n");
        assert_eq!(status(&t, s).text(), "Ln 2, Col 2 · 3 lines");
        let (t, s) = at("«ab»");
        assert_eq!(status(&t, s).text(), "Ln 1, Col 3 · 1 line · 2 selected");
        assert_eq!(line_text("a\nbc\nd", Sel::caret(3)), "bc\n");
        assert_eq!(line_text("", Sel::caret(0)), "\n");
    }
}
