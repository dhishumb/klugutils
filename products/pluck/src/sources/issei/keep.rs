//! Unreleased: what the Issei tree keeps, and for how long
//! (`sources::sweep`; the Kludge tree's `kludge::keep` is the same
//! shape). A level loaded again leaves its old rows unreached; `compact`
//! frees them with every entry kept under them, in one step. Ids are
//! never handed out again, so one held elsewhere only misses.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use super::{ERROR_ID, INFO_ID, IsseiSource, Item, Kids, Load, PLY_ID, RUN_ID, TYPED_ID};
use crate::sources::sweep::{self, InUse};

/// Footer lines kept while nobody takes them (the panel hidden).
const STATUS_KEPT: usize = 20;

impl IsseiSource {
    /// The arena: nodes alive, ids made, freed ids read (scenarios).
    #[cfg(test)]
    pub fn arena(&self) -> (usize, usize, u64) {
        (self.nodes.len(), self.nodes.made(), self.nodes.misses())
    }

    /// The node a row id held by the panel stands for (a run view's, an
    /// error row's, a picker's typed row's); a Ply tab's row has none.
    fn held_node(&self, id: u64) -> Option<usize> {
        if id == INFO_ID || id & PLY_ID != 0 {
            return None;
        }
        let n = (id & !(ERROR_ID | RUN_ID | TYPED_ID)) as usize;
        self.nodes.contains(n).then_some(n)
    }

    fn reached(&self, held: &InUse) -> HashSet<usize> {
        let mut roots: Vec<usize> = vec![0];
        roots.extend(self.picker);
        roots.extend(self.chooser);
        roots.extend(self.finder);
        roots.extend(self.preselect.map(|(n, _)| n));
        roots.extend(self.typed.as_ref().map(|(n, _)| *n));
        roots.extend(self.last_level);
        roots.extend(self.last_launch.values().copied());
        roots.extend(
            self.launch_nodes
                .iter()
                .filter(|(item, _)| self.runs.contains_key(item))
                .map(|(_, n)| *n),
        );
        roots.extend(self.mine.rows.iter().copied());
        roots.extend(self.mine.unset);
        roots.extend(held.ids.iter().filter_map(|&id| self.held_node(id)));
        for p in &held.paths {
            let mut at = 0;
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
        sweep::reach(roots, |n, out| {
            let Some(node) = self.nodes.get(n) else {
                return;
            };
            match &node.kids {
                Kids::Static(k) | Kids::Lazy(Load::Ready { kids: k, .. }) => out.extend(k),
                _ => {}
            }
            match &node.item {
                Item::DebugApps { row: m }
                | Item::DebugApp { row: m, .. }
                | Item::Places { of: m }
                | Item::Place { of: m, .. } => out.push(*m),
                _ => {}
            }
        })
    }

    /// Free the nodes nothing reaches, and every entry kept under one;
    /// how many nodes went.
    pub(in crate::sources) fn compact_nodes(&mut self, held: &InUse) -> usize {
        let keep = self.reached(held);
        let freed = self.nodes.retain(|n| keep.contains(&n));
        let alive = |n: &usize| keep.contains(n);
        self.picked.retain(|n, _| alive(n));
        self.launch_nodes.retain(|_, n| alive(n));
        self.story_nodes.retain(|_, n| alive(n));
        self.found_stored.retain(|n| alive(n));
        self.mine.nodes.retain(|_, n| alive(n));
        let ids: Vec<u64> = self.details.keys().copied().collect();
        for id in ids {
            let mine = self.held_node(id).is_some_and(|n| keep.contains(&n));
            if !(mine || held.holds(id)) {
                self.details.remove(&id);
            }
        }
        self.compacted = self.nodes.len();
        freed
    }

    /// The hourly sweep: finished runs past their day or the cap; when the
    /// source was not used for a day and the panel holds nothing of it,
    /// every level loaded and detail; then the nodes nothing reaches.
    pub(in crate::sources) fn sweep_at(&mut self, now: Instant, held: &InUse) {
        let viewed: HashSet<Item> = held
            .ids
            .iter()
            .filter(|&&id| id & RUN_ID != 0)
            .filter_map(|&id| self.held_node(id))
            .map(|n| self.nodes[n].item.clone())
            .collect();
        sweep::prune_runs(
            &mut self.runs,
            now,
            |r| r.since,
            |item, r| r.running() || viewed.contains(item),
        );
        if sweep::stale(self.used, now) && held.is_empty() {
            self.reset(Duration::ZERO);
            self.picked.clear();
            self.preselect = None;
            self.typed = None;
            self.last_level = None;
            self.added.clear();
        }
        let n = self.status.len();
        if n > STATUS_KEPT {
            self.status.drain(..n - STATUS_KEPT);
        }
        self.compact_nodes(held);
    }

    pub(in crate::sources) fn compact_if_grown(&mut self, held: &InUse) {
        if self.nodes.len() > self.compacted + sweep::COMPACT_SLACK {
            self.compact_nodes(held);
        }
    }

    /// The values projects listed go (`VALUES_HOLD` after the panel hid);
    /// their levels list again when next shown.
    pub(in crate::sources) fn forget_env(&mut self) {
        self.unreveal();
        self.env.clear();
        let levels: Vec<usize> = self
            .nodes
            .iter()
            .filter(|(_, n)| {
                matches!(n.item, Item::Env | Item::EnvProject { .. })
                    && matches!(n.kids, Kids::Lazy(Load::Ready { .. }))
            })
            .map(|(id, _)| id)
            .collect();
        for n in levels {
            self.idle_below(n);
        }
    }
}
