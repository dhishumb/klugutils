//! Unreleased: what the Kludge and HTTP trees keep, and for how long
//! (`sources::sweep`).
//!
//! Every level load, search answer, answer source and DB page adds nodes
//! to the arena; a level idled (a reload after `FRESH`, a profile change)
//! or an answer replaced leaves its old nodes unreached. `compact` frees
//! them: it marks what the tree and the source's own fields reach, what
//! the panel holds (`InUse`), and drops every map entry kept under a node
//! that went, all in one step. Ids are never handed out again, so an id
//! held anywhere else can only miss (`Arena`), never name another row.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use super::{
    ASK_ID, ERROR_ID, INFO_ID, Item, Kids, KludgeSource, Load, REVEAL_ID, RUN_ID, TYPED_ID,
};
use crate::sources::sweep::{self, InUse};

/// Footer lines kept while nobody takes them (the panel hidden).
const STATUS_KEPT: usize = 20;

impl KludgeSource {
    /// The node a row id held by the panel stands for (a run view's, a
    /// revealed detail's, an error row's, a picker's typed row's).
    pub(in crate::sources) fn held_node(&self, id: u64) -> Option<usize> {
        if id == INFO_ID {
            return None;
        }
        let n = (id & !(ERROR_ID | RUN_ID | REVEAL_ID | ASK_ID | TYPED_ID)) as usize;
        self.nodes.contains(n).then_some(n)
    }

    /// The nodes the tree and this source's fields reach, and what `held`
    /// holds.
    fn reached(&self, held: &InUse) -> HashSet<usize> {
        let mut roots: Vec<usize> = vec![0, self.base, self.check];
        roots.extend(self.picker);
        roots.extend(self.preselect.map(|(n, _)| n));
        roots.extend(self.typed.as_ref().map(|(n, _)| *n));
        roots.extend(self.last_level);
        roots.extend(self.last_answer);
        roots.extend(self.scan.ids.iter().flatten().copied());
        roots.extend(self.edit_send.as_ref().map(|e| e.node));
        roots.extend(held.ids.iter().filter_map(|&id| self.held_node(id)));
        for p in &held.paths {
            let mut at = self.base;
            for &i in p {
                match self.child(at, i) {
                    Some(c) => {
                        roots.push(c);
                        at = c;
                    }
                    None => break,
                }
            }
        }
        // An answer whose run is kept keeps its sources.
        for (q, found) in &self.answers {
            if self.runs.contains_key(&Item::Answer { q: q.clone() }) {
                roots.extend(found.iter().map(|f| f.node));
            }
        }
        let mut narrowed: HashMap<usize, Vec<usize>> = HashMap::new();
        for ((n, _), some) in &self.s3_some {
            if let super::S3Some::Ready(v) = some {
                narrowed.entry(*n).or_default().extend(v);
            }
        }
        sweep::reach(roots, |n, out| {
            let Some(node) = self.nodes.get(n) else {
                return;
            };
            match &node.kids {
                Kids::Static(k) | Kids::Lazy(Load::Ready { kids: k, .. }) => out.extend(k),
                _ => {}
            }
            match &node.item {
                Item::DbMore { table: m }
                | Item::S3More { folder: m }
                | Item::Place { of: m, .. }
                | Item::AsSaved { of: m } => out.push(*m),
                Item::Answer { q } => {
                    out.extend(self.answers.get(q).into_iter().flatten().map(|f| f.node))
                }
                _ => {}
            }
            if let Some(st) = self.queries.get(&n) {
                let hits = st.results.iter().chain(st.parts.values());
                for h in hits {
                    if let Ok(rows) = &h.rows {
                        out.extend(rows.iter().map(|f| f.node));
                    }
                }
            }
            if let Some(d) = self.db.get(&n) {
                out.extend(&d.rows);
                out.extend(d.more);
            }
            if let Some(v) = narrowed.get(&n) {
                out.extend(v);
            }
        })
    }

    /// Free the nodes nothing reaches, and every entry kept under one;
    /// how many nodes went.
    pub(in crate::sources) fn compact_nodes(&mut self, held: &InUse) -> usize {
        let keep = self.reached(held);
        let freed = self.nodes.retain(|n| keep.contains(&n));
        let alive = |n: &usize| keep.contains(n);
        self.queries.retain(|n, st| {
            let k = alive(n);
            if !k && let Some(c) = &st.cancel {
                c.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            k
        });
        let gone: Vec<usize> = self.db.keys().filter(|n| !alive(n)).copied().collect();
        for n in gone {
            self.drop_db(Some(n));
        }
        self.s3_all.retain(|n, _| alive(n));
        self.s3_some.retain(|(n, _), _| alive(n));
        self.s3_narrowed.retain(|c, at| alive(c) && alive(at));
        self.picked.retain(|n, _| alive(n));
        self.stale.retain(|n| alive(n));
        self.link_nodes.retain(|_, n| alive(n));
        self.ask_nodes.retain(|_, n| alive(n));
        let asked: HashSet<String> = self.ask_nodes.keys().cloned().collect();
        let runs = &self.runs;
        self.answers
            .retain(|q, _| asked.contains(q) || runs.contains_key(&Item::Answer { q: q.clone() }));
        let ids: Vec<u64> = self.details.keys().copied().collect();
        for id in ids {
            let mine = id == INFO_ID || self.held_node(id).is_some_and(|n| keep.contains(&n));
            if !(mine || held.holds(id)) {
                self.details.remove(&id);
            }
        }
        if self
            .revealed
            .is_some_and(|id| !held.holds(id) && self.held_node(id).is_none())
        {
            self.revealed = None;
        }
        self.s3_snap.replace(None);
        self.stamp += 1;
        self.compacted = self.nodes.len();
        freed
    }

    /// The hourly sweep: finished runs past their day or the cap; when the
    /// source was not used for a day and the panel holds nothing of it,
    /// every level loaded, detail, query answer, DB page and S3 listing;
    /// then the nodes nothing reaches.
    pub(in crate::sources) fn sweep_at(&mut self, now: Instant, held: &InUse) {
        sweep::prune_runs(
            &mut self.runs,
            now,
            |r| r.since,
            |_, r| {
                let o = super::run::lock(&r.out);
                o.end.is_none() || o.viewing
            },
        );
        if sweep::stale(self.used, now) && held.is_empty() {
            // As an open long after the last one does, and the listings a
            // profile change drops.
            self.reset(Some(Duration::ZERO));
            self.drop_s3();
            self.tokens.clear();
            self.presets.clear();
            self.flows.clear();
            self.picked.clear();
            self.preselect = None;
            self.typed = None;
            self.last_level = None;
        }
        let n = self.status.len();
        if n > STATUS_KEPT {
            self.status.drain(..n - STATUS_KEPT);
        }
        self.compact_nodes(held);
    }

    /// Opening the source: compact once the arena grew by
    /// `COMPACT_SLACK` since the last time.
    pub(in crate::sources) fn compact_if_grown(&mut self, held: &InUse) {
        if self.nodes.len() > self.compacted + sweep::COMPACT_SLACK {
            self.compact_nodes(held);
        }
    }

    /// The values profiles listed go (`VALUES_HOLD` after the panel hid);
    /// their levels list again when next shown.
    pub(in crate::sources) fn forget_env(&mut self) {
        self.unreveal();
        self.env.clear();
        let levels: Vec<usize> = self
            .nodes
            .iter()
            .filter(|(_, n)| {
                matches!(n.item, Item::ProfileEnv { .. })
                    && matches!(n.kids, Kids::Lazy(Load::Ready { .. }))
            })
            .map(|(id, _)| id)
            .collect();
        for n in levels {
            self.nodes[n].kids = Kids::Lazy(Load::Idle);
        }
        self.stamp += 1;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use super::super::run::{Run, RunKind, RunOut};
    use super::super::tests::{fake, loaded, rows_of, settle, texts, waker};
    use super::*;
    use crate::app::Row;
    use crate::sources::{Action, Source};

    const DAY: Duration = sweep::UNUSED;

    /// The S3 folder `logs/` listing `n` keys (the fake's), loaded.
    fn logs(n: usize) -> (KludgeSource, [usize; 4]) {
        let (mut k, f) = fake();
        f.s3.store(true, Ordering::Relaxed);
        f.big.store(n, Ordering::Relaxed);
        let logs = [4, 0, 0, 0];
        for d in 2..=4 {
            rows_of(&mut k, &logs[..d], "");
        }
        (k, logs)
    }

    fn ids(rows: &[Row]) -> Vec<u64> {
        rows.iter()
            .filter_map(|r| match r {
                Row::Node { id, .. } => Some(*id),
                _ => None,
            })
            .collect()
    }

    /// What the panel holds when it shows `rows` at `path`.
    fn held(path: &[usize], rows: &[Row], detail: Option<u64>) -> InUse {
        let mut h = InUse {
            paths: vec![path.to_vec()],
            ..InUse::default()
        };
        h.ids.extend(ids(rows));
        h.ids.extend(detail);
        h
    }

    /// Unreleased: "we should not be holding on for things more than a
    /// day" (the user). Each open a minute after the last lists a level
    /// again (`reset` past `FRESH`), each a node per row; the open's
    /// compaction keeps the arena at what the tree reaches plus
    /// `COMPACT_SLACK`, where it used to grow by the whole listing each
    /// time (10 opens of a 1,000-key folder: 10,000 nodes).
    #[test]
    fn opens_and_searches_leave_the_arena_at_a_fixed_size() {
        let (mut k, logs) = logs(1000);
        let search = [0, 0];
        let bound = 1000 + 200 + sweep::COMPACT_SLACK;
        for i in 0..10 {
            // An open past `FRESH` (as `on_open` a minute on), then the
            // panel's compaction, nothing held: the panel is at the top.
            k.reset(Some(Duration::ZERO));
            Source::compact(&mut k, &InUse::default());
            rows_of(&mut k, &logs, "");
            // A search, answered (each answer its rows' nodes).
            let q = format!("main {i}");
            settle(&mut k, &search, &q, |k| {
                texts(&k.rows_at(&search, 0, &q)) == ["main", "main.py"]
            });
            assert!(
                k.nodes.len() <= bound,
                "open {i}: {} nodes alive (at most {bound})",
                k.nodes.len()
            );
        }
        assert!(k.nodes.made() > 10_000, "the listings were made each time");
        assert_eq!(k.nodes.misses(), 0, "no freed node was read");
    }

    /// The rows shown, the open detail and the level they are at survive
    /// a compaction and a sweep a day on, even once their level was
    /// loaded again behind them; what the panel does not hold goes.
    #[test]
    fn a_sweep_keeps_what_the_panel_holds_and_frees_the_rest() {
        let (mut k, logs) = logs(50);
        // A note's detail, open.
        let notes = rows_of(&mut k, &[2], "");
        let note = notes
            .iter()
            .find(|r| matches!(r, Row::Node { text, .. } if text == "Test"))
            .unwrap()
            .clone();
        // Notes listed twice more: the note's row is reached by nothing
        // but the detail's id.
        for _ in 0..2 {
            Source::reload(&mut k, &[2]);
            rows_of(&mut k, &[2], "");
        }
        // The panel shows `logs/`, then it is listed again behind it
        // (Ctrl+r, which drops details): the rows on screen are now of
        // the old listing.
        let shown = k.rows_at(&logs, 0, "");
        Source::reload(&mut k, &logs);
        rows_of(&mut k, &logs, "");
        let Action::Detail(id) = k.activate(&note) else {
            panic!("a note opens its detail")
        };
        k.open_detail(id, &waker());
        let detail = loaded(&mut k, id);
        let h = held(&logs, &shown, Some(id));
        let before = k.nodes.len();
        let later = Instant::now() + DAY + Duration::from_secs(60);
        Source::sweep(&mut k, later, &h);
        assert!(k.nodes.len() < before, "{} of {before}", k.nodes.len());
        for r in &shown {
            let Row::Node { id, text, .. } = r else {
                continue;
            };
            let n = k.held_node(*id).expect("a held row's node stays");
            assert_eq!(&k.nodes[n].text, text);
        }
        assert_eq!(k.detail(id), Some(detail.clone()), "the open detail stays");
        assert_eq!(texts(&k.rows_at(&logs, 0, "")), texts(&shown));
        // Nothing held a day on: every level, detail and listing goes;
        // the menu's own nodes stay.
        Source::sweep(&mut k, later, &InUse::default());
        assert!(k.details.is_empty());
        assert!(k.s3_all.is_empty() && k.db.is_empty() && k.queries.is_empty());
        assert!(k.nodes.len() < 100, "{} nodes", k.nodes.len());
        assert_eq!(texts(&k.rows_at(&[2], 0, "")), ["(loading…)"]);
        assert_eq!(k.nodes.misses(), 0);
        // And it lists again when shown.
        assert_eq!(texts(&rows_of(&mut k, &[2], "")), texts(&notes));
    }

    fn run(since: Instant, running: bool, viewing: bool) -> Run {
        Run {
            title: "t".into(),
            kind: RunKind::Send,
            since,
            cancel: Arc::new(AtomicBool::new(false)),
            out: Arc::new(Mutex::new(RunOut {
                end: (!running).then(|| "exit 0".into()),
                viewing,
                lines: vec![(false, "x".repeat(1000))],
                ..RunOut::default()
            })),
        }
    }

    /// Finished runs: 32 at most, the oldest go first, and none past a
    /// day; one still running or being viewed stays.
    #[test]
    fn finished_runs_are_capped_and_go_after_a_day() {
        let (mut k, _) = fake();
        let t0 = Instant::now();
        for i in 0..100u64 {
            k.runs.insert(
                Item::Answer { q: format!("q{i}") },
                run(t0 + Duration::from_millis(i), false, false),
            );
        }
        let going = Item::Answer { q: "going".into() };
        let viewed = Item::Answer { q: "viewed".into() };
        k.runs.insert(going.clone(), run(t0, true, false));
        k.runs.insert(viewed.clone(), run(t0, false, true));
        Source::sweep(&mut k, t0 + Duration::from_secs(1), &InUse::default());
        assert_eq!(k.runs.len(), sweep::MAX_RUNS + 2);
        assert!(k.runs.contains_key(&Item::Answer { q: "q99".into() }));
        assert!(!k.runs.contains_key(&Item::Answer { q: "q0".into() }));
        Source::sweep(
            &mut k,
            t0 + DAY + Duration::from_secs(60),
            &InUse::default(),
        );
        let mut left: Vec<Item> = k.runs.keys().cloned().collect();
        left.sort_by_key(|i| format!("{i:?}"));
        assert_eq!(left, [going, viewed]);
    }

    /// A profile's values go once the panel has been hidden a while, and
    /// its level lists again; nothing else is touched.
    #[test]
    fn forgetting_values_drops_them_and_lists_their_level_again() {
        let (mut k, _) = fake();
        let entry = crate::sources::env::EnvEntry {
            part: "env".into(),
            key: "API_URL".into(),
            value: "https://example.test".into(),
            secret: false,
            masked: false,
            placeholder: false,
            hide: false,
        };
        k.env.put("dev".into(), false, vec![entry]);
        let n = k.insert(super::super::Built::lazy(
            "dev env",
            "",
            Item::ProfileEnv { name: "dev".into() },
        ));
        k.nodes[n].kids = Kids::Lazy(Load::Ready {
            kids: Vec::new(),
            at: Instant::now(),
        });
        Source::forget_values(&mut k);
        assert!(!k.env.has("dev"));
        assert!(matches!(k.nodes[n].kids, Kids::Lazy(Load::Idle)));
    }
}
