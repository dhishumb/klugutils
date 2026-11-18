//! Big lists (3.32.0, plan `docs/plans/pluck-big-lists.md`): "can you
//! try it with s3 and other github loading a lot of data? i think we
//! should so lazy laods if possible and use search to effectively show
//! data" (the user).
//!
//! A level of 70,000 S3 keys took 116 ms a frame with nothing typed: every
//! row was laid out every frame, and the level's rows were built afresh on
//! every call (twice a frame, again in the footer and the key handlers),
//! each time filtering the whole level.
//!
//! - **Built once per change** (`RowsCache`): a level whose source says
//!   when its rows change (`Source::rows_gen`) keeps them, keyed on the
//!   view (the source, the section, the trail), the mode, the typed text
//!   and that number. The level's unfiltered rows are kept beside the
//!   last filtered ones, so clearing the search is instant.
//! - **Drawn on screen only**: `draw_list` lays out the rows in view
//!   (`ScrollArea::show_rows`, every row `ROW_HEIGHT`), and the key
//!   column is measured once per list (`key_sample`).
//! - **Filtered on a worker when big**: typed text over more than
//!   `BIG_LEVEL` entries (`Source::search_size`) is handed to a worker
//!   (`Source::filter_job`, `frames::OneRun`) `FILTER_PAUSE` after the
//!   last key; what showed stays meanwhile, the footer says `searching
//!   N…`, and a newer text stops the one running.

use std::ops::Deref;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::{Mode, Row, View};

/// Typed text over more entries than this is filtered on a worker.
/// Measured (release, `the_big_level_filters_on_the_frame_in_a_few_ms`):
/// per 1,000 entries Kludge's S3 text filter takes about 0.06 ms, Repos'
/// path search 0.05 ms, and an S3 wildcard 0.3 ms (it builds a row for
/// each of its hits; 4.6 ms for 10,000 on a busy Mac). At 5,000 the
/// slowest is about 1.5 to 2.5 ms, done once per typed change: no
/// stutter, and no 60 ms wait for a list that small.
pub(super) const BIG_LEVEL: usize = 5_000;
/// A big level's filter starts this long after the last key.
pub(super) const FILTER_PAUSE: Duration = Duration::from_millis(60);
/// The key column is measured over at most this many rows: those with
/// the longest keys (by characters).
pub(super) const KEY_SAMPLE: usize = 64;

/// Numbers each list built, so what is measured from one (the key
/// column) is known to be for it.
static SERIAL: AtomicU64 = AtomicU64::new(1);

/// A level's rows, shared (a frame, the key handlers and the footer read
/// the same list).
#[derive(Clone, Debug)]
pub(crate) struct Rows {
    list: Arc<Vec<Row>>,
    serial: u64,
}

impl Rows {
    pub(super) fn new(list: Vec<Row>) -> Rows {
        Rows {
            list: Arc::new(list),
            serial: SERIAL.fetch_add(1, Ordering::Relaxed),
        }
    }

    /// Which list this is (each build its own).
    pub(super) fn serial(&self) -> u64 {
        self.serial
    }
}

impl Default for Rows {
    fn default() -> Rows {
        Rows::new(Vec::new())
    }
}

impl Deref for Rows {
    type Target = [Row];

    fn deref(&self) -> &[Row] {
        &self.list
    }
}

/// What a level's rows depend on.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct RowsKey {
    pub view: View,
    pub mode: Mode,
    pub query: String,
    /// The source's `rows_gen` for the level.
    pub stamp: u64,
}

impl RowsKey {
    /// The same level (the text or the data aside).
    pub(super) fn same_level(&self, o: &RowsKey) -> bool {
        self.view == o.view && self.mode == o.mode
    }
}

/// The level's last rows, and its unfiltered ones.
#[derive(Default)]
pub(super) struct RowsCache {
    last: Option<(RowsKey, Rows)>,
    base: Option<(RowsKey, Rows)>,
    /// Lists built (on the frame or a worker), for the tests.
    pub built: usize,
}

impl RowsCache {
    pub(super) fn get(&self, key: &RowsKey) -> Option<Rows> {
        [&self.last, &self.base]
            .into_iter()
            .flatten()
            .find(|(k, _)| k == key)
            .map(|(_, r)| r.clone())
    }

    /// The rows shown last, when they are of `key`'s level.
    pub(super) fn shown(&self, key: &RowsKey) -> Option<Rows> {
        self.last
            .as_ref()
            .filter(|(k, _)| k.same_level(key))
            .map(|(_, r)| r.clone())
    }

    pub(super) fn put(&mut self, key: RowsKey, rows: Rows) {
        if key.query.is_empty() {
            self.base = Some((key.clone(), rows.clone()));
        }
        self.last = Some((key, rows));
    }
}

/// A big level's text waiting for, or on, a worker.
pub(super) struct Want {
    pub key: RowsKey,
    /// When the text (or the data) last changed.
    pub since: Instant,
    /// How many entries it searches.
    pub size: usize,
}

/// The keys the key column is measured over: every leaf node with a hint
/// (dim notes aside), or, past `KEY_SAMPLE`, the `KEY_SAMPLE` longest.
pub(super) fn key_sample(items: &[Row]) -> Vec<&str> {
    let mut keys: Vec<&str> = items
        .iter()
        .filter_map(|r| match r {
            Row::Node {
                text,
                hint,
                child: None,
                dim: false,
                ..
            } if !hint.is_empty() => Some(text.as_str()),
            _ => None,
        })
        .collect();
    if keys.len() > KEY_SAMPLE {
        keys.select_nth_unstable_by_key(KEY_SAMPLE - 1, |t| std::cmp::Reverse(t.chars().count()));
        keys.truncate(KEY_SAMPLE);
    }
    keys
}

/// `n` with a comma every three digits (`70,000`).
pub(super) fn grouped(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::SourceId;

    fn leaf(text: &str, hint: &str) -> Row {
        Row::Node {
            source: SourceId::Kludge,
            text: text.into(),
            hint: hint.into(),
            tag: String::new(),
            id: 1,
            child: None,
            dim: false,
        }
    }

    #[test]
    fn the_key_column_is_measured_over_the_longest_keys() {
        let few = vec![leaf("a", "x"), leaf("bbb", ""), leaf("cc", "y")];
        assert_eq!(key_sample(&few), ["a", "cc"], "a key without a hint aside");
        let mut many: Vec<Row> = (0..1000).map(|i| leaf(&"k".repeat(i % 50), "h")).collect();
        many.push(leaf(&"w".repeat(80), "h"));
        let s = key_sample(&many);
        assert_eq!(s.len(), KEY_SAMPLE);
        assert!(s.contains(&"w".repeat(80).as_str()), "the widest is in");
        assert!(s.iter().all(|k| k.len() >= 46), "the 64 longest");
    }

    #[test]
    fn counts_have_commas() {
        assert_eq!(grouped(7), "7");
        assert_eq!(grouped(5_000), "5,000");
        assert_eq!(grouped(70_000), "70,000");
        assert_eq!(grouped(1_234_567), "1,234,567");
    }

    #[test]
    fn the_unfiltered_rows_stay_beside_the_last() {
        let key = |q: &str, stamp| RowsKey {
            view: View::Root,
            mode: Mode::Search,
            query: q.into(),
            stamp,
        };
        let mut c = RowsCache::default();
        c.put(key("", 1), Rows::new(vec![leaf("a", "")]));
        c.put(key("x", 1), Rows::new(Vec::new()));
        assert_eq!(c.get(&key("", 1)).map(|r| r.len()), Some(1));
        assert_eq!(c.get(&key("x", 1)).map(|r| r.len()), Some(0));
        assert!(c.get(&key("", 2)).is_none(), "new data: built again");
        assert_eq!(c.shown(&key("xy", 2)).map(|r| r.len()), Some(0));
    }
}
