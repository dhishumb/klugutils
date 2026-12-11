//! One layout for every klugutils product's key help
//! (docs/plans/help-across-products.md).
//!
//! A product builds a [`Help`] from its own binding and command tables when
//! the help opens, so the help cannot drift from the keys. The sections
//! always come out in the same order ([`Section::ORDER`]):
//!
//! 1. **Type**: the things you can type into (a palette, a command line, a
//!    search), first, because they are the hardest to discover.
//! 2. **Shared keys**: the keys every product has, worded once here
//!    ([`Common`]); only the leader differs between products.
//! 3. **The product's keys**: everything else, grouped (a mode, a screen).
//!
//! [`Help::filter`] keeps the rows whose words contain every word typed,
//! so each product's help narrows as you type. [`Help::render`] is the
//! plain-text picture: what a terminal product draws, and what the tests
//! and the docs compare against.
//!
//! # The drill-down every product follows (Kludge's, shared)
//!
//! 1. **Level 0, the hint**: one line, never wrapped, ending in the help
//!    key (`? keys`): [`one_line`]; a product with prefix keys shows its
//!    topics there ([`topic_line`]: `p panes  t tabs  ? keys`).
//! 2. **Level 1, topics**: [`Help::topics`], Here first, then Type,
//!    Shared and the product's groups ([`topic_of`]: a row with no group
//!    is under `other`).
//! 3. **Level 2, a topic's keys**: [`Help::topic_rows`], or as a line,
//!    [`keys_line`]; what does not fit pages (`... 1/3`), never cut.
//! 4. **The full help** opens on Here, topics with counts, a filter
//!    across every topic: [`HelpNav`] (Esc clears, then closes).
//! 5. **Everything comes from the product's key table**: no hand-written
//!    key strings in footers; `<product> keys [--json|--tsv] [query]`
//!    prints the same table ([`Help::to_json`], [`Help::to_tsv`]).

mod export;
mod hint;
mod nav;

pub use export::{SCHEMA, json_string};
pub use hint::{
    Hint, HintLine, MORE, SEP, keys_line, one_line, short_word, topic_line, topic_word,
};
pub use nav::{
    Escape, HelpNav, Hit, TOPIC_OTHER, TOPIC_SHARED, TOPIC_TYPE, Topic, Visible, topic_of,
};

/// A help section, in the order every product shows them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Section {
    /// What you can type into: palettes, command lines, searches.
    Type,
    /// The keys every product has, worded by [`Common`].
    Shared,
    /// The product's own keys.
    Product,
}

impl Section {
    /// The one order, in every product.
    pub const ORDER: [Section; 3] = [Section::Type, Section::Shared, Section::Product];
}

/// A key every product has, with its wording kept here so it reads the same
/// everywhere. The noun is the product's thing (`window`, `pane`, `tab`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Common {
    /// This help.
    Help,
    /// A palette or command line.
    Palette,
    /// A search.
    Search,
    /// Focus in a direction.
    Focus,
    /// Move in a direction.
    Move,
    /// Resize.
    Resize,
    /// Go to 1-9.
    Number,
    /// Next / previous.
    NextPrev,
    /// Fullscreen.
    Fullscreen,
    /// Close.
    Close,
    /// Quit.
    Quit,
}

impl Common {
    /// Every common key, in the order the shared section lists them.
    pub const ALL: [Common; 11] = [
        Common::Help,
        Common::Palette,
        Common::Search,
        Common::Focus,
        Common::Move,
        Common::Resize,
        Common::Number,
        Common::NextPrev,
        Common::Fullscreen,
        Common::Close,
        Common::Quit,
    ];

    /// The wording, with `noun` (may be empty) where the product's thing goes.
    pub fn what(self, noun: &str) -> String {
        let s = match self {
            Common::Help => "this help (type to filter)".to_string(),
            Common::Palette => format!("type a command {noun}"),
            Common::Search => format!("search {noun}"),
            Common::Focus => format!("focus {noun} left / down / up / right"),
            Common::Move => format!("move {noun} left / down / up / right"),
            Common::Resize => format!("resize {noun}"),
            Common::Number => format!("go to {noun} 1-9"),
            Common::NextPrev => format!("next / previous {noun}"),
            Common::Fullscreen => format!("fullscreen {noun}"),
            Common::Close => format!("close {noun}"),
            Common::Quit => "quit".to_string(),
        };
        s.split_whitespace().collect::<Vec<_>>().join(" ")
    }
}

/// One row: the keys and what they do, in a section and an optional group
/// (a mode, a screen) within it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub section: Section,
    pub group: String,
    pub keys: String,
    pub what: String,
}

/// A line of the laid-out help.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    /// A section title.
    Heading(String),
    /// A group within a section.
    Group(String),
    /// A row; `nested` when it sits under a group.
    Key {
        keys: String,
        what: String,
        nested: bool,
    },
}

/// A product's help: rows in [`Section::ORDER`], whatever order they were
/// added in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Help {
    /// The product's name as the third section's title shows it (`Tatami`).
    pub product: String,
    /// The leader as the shared section's title shows it (`alt`, `cmd`,
    /// `Space`); empty for a product without one.
    pub leader: String,
    rows: Vec<Row>,
}

/// Widest key column [`Help::render`] lines descriptions up at.
const KEY_COL_MAX: usize = 22;

impl Help {
    pub fn new(product: &str, leader: &str) -> Self {
        Self {
            product: product.to_string(),
            leader: leader.to_string(),
            rows: Vec::new(),
        }
    }

    pub fn push(&mut self, row: Row) {
        self.rows.push(row);
    }

    /// A row of the Type section.
    pub fn typed(&mut self, keys: &str, what: &str) {
        self.add(Section::Type, "", keys, what);
    }

    /// A shared key in [`Common`]'s wording; `keys` are folded by
    /// [`join_keys`]. No keys, no row.
    pub fn shared<S: AsRef<str>>(&mut self, common: Common, noun: &str, keys: &[S]) {
        if keys.is_empty() {
            return;
        }
        self.add(Section::Shared, "", &join_keys(keys), &common.what(noun));
    }

    /// A row of the product's own section, under `group` (may be empty).
    pub fn product(&mut self, group: &str, keys: &str, what: &str) {
        self.add(Section::Product, group, keys, what);
    }

    fn add(&mut self, section: Section, group: &str, keys: &str, what: &str) {
        self.rows.push(Row {
            section,
            group: group.to_string(),
            keys: keys.to_string(),
            what: what.to_string(),
        });
    }

    /// The rows in section order; within a section, groups in the order
    /// they first appear and rows in the order they were added.
    pub fn rows(&self) -> Vec<&Row> {
        let mut out = Vec::with_capacity(self.rows.len());
        for s in Section::ORDER {
            let mut groups: Vec<&str> = Vec::new();
            for r in self.rows.iter().filter(|r| r.section == s) {
                if !groups.contains(&r.group.as_str()) {
                    groups.push(&r.group);
                }
            }
            for g in groups {
                out.extend(self.rows.iter().filter(|r| r.section == s && r.group == g));
            }
        }
        out
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// The sections that have rows, in order.
    pub fn sections(&self) -> Vec<Section> {
        Section::ORDER
            .into_iter()
            .filter(|s| self.rows.iter().any(|r| r.section == *s))
            .collect()
    }

    /// A section's title.
    pub fn title(&self, s: Section) -> String {
        match s {
            Section::Type => "Type".to_string(),
            Section::Shared if self.leader.is_empty() => "Shared keys".to_string(),
            Section::Shared => format!("Shared keys (leader: {})", self.leader),
            Section::Product => format!("{} keys", self.product),
        }
    }

    /// The rows whose section title, group, keys or text hold every word of
    /// `query` (any case). An empty query keeps everything.
    pub fn filter(&self, query: &str) -> Help {
        let rows = self
            .rows
            .iter()
            .filter(|r| self.row_matches(r, query))
            .cloned()
            .collect();
        Help {
            product: self.product.clone(),
            leader: self.leader.clone(),
            rows,
        }
    }

    /// The help laid out: each section's title, then its groups and rows.
    pub fn lines(&self) -> Vec<Line> {
        let mut out = Vec::new();
        let mut at: Option<(Section, &str)> = None;
        for r in self.rows() {
            if at.map(|a| a.0) != Some(r.section) {
                out.push(Line::Heading(self.title(r.section)));
                at = Some((r.section, ""));
            }
            if at.map(|a| a.1) != Some(r.group.as_str()) {
                if !r.group.is_empty() {
                    out.push(Line::Group(r.group.clone()));
                }
                at = Some((r.section, &r.group));
            }
            out.push(Line::Key {
                keys: r.keys.clone(),
                what: r.what.clone(),
                nested: !r.group.is_empty(),
            });
        }
        out
    }

    /// The key column's width for [`Help::render`] (indent included).
    pub fn key_column(&self) -> usize {
        self.lines()
            .iter()
            .filter_map(|l| match l {
                Line::Key { keys, nested, .. } => Some(indent(*nested) + width(keys)),
                _ => None,
            })
            .max()
            .unwrap_or(0)
            .min(KEY_COL_MAX + 4)
    }

    /// The plain-text picture, at most `width` characters a line (text is
    /// cut with `...`): titles flush left, groups indented two, rows two
    /// (four under a group) with their text lined up.
    pub fn render(&self, width_max: usize) -> String {
        let col = self.key_column();
        let mut out = String::new();
        for l in self.lines() {
            let line = match l {
                Line::Heading(t) => t,
                Line::Group(g) => format!("  {g}"),
                Line::Key { keys, what, nested } => {
                    let pad = indent(nested);
                    let used = pad + width(&keys);
                    let gap = col.saturating_sub(used) + 2;
                    format!("{}{keys}{}{what}", " ".repeat(pad), " ".repeat(gap))
                }
            };
            out.push_str(cut(&line, width_max).trim_end());
            out.push('\n');
        }
        out
    }

    /// Whether some row's keys, expanded by [`expand_keys`], include `key`
    /// exactly. What a test asks of every binding in a product's table.
    pub fn covers(&self, key: &str) -> bool {
        self.rows
            .iter()
            .any(|r| expand_keys(&r.keys).iter().any(|k| k == key))
    }
}

fn indent(nested: bool) -> usize {
    if nested { 4 } else { 2 }
}

fn width(s: &str) -> usize {
    s.chars().count()
}

fn cut(s: &str, max: usize) -> String {
    if width(s) <= max {
        return s.to_string();
    }
    let mut t: String = s.chars().take(max.saturating_sub(3)).collect();
    t.push_str("...");
    t
}

/// Every whitespace-separated word of `query` occurs in `hay`, ignoring
/// case. An empty query matches.
pub fn matches(hay: &str, query: &str) -> bool {
    let hay = hay.to_lowercase();
    query
        .to_lowercase()
        .split_whitespace()
        .all(|w| hay.contains(w))
}

/// Where a key splits into the part a fold keeps (`alt+shift+`) and the key
/// itself (`h`): after the last `+` or space that is not the last character.
fn split_key(k: &str) -> (&str, &str) {
    let body = match k.char_indices().last() {
        Some((i, _)) => &k[..i],
        None => return ("", k),
    };
    match body.rfind(['+', ' ']) {
        Some(i) => k.split_at(i + 1),
        None => ("", k),
    }
}

/// Several keys for one row, folded: one shared prefix and the keys after
/// it (`alt+h/j/k/l`, `alt+1-9` for a run of three digits or more);
/// alternatives that do not share one are listed (`cmd+?, F1`).
/// [`expand_keys`] reads it back: a fold that would not (`+` and `=` as
/// `+/=`, read as `+` and `+=`) is listed instead.
pub fn join_keys<S: AsRef<str>>(keys: &[S]) -> String {
    let keys: Vec<&str> = keys.iter().map(AsRef::as_ref).collect();
    let folded = fold_keys(&keys);
    if expand_keys(&folded) == keys {
        folded
    } else {
        either(&keys)
    }
}

fn fold_keys(keys: &[&str]) -> String {
    match keys {
        [] => return String::new(),
        [one] => return one.to_string(),
        _ => {}
    }
    let parts: Vec<(&str, &str)> = keys.iter().map(|k| split_key(k)).collect();
    let prefix = parts[0].0;
    let foldable = parts
        .iter()
        .all(|(p, s)| *p == prefix && !s.is_empty() && !s.contains(['/', ',', ' ']) && *s != "-");
    if !foldable {
        return either(keys);
    }
    let digits: Option<Vec<u32>> = parts
        .iter()
        .map(|(_, s)| {
            let mut c = s.chars();
            match (c.next().and_then(|d| d.to_digit(10)), c.next()) {
                (Some(d), None) => Some(d),
                _ => None,
            }
        })
        .collect();
    if let Some(d) = digits
        && d.len() >= 3
        && d.windows(2).all(|w| w[1] == w[0] + 1)
    {
        return format!("{prefix}{}-{}", d[0], d[d.len() - 1]);
    }
    let tail: Vec<&str> = parts.iter().map(|(_, s)| *s).collect();
    format!("{prefix}{}", tail.join("/"))
}

/// Alternatives, listed: `cmd+?, cmd+/`.
pub fn either<S: AsRef<str>>(keys: &[S]) -> String {
    keys.iter()
        .map(AsRef::as_ref)
        .collect::<Vec<_>>()
        .join(", ")
}

/// The keys a row's text stands for, the inverse of [`join_keys`]:
/// `alt+h/j/k/l` is four keys, `alt+1-9` nine, `a, b` two.
pub fn expand_keys(keys: &str) -> Vec<String> {
    let mut out = Vec::new();
    for piece in keys.split(", ") {
        let (prefix, suffix) = split_key(piece);
        let b = suffix.as_bytes();
        if b.len() == 3 && b[1] == b'-' && b[0].is_ascii_digit() && b[2].is_ascii_digit() {
            for d in b[0]..=b[2] {
                out.push(format!("{prefix}{}", d as char));
            }
        } else if suffix.len() > 1 && suffix.contains('/') {
            out.extend(suffix.split('/').map(|s| format!("{prefix}{s}")));
        } else {
            out.push(piece.to_string());
        }
    }
    out
}

#[cfg(test)]
mod tests;
