//! Topics and the help view's navigation: the drill-down every product's
//! full help follows (Kludge's `?` modal is the model). The help opens on
//! **Here** (the keys of the place you are in), the topics are listed with
//! their counts, `next_topic` / `prev_topic` switch topic, `down` / `up`
//! move, typed text filters across every topic, and `Esc` clears the
//! filter before it closes. Pure data in, data out: the product draws it.

use crate::{Help, Row, Section, matches};

/// The topic of the Type section's rows that have no group.
pub const TOPIC_TYPE: &str = "Type";
/// The topic of the shared section's rows that have no group.
pub const TOPIC_SHARED: &str = "Shared";
/// The topic of the product's rows that have no group.
pub const TOPIC_OTHER: &str = "other";

/// The topic a row is listed under: its group, or, with none, its
/// section's ([`TOPIC_TYPE`], [`TOPIC_SHARED`], [`TOPIC_OTHER`]).
pub fn topic_of(row: &Row) -> &str {
    if !row.group.is_empty() {
        return &row.group;
    }
    match row.section {
        Section::Type => TOPIC_TYPE,
        Section::Shared => TOPIC_SHARED,
        Section::Product => TOPIC_OTHER,
    }
}

/// One topic of a help: what to pass to [`Help::topic_rows`] (`name`),
/// what to show (`title`: `Here: <name>` for the Here topic) and how many
/// rows it has (or, while filtering, how many of them match).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Topic {
    pub name: String,
    pub title: String,
    pub count: usize,
    /// The Here topic: the same rows as the topic `name`, listed first.
    pub here: bool,
}

impl Help {
    /// The topics in a stable order: `Here: <here>` first when `here`
    /// names a topic with rows, then every topic in table order (section
    /// order; within a section, groups as they first appear).
    pub fn topics(&self, here: Option<&str>) -> Vec<Topic> {
        let mut out: Vec<Topic> = Vec::new();
        for r in self.rows() {
            let t = topic_of(r);
            match out.iter_mut().find(|x| x.name == t) {
                Some(x) => x.count += 1,
                None => out.push(Topic {
                    name: t.to_string(),
                    title: t.to_string(),
                    count: 1,
                    here: false,
                }),
            }
        }
        if let Some(h) = here
            && let Some(count) = out.iter().find(|x| x.name == h).map(|x| x.count)
        {
            out.insert(
                0,
                Topic {
                    name: h.to_string(),
                    title: format!("Here: {h}"),
                    count,
                    here: true,
                },
            );
        }
        out
    }

    /// The rows of the topic `name` (see [`topic_of`]), in table order.
    pub fn topic_rows(&self, name: &str) -> Vec<&Row> {
        self.rows()
            .into_iter()
            .filter(|r| topic_of(r) == name)
            .collect()
    }

    /// Whether `row` holds every word of `query`, as [`Help::filter`]
    /// reads it (section title, group, keys, text).
    pub fn row_matches(&self, row: &Row, query: &str) -> bool {
        let hay = format!(
            "{} {} {} {}",
            self.title(row.section),
            row.group,
            row.keys,
            row.what
        );
        matches(&hay, query)
    }
}

/// What `Esc` did: cleared the filter, or (with none) closes the help.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Escape {
    Cleared,
    Closed,
}

/// A row as the help view shows it, with the topic it belongs to (never
/// the Here topic: a filter hit is named by its own topic).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit<'a> {
    pub topic: String,
    pub row: &'a Row,
}

/// What the help view shows now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Visible<'a> {
    /// Every topic, Here first; `count` is the topic's rows, or its hits
    /// while a filter is typed.
    pub topics: Vec<Topic>,
    /// The selected topic's index in `topics`; `None` while a filter is
    /// typed (the hits span every topic) or when there are no topics.
    pub topic: Option<usize>,
    /// The selected topic's rows, or every topic's hits in table order.
    pub rows: Vec<Hit<'a>>,
    /// The selected row's index in `rows` (0 when `rows` is empty).
    pub row: usize,
}

/// The help view's state, the same in every product: which topic, which
/// row, what is typed. Embed one in the view and feed it keys; the
/// product chooses the keys (Kludge: `h`/`l`, Left/Right, Tab switch
/// topic, `j`/`k` move, `/` then text filters, Esc clears then closes).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HelpNav {
    /// The topic Here stands for (the place the help was opened from).
    pub here: Option<String>,
    /// The selected topic, an index into [`Help::topics`] with `here`.
    pub topic: usize,
    /// The selected row, an index into the rows shown.
    pub row: usize,
    /// The filter typed so far.
    pub filter: String,
}

impl HelpNav {
    /// A help opened on `here` (the first topic, Here when it has rows).
    pub fn new(here: Option<&str>) -> Self {
        Self {
            here: here.map(str::to_string),
            ..Self::default()
        }
    }

    /// The topics, Here first (see [`Help::topics`]).
    pub fn topics(&self, help: &Help) -> Vec<Topic> {
        help.topics(self.here.as_deref())
    }

    /// The next topic, wrapping; clears the filter (its hits span every
    /// topic, so a topic means nothing until it is gone) and keeps the
    /// row index, clamped to the new topic.
    pub fn next_topic(&mut self, help: &Help) {
        self.shift_topic(help, 1);
    }

    /// The previous topic, wrapping; as [`HelpNav::next_topic`].
    pub fn prev_topic(&mut self, help: &Help) {
        self.shift_topic(help, -1);
    }

    /// Select the topic called `name` (a [`Topic::name`]; the Here topic
    /// only by being first) and clear the filter; false, nothing
    /// changed, when there is none.
    pub fn select_topic(&mut self, help: &Help, name: &str) -> bool {
        let Some(i) = self
            .topics(help)
            .iter()
            .position(|t| t.name == name && !t.here)
        else {
            return false;
        };
        self.filter.clear();
        self.topic = i;
        self.clamp_row(help);
        true
    }

    fn shift_topic(&mut self, help: &Help, by: isize) {
        self.filter.clear();
        let n = self.topics(help).len();
        if n == 0 {
            self.topic = 0;
            self.row = 0;
            return;
        }
        let at = self.topic.min(n - 1) as isize;
        self.topic = (at + by).rem_euclid(n as isize) as usize;
        self.clamp_row(help);
    }

    fn clamp_row(&mut self, help: &Help) {
        let n = self.visible(help).rows.len();
        self.row = self.row.min(n.saturating_sub(1));
    }

    /// Down `n` rows, stopping at the last.
    pub fn down(&mut self, help: &Help, n: usize) {
        self.row = self.row.saturating_add(n);
        self.clamp_row(help);
    }

    /// Up `n` rows, stopping at the first.
    pub fn up(&mut self, n: usize) {
        self.row = self.row.saturating_sub(n);
    }

    /// Down a page of `page` rows (at least one).
    pub fn page_down(&mut self, help: &Help, page: usize) {
        self.down(help, page.max(1));
    }

    /// Up a page of `page` rows (at least one).
    pub fn page_up(&mut self, page: usize) {
        self.up(page.max(1));
    }

    /// The first row.
    pub fn first(&mut self) {
        self.row = 0;
    }

    /// The last row.
    pub fn last(&mut self, help: &Help) {
        self.row = usize::MAX;
        self.clamp_row(help);
    }

    /// A typed character: more filter, back to the first hit. Control
    /// characters are ignored.
    pub fn type_char(&mut self, c: char) {
        if c.is_control() {
            return;
        }
        self.filter.push(c);
        self.row = 0;
    }

    /// Pasted text: its first line, as typed characters.
    pub fn type_str(&mut self, s: &str) {
        for c in s.lines().next().unwrap_or_default().chars() {
            self.type_char(c);
        }
    }

    /// Backspace: the filter's last character goes.
    pub fn backspace(&mut self) {
        if self.filter.pop().is_some() {
            self.row = 0;
        }
    }

    /// Esc: clear the filter if there is one, else close.
    pub fn clear_or_close(&mut self) -> Escape {
        if self.filter.trim().is_empty() {
            self.filter.clear();
            return Escape::Closed;
        }
        self.filter.clear();
        self.row = 0;
        Escape::Cleared
    }

    /// Whether a filter is typed (spaces alone filter nothing).
    pub fn filtering(&self) -> bool {
        !self.filter.trim().is_empty()
    }

    /// What to show: the topics with their counts, and the selected
    /// topic's rows - or, with a filter typed, the hits of every topic,
    /// each named by its topic.
    pub fn visible<'a>(&self, help: &'a Help) -> Visible<'a> {
        let mut topics = self.topics(help);
        let (topic, rows) = if self.filtering() {
            let hits: Vec<Hit<'a>> = help
                .rows()
                .into_iter()
                .filter(|r| help.row_matches(r, &self.filter))
                .map(|r| Hit {
                    topic: topic_of(r).to_string(),
                    row: r,
                })
                .collect();
            for t in &mut topics {
                t.count = hits.iter().filter(|h| h.topic == t.name).count();
            }
            (None, hits)
        } else if topics.is_empty() {
            (None, Vec::new())
        } else {
            let i = self.topic.min(topics.len() - 1);
            let name = topics[i].name.clone();
            let rows = help
                .topic_rows(&name)
                .into_iter()
                .map(|r| Hit {
                    topic: name.clone(),
                    row: r,
                })
                .collect();
            (Some(i), rows)
        };
        let row = self.row.min(rows.len().saturating_sub(1));
        Visible {
            topics,
            topic,
            rows,
            row,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Common;

    fn sample() -> Help {
        let mut h = Help::new("Demo", "alt");
        h.product("alt+w  workspaces", "h", "previous workspace");
        h.shared(
            Common::Focus,
            "window",
            &["alt+h", "alt+j", "alt+k", "alt+l"],
        );
        h.typed("alt+o /", "search windows and keys");
        h.product("", "alt+f", "fullscreen");
        h.shared(Common::Help, "", &["alt+/"]);
        h.product("alt+w  workspaces", "l", "next workspace");
        h.product("alt+m  move", "1-9", "move window to workspace 1-9");
        h.product("", "alt+q", "close window");
        h
    }

    fn names(t: &[Topic]) -> Vec<(&str, usize)> {
        t.iter().map(|t| (t.title.as_str(), t.count)).collect()
    }

    #[test]
    fn topics_come_in_table_order_with_the_other_bucket() {
        let h = sample();
        assert_eq!(
            names(&h.topics(None)),
            vec![
                ("Type", 1),
                ("Shared", 2),
                ("alt+w  workspaces", 2),
                ("other", 2),
                ("alt+m  move", 1),
            ]
        );
        let keys: Vec<&str> = h
            .topic_rows(TOPIC_OTHER)
            .iter()
            .map(|r| r.keys.as_str())
            .collect();
        assert_eq!(keys, vec!["alt+f", "alt+q"]);
        assert!(h.topic_rows("no such topic").is_empty());
    }

    #[test]
    fn here_comes_first_and_only_when_it_has_rows() {
        let h = sample();
        let t = h.topics(Some("alt+m  move"));
        assert_eq!(t[0].title, "Here: alt+m  move");
        assert_eq!(t[0].name, "alt+m  move");
        assert!(t[0].here);
        assert_eq!(t[0].count, 1);
        assert_eq!(t.len(), 6);
        // The topic stays in its own place too.
        assert_eq!(t.iter().filter(|x| x.name == "alt+m  move").count(), 2);
        assert_eq!(h.topics(Some("nowhere")), h.topics(None));
        assert!(Help::new("X", "").topics(Some("a")).is_empty());
    }

    #[test]
    fn the_nav_opens_on_here_and_wraps_between_topics() {
        let h = sample();
        let mut nav = HelpNav::new(Some("alt+w  workspaces"));
        let v = nav.visible(&h);
        assert_eq!(v.topic, Some(0));
        assert_eq!(v.topics[0].title, "Here: alt+w  workspaces");
        let keys: Vec<&str> = v.rows.iter().map(|r| r.row.keys.as_str()).collect();
        assert_eq!(keys, vec!["h", "l"]);
        assert!(v.rows.iter().all(|r| r.topic == "alt+w  workspaces"));
        nav.prev_topic(&h);
        assert_eq!(nav.visible(&h).topic, Some(5), "wraps to the last");
        assert_eq!(nav.visible(&h).topics[5].name, "alt+m  move");
        nav.next_topic(&h);
        nav.next_topic(&h);
        assert_eq!(nav.visible(&h).topics[1].name, "Type");
        assert_eq!(nav.visible(&h).topic, Some(1));
        assert!(nav.select_topic(&h, "other"));
        assert_eq!(nav.visible(&h).topic, Some(4));
        assert!(!nav.select_topic(&h, "nowhere"));
        assert_eq!(nav.visible(&h).topic, Some(4));
        // No Here: the first topic is Type.
        let nav = HelpNav::new(None);
        assert_eq!(nav.visible(&h).topics[0].name, "Type");
    }

    #[test]
    fn the_row_clamps_when_the_topic_changes() {
        let h = sample();
        let mut nav = HelpNav::new(None);
        assert!(nav.select_topic(&h, "Shared"));
        nav.down(&h, 1);
        assert_eq!(nav.row, 1);
        nav.down(&h, 10);
        assert_eq!(nav.row, 1, "stops at the last row");
        nav.next_topic(&h); // workspaces: 2 rows
        assert_eq!(nav.row, 1);
        nav.prev_topic(&h);
        nav.prev_topic(&h); // Type: 1 row
        assert_eq!(nav.row, 0);
        nav.up(3);
        assert_eq!(nav.row, 0);
        assert!(nav.select_topic(&h, "other"));
        nav.last(&h);
        assert_eq!(nav.row, 1);
        nav.page_up(0);
        assert_eq!(nav.row, 0);
        nav.page_down(&h, 5);
        assert_eq!(nav.row, 1);
        nav.first();
        assert_eq!(nav.row, 0);
        // Rows the help no longer has: the view clamps too.
        nav.row = 40;
        assert_eq!(nav.visible(&h).row, 1);
    }

    #[test]
    fn filter_hits_span_topics_and_name_their_topic() {
        let h = sample();
        let mut nav = HelpNav::new(Some("alt+w  workspaces"));
        nav.next_topic(&h);
        nav.down(&h, 5);
        nav.type_str("window\nignored");
        assert_eq!(nav.filter, "window");
        assert_eq!(nav.row, 0, "a filter starts on its first hit");
        let v = nav.visible(&h);
        assert_eq!(v.topic, None);
        let hits: Vec<(&str, &str)> = v
            .rows
            .iter()
            .map(|r| (r.topic.as_str(), r.row.keys.as_str()))
            .collect();
        assert_eq!(
            hits,
            vec![
                ("Type", "alt+o /"),
                ("Shared", "alt+h/j/k/l"),
                ("other", "alt+q"),
                ("alt+m  move", "1-9"),
            ]
        );
        assert_eq!(
            names(&v.topics),
            vec![
                ("Here: alt+w  workspaces", 0),
                ("Type", 1),
                ("Shared", 1),
                ("alt+w  workspaces", 0),
                ("other", 1),
                ("alt+m  move", 1),
            ]
        );
        nav.down(&h, 2);
        assert_eq!(nav.row, 2);
        nav.type_char('\u{7}');
        assert_eq!(nav.filter, "window", "control characters are not text");
        nav.backspace();
        assert_eq!(nav.filter, "windo");
        assert_eq!(nav.row, 0);
        // A word that matches nothing: nothing shown, row 0.
        nav.type_str("zzz");
        let v = nav.visible(&h);
        assert!(v.rows.is_empty());
        assert_eq!(v.row, 0);
        // Switching topic drops the filter.
        nav.next_topic(&h);
        assert!(nav.filter.is_empty());
        assert_eq!(nav.visible(&h).topic, Some(2));
    }

    #[test]
    fn esc_clears_then_closes() {
        let h = sample();
        let mut nav = HelpNav::new(None);
        assert_eq!(nav.clear_or_close(), Escape::Closed);
        nav.type_str("next");
        assert!(nav.filtering());
        assert_eq!(nav.visible(&h).rows.len(), 1);
        assert_eq!(nav.clear_or_close(), Escape::Cleared);
        assert!(nav.filter.is_empty());
        assert_eq!(nav.visible(&h).topic, Some(0));
        assert_eq!(nav.clear_or_close(), Escape::Closed);
        // Spaces alone are no filter: Esc closes.
        nav.type_str("  ");
        assert!(!nav.filtering());
        assert_eq!(nav.clear_or_close(), Escape::Closed);
    }

    #[test]
    fn an_empty_help_has_nothing_to_select() {
        let h = Help::new("X", "");
        let mut nav = HelpNav::new(Some("a"));
        nav.next_topic(&h);
        nav.down(&h, 3);
        nav.last(&h);
        let v = nav.visible(&h);
        assert!(v.topics.is_empty());
        assert_eq!(v.topic, None);
        assert!(v.rows.is_empty());
        assert_eq!(v.row, 0);
    }
}
