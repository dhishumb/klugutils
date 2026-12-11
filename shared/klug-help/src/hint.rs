//! The one-line hint: `key word` entries on one line that never wraps and
//! never drops a key silently. What does not fit goes to further pages
//! (`... 1/3` before the tail; the product binds a key, such as Tab, to
//! the next page), and the tail (`? keys`) is always at the right end.
//!
//! Widths are display columns counted as characters, as [`Help::render`]
//! counts them.

use crate::nav::topic_of;
use crate::{Help, width};

/// Between two entries of a hint line.
pub const SEP: &str = "  ";
/// What a paged line shows before its page number: `... 2/3`. ASCII on
/// purpose: `…` is one column in some terminals and two in others.
pub const MORE: &str = "...";

/// One entry of a hint line: a key and a short word (`? keys`). Either
/// may be empty; an entry with neither is never shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hint {
    pub key: String,
    pub word: String,
}

impl Hint {
    pub fn new(key: &str, word: &str) -> Self {
        Self {
            key: key.to_string(),
            word: word.to_string(),
        }
    }

    /// As the line shows it: `key word`, or the one that is not empty.
    pub fn text(&self) -> String {
        match (self.key.is_empty(), self.word.is_empty()) {
            (false, false) => format!("{} {}", self.key, self.word),
            (false, true) => self.key.clone(),
            (true, _) => self.word.clone(),
        }
    }
}

/// A laid-out hint line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HintLine {
    /// The line: the page's entries, `... n/m` when paged, the tail;
    /// separated by [`SEP`]; never wider than the width asked for.
    pub text: String,
    /// The tail as it ends `text` (empty: no tail, or it did not fit).
    pub tail: String,
    /// How many pages (at least 1).
    pub pages: usize,
    /// The page shown, `page % pages` of the page asked for.
    pub page: usize,
    /// The entries on this page, as indices into the entries given.
    pub shown: Vec<usize>,
    /// The entries on no page: empty, or wider than the line can hold
    /// next to the tail (and the page marker, when paged).
    pub dropped: Vec<usize>,
}

impl HintLine {
    /// `text` exactly `width` wide (when it is narrower), the tail flush
    /// right and the entries flush left.
    pub fn padded(&self, width_max: usize) -> String {
        let used = width(&self.text);
        if used >= width_max {
            return self.text.clone();
        }
        let gap = " ".repeat(width_max - used);
        if self.tail.is_empty() {
            return format!("{}{gap}", self.text);
        }
        let body = &self.text[..self.text.len() - self.tail.len()];
        format!("{body}{gap}{}", self.tail)
    }
}

fn marker(n: usize, m: usize) -> String {
    format!("{MORE} {n}/{m}")
}

fn digits(n: usize) -> usize {
    n.max(1).to_string().len()
}

/// The widest a marker of `d`-digit page numbers is.
fn marker_width(d: usize) -> usize {
    width(MORE) + 2 + 2 * d
}

/// Width of `items` laid out with [`SEP`] between them.
fn run_width(ws: &[usize], items: &[usize]) -> usize {
    let sum: usize = items.iter().map(|&i| ws[i]).sum();
    sum + width(SEP) * items.len().saturating_sub(1)
}

/// Greedy pages: as many entries as fit in `budget`, in order.
fn pack(ws: &[usize], items: &[usize], budget: usize) -> Vec<Vec<usize>> {
    let mut pages: Vec<Vec<usize>> = Vec::new();
    let mut cur: Vec<usize> = Vec::new();
    let mut used = 0;
    for &i in items {
        let add = if cur.is_empty() {
            ws[i]
        } else {
            width(SEP) + ws[i]
        };
        if !cur.is_empty() && used + add > budget {
            pages.push(std::mem::take(&mut cur));
            used = ws[i];
        } else {
            used += add;
        }
        cur.push(i);
    }
    if !cur.is_empty() {
        pages.push(cur);
    }
    pages
}

/// Lay `entries` out on one line at most `width_max` columns wide, with
/// `tail` (e.g. `? keys`) at its right end whenever the tail fits.
///
/// - Entries are `key word`, separated by two spaces, in order; none is
///   ever cut.
/// - When they do not all fit, the line is paged: each page holds as
///   many entries as fit, in order, then `... n/m`, then the tail;
///   `page` (any number; it wraps) picks the page. Every entry that can
///   fit is on exactly one page.
/// - An entry that cannot fit even alone (next to the tail, and the
///   marker when paged), or that is empty, is in `dropped`.
/// - Too narrow for any entry: the tail alone; too narrow for the tail:
///   an empty line.
pub fn one_line(entries: &[Hint], width_max: usize, tail: Option<&Hint>, page: usize) -> HintLine {
    let texts: Vec<String> = entries.iter().map(Hint::text).collect();
    let ws: Vec<usize> = texts.iter().map(|t| width(t)).collect();
    let tail_text = tail.map(Hint::text).unwrap_or_default();
    let tail_w = width(&tail_text);
    let all: Vec<usize> = (0..entries.len()).collect();
    if tail_w > width_max {
        return HintLine {
            text: String::new(),
            tail: String::new(),
            pages: 1,
            page: 0,
            shown: Vec::new(),
            dropped: all,
        };
    }
    // Room for the entries (and the marker) beside the tail.
    let base = if tail_w == 0 {
        width_max
    } else {
        width_max.saturating_sub(tail_w + width(SEP))
    };
    let kept: Vec<usize> = all
        .iter()
        .copied()
        .filter(|&i| ws[i] > 0 && ws[i] <= base)
        .collect();

    let mut pages = vec![kept.clone()];
    let mut paged = false;
    if run_width(&ws, &kept) > base {
        // Paged: every page keeps room for the widest marker its page
        // count needs; fewer digits are tried while they still hold.
        let try_digits = |d: usize| {
            let budget = base.saturating_sub(width(SEP) + marker_width(d));
            let fit: Vec<usize> = kept.iter().copied().filter(|&i| ws[i] <= budget).collect();
            pack(&ws, &fit, budget)
        };
        let mut d = digits(kept.len());
        let mut best = try_digits(d);
        while d > 1 {
            let next = try_digits(d - 1);
            if digits(next.len()) > d - 1 {
                break;
            }
            d -= 1;
            best = next;
        }
        paged = best.len() > 1;
        pages = if best.is_empty() {
            vec![Vec::new()]
        } else if paged {
            best
        } else {
            // What is left fits in less than the whole line: one page.
            vec![best.concat()]
        };
    }
    let n = pages.len();
    let page = page % n;
    let shown = pages[page].clone();
    let mut dropped: Vec<usize> = all
        .iter()
        .copied()
        .filter(|i| !pages.iter().any(|p| p.contains(i)))
        .collect();
    dropped.sort_unstable();

    let mut parts: Vec<String> = shown.iter().map(|&i| texts[i].clone()).collect();
    if paged {
        parts.push(marker(page + 1, n));
    }
    if tail_w > 0 {
        parts.push(tail_text.clone());
    }
    HintLine {
        text: parts.join(SEP),
        tail: tail_text,
        pages: n,
        page,
        shown,
        dropped,
    }
}

/// The short word a row gets on a hint line, from its text (`what`):
/// the clause before the first `(`, `,`, `;` or `:`, with ` / ` closed
/// up (`next/previous`), words without a letter or digit and the words
/// `a`, `an`, `the`, `to` left out; the first two words that remain.
/// `previous workspace` -> `previous workspace`; `open, paste or run the
/// row` -> `open`; `move the highlight (a reading view)` -> `move
/// highlight`; `go to tab 1-9` -> `go tab`.
pub fn short_word(what: &str) -> String {
    let clause = what.split(['(', ',', ';', ':']).next().unwrap_or_default();
    let closed = clause.replace(" / ", "/");
    let words: Vec<&str> = closed
        .split_whitespace()
        .filter(|w| w.chars().any(char::is_alphanumeric))
        .filter(|w| !matches!(w.to_lowercase().as_str(), "a" | "an" | "the" | "to"))
        .take(2)
        .collect();
    words.join(" ")
}

/// A topic's name as a hint line's word: without its prefix key at
/// either end (`alt+w  workspaces` with `alt+w` -> `workspaces`).
pub fn topic_word(topic: &str, key: &str) -> String {
    let t = topic.trim();
    let rest = if key.is_empty() {
        t
    } else {
        t.strip_prefix(key)
            .or_else(|| t.strip_suffix(key))
            .unwrap_or(t)
            .trim()
    };
    if rest.is_empty() {
        t.to_string()
    } else {
        rest.to_string()
    }
}

/// Level 0 for a product with prefix keys: one entry per `(prefix key,
/// topic name)` pair, in the pairs' order, whose topic has rows in
/// `help` (`p panes  t tabs  g go  ... 1/2  ? keys`). The word is the
/// topic's name less its key ([`topic_word`]).
pub fn topic_line(
    help: &Help,
    prefixes: &[(&str, &str)],
    width_max: usize,
    tail: Option<&Hint>,
    page: usize,
) -> HintLine {
    let topics = help.topics(None);
    let entries: Vec<Hint> = prefixes
        .iter()
        .filter(|(_, t)| topics.iter().any(|x| x.name == *t))
        .map(|(k, t)| Hint::new(k, &topic_word(t, k)))
        .collect();
    one_line(&entries, width_max, tail, page)
}

/// Level 1: the keys of `topic` (a [`crate::Topic::name`]) as one line,
/// in table order. Each row's word is `words[i]` for its index in
/// [`Help::topic_rows`] when that is given and not empty, else
/// [`short_word`] of its text.
pub fn keys_line(
    help: &Help,
    topic: &str,
    words: &[&str],
    width_max: usize,
    tail: Option<&Hint>,
    page: usize,
) -> HintLine {
    let entries: Vec<Hint> = help
        .rows()
        .into_iter()
        .filter(|r| topic_of(r) == topic)
        .enumerate()
        .map(|(i, r)| {
            let word = match words.get(i) {
                Some(w) if !w.is_empty() => w.to_string(),
                _ => short_word(&r.what),
            };
            Hint::new(&r.keys, &word)
        })
        .collect();
    one_line(&entries, width_max, tail, page)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Common;

    fn h(key: &str, word: &str) -> Hint {
        Hint::new(key, word)
    }

    fn sets() -> Vec<Vec<Hint>> {
        let long = "x".repeat(150);
        vec![
            vec![],
            vec![h("?", "keys")],
            vec![
                h("j/k", "move"),
                h("Enter", "open"),
                h("/", "search"),
                h("a", "add"),
                h("e", "edit"),
                h("d", "delete"),
                h("g", "generator"),
                h("s", "settings"),
                h("l", "lock"),
                h("q", "quit"),
            ],
            vec![
                h("⌘p", "palette"),
                h("⇧⌘p", "commands"),
                h("←/→", "topic"),
                h("⌥h/j/k/l", "focus"),
                h("⇧", ""),
                h("", "typing"),
            ],
            vec![
                h("a", "one"),
                h(&long, "very long"),
                h("b", "two"),
                h("", ""),
                h("c", "three"),
            ],
            (0..40)
                .map(|i| h(&format!("ctrl+{i}"), &format!("action {i}")))
                .collect(),
        ]
    }

    /// Checks every promise of [`one_line`] for one set at one width.
    /// Returns whether the line paged and whether a non-empty entry was
    /// dropped.
    fn check(entries: &[Hint], w: usize, tail: Option<&Hint>) -> (bool, bool) {
        let first = one_line(entries, w, tail, 0);
        let tail_text = tail.map(Hint::text).unwrap_or_default();
        let tail_w = width(&tail_text);
        let mut seen: Vec<usize> = Vec::new();
        for p in 0..first.pages + 1 {
            let line = one_line(entries, w, tail, p);
            let ctx = format!("width {w} page {p}: {:?}", line.text);
            assert_eq!(line.pages, first.pages, "{ctx}");
            assert_eq!(line.dropped, first.dropped, "{ctx}");
            assert_eq!(line.page, p % first.pages, "{ctx}");
            assert!(width(&line.text) <= w, "{ctx}");
            assert!(width(&line.padded(w)) == w.max(width(&line.text)), "{ctx}");
            if tail_w > 0 && w >= tail_w {
                assert!(line.text.ends_with(&tail_text), "tail missing, {ctx}");
                assert!(line.padded(w).ends_with(&tail_text), "{ctx}");
            }
            if tail_w > w {
                assert!(line.text.is_empty(), "{ctx}");
            }
            // The text is exactly the page's whole entries, the marker
            // and the tail: nothing cut.
            let mut parts: Vec<String> = line.shown.iter().map(|&i| entries[i].text()).collect();
            if line.pages > 1 {
                parts.push(format!("{MORE} {}/{}", line.page + 1, line.pages));
            }
            if tail_w > 0 && w >= tail_w {
                parts.push(tail_text.clone());
            }
            assert_eq!(line.text, parts.join(SEP), "{ctx}");
            if p < first.pages {
                seen.extend(&line.shown);
            }
        }
        // Every entry is on exactly one page or dropped.
        let mut all = seen.clone();
        all.extend(&first.dropped);
        all.sort_unstable();
        assert_eq!(
            all,
            (0..entries.len()).collect::<Vec<_>>(),
            "width {w}: pages {seen:?} dropped {:?}",
            first.dropped
        );
        // Pages keep the entries' order.
        assert!(seen.windows(2).all(|p| p[0] < p[1]), "width {w}: {seen:?}");
        // A dropped entry is empty or could not fit beside the tail (and
        // the widest marker this many entries could need).
        let base = if tail_w == 0 {
            w
        } else {
            w.saturating_sub(tail_w + 2)
        };
        let room = if first.pages > 1 || seen.len() + first.dropped.len() > 1 {
            base.saturating_sub(2 + marker_width(digits(entries.len())))
        } else {
            base
        };
        for &i in &first.dropped {
            let ew = width(&entries[i].text());
            assert!(
                ew == 0 || tail_w > w || ew > room,
                "width {w}: {:?} dropped though {ew} <= {room}",
                entries[i].text()
            );
        }
        // One page, unmarked, whenever everything that fits beside the
        // tail fits there together.
        let ws: Vec<usize> = entries.iter().map(|e| width(&e.text())).collect();
        let fit: Vec<usize> = (0..entries.len())
            .filter(|&i| ws[i] > 0 && ws[i] <= base && tail_w <= w)
            .collect();
        if run_width(&ws, &fit) <= base {
            assert_eq!(first.pages, 1, "width {w}");
            assert_eq!(first.shown, fit, "width {w}");
        }
        if first.pages == 1 {
            assert!(!first.text.contains(MORE), "width {w}: {}", first.text);
        }
        (first.pages > 1, first.dropped.iter().any(|&i| ws[i] > 0))
    }

    #[test]
    fn one_line_keeps_every_promise_at_every_width() {
        let tails = [None, Some(h("?", "keys")), Some(h("F1", "help me please"))];
        let (mut paged, mut dropped, mut runs) = (0, 0, 0);
        for set in sets() {
            for tail in &tails {
                for w in 1..=220 {
                    let (p, d) = check(&set, w, tail.as_ref());
                    paged += usize::from(p);
                    dropped += usize::from(d);
                    runs += 1;
                }
            }
        }
        // The widths reach every case: one page, paged, and dropped.
        assert_eq!(runs, 6 * 3 * 220);
        assert!(
            paged > 500 && dropped > 500 && paged + dropped < runs,
            "{paged} {dropped}"
        );
    }

    #[test]
    fn one_line_pictures() {
        let set = &sets()[2];
        let tail = h("?", "keys");
        let wide = one_line(set, 200, Some(&tail), 0);
        assert_eq!(wide.pages, 1);
        assert_eq!(
            wide.text,
            "j/k move  Enter open  / search  a add  e edit  d delete  g generator  s settings  l lock  q quit  ? keys"
        );
        assert_eq!(
            wide.padded(110),
            "j/k move  Enter open  / search  a add  e edit  d delete  g generator  s settings  l lock  q quit        ? keys"
        );
        let narrow = one_line(set, 40, Some(&tail), 0);
        // 40 - `  ? keys` - `  ... 9/9` leaves 23 columns a page.
        assert_eq!(narrow.text, "j/k move  Enter open  ... 1/5  ? keys");
        assert_eq!(narrow.pages, 5);
        let next = one_line(set, 40, Some(&tail), 1);
        assert_eq!(next.text, "/ search  a add  e edit  ... 2/5  ? keys");
        assert_eq!(width(&next.text), 40);
        assert_eq!(
            one_line(set, 40, Some(&tail), 4).text,
            "q quit  ... 5/5  ? keys"
        );
        assert_eq!(one_line(set, 40, Some(&tail), 5).text, narrow.text, "wraps");
        // Too narrow for any entry: the tail; for the tail: nothing.
        assert_eq!(one_line(set, 8, Some(&tail), 0).text, "? keys");
        assert_eq!(one_line(set, 5, Some(&tail), 0).text, "");
        assert_eq!(one_line(set, 5, Some(&tail), 0).dropped.len(), set.len());
        assert_eq!(one_line(&[], 20, Some(&tail), 0).text, "? keys");
        assert_eq!(one_line(&[], 20, None, 0).text, "");
        // A long entry is reported, not lost.
        let long = one_line(&sets()[4], 60, None, 0);
        assert_eq!(long.dropped, vec![1, 3]);
        assert_eq!(long.text, "a one  b two  c three");
    }

    #[test]
    fn short_words_follow_the_rule() {
        for (what, want) in [
            ("previous workspace", "previous workspace"),
            ("open, paste or run the highlighted row", "open"),
            (
                "move the highlight (a reading view: scroll)",
                "move highlight",
            ),
            ("go to tab 1-9", "go tab"),
            ("next / previous tab", "next/previous tab"),
            ("a new note", "new note"),
            ("quit", "quit"),
            ("", ""),
            ("(this help)", ""),
            ("- / -", ""),
        ] {
            assert_eq!(short_word(what), want, "{what}");
        }
        assert_eq!(topic_word("alt+w  workspaces", "alt+w"), "workspaces");
        assert_eq!(topic_word("panes  cmd+p", "cmd+p"), "panes");
        assert_eq!(topic_word("Clipboard", "c"), "Clipboard");
        assert_eq!(topic_word("p", "p"), "p");
    }

    fn sample() -> Help {
        let mut h = Help::new("Demo", "alt");
        h.shared(Common::Help, "", &["alt+/"]);
        h.product("alt+w  workspaces", "h", "previous workspace");
        h.product("alt+w  workspaces", "l", "next workspace");
        h.product("alt+w  workspaces", "m", "move-workspace-to-monitor next");
        h.product("panes  cmd+p", "n", "a new pane");
        h.product("", "alt+f", "fullscreen");
        h
    }

    #[test]
    fn topic_and_keys_lines_come_from_the_table() {
        let help = sample();
        let tail = h("alt+/", "keys");
        let line = topic_line(
            &help,
            &[
                ("alt+w", "alt+w  workspaces"),
                ("cmd+p", "panes  cmd+p"),
                ("alt+z", "no such topic"),
            ],
            80,
            Some(&tail),
            0,
        );
        assert_eq!(line.text, "alt+w workspaces  cmd+p panes  alt+/ keys");
        let keys = keys_line(
            &help,
            "alt+w  workspaces",
            &["", "next"],
            80,
            Some(&h("Esc", "back")),
            0,
        );
        assert_eq!(
            keys.text,
            "h previous workspace  l next  m move-workspace-to-monitor next  Esc back"
        );
        let other = keys_line(&help, "other", &[], 80, None, 0);
        assert_eq!(other.text, "alt+f fullscreen");
        let narrow = keys_line(&help, "alt+w  workspaces", &[], 30, None, 0);
        assert!(narrow.pages > 1);
        assert!(width(&narrow.text) <= 30);
    }
}
