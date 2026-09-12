use pyre_protocol::{LayoutPreset, PaneId, SplitDir};

use crate::{Rect, split_rect};

#[derive(Debug, Clone)]
pub enum PaneTree {
    Leaf(PaneId),
    Split {
        dir: SplitDir,
        /// Fraction of space allocated to `a`.
        ratio: f32,
        a: Box<PaneTree>,
        b: Box<PaneTree>,
    },
}

impl PaneTree {
    pub fn single(id: PaneId) -> Self {
        PaneTree::Leaf(id)
    }

    /// Replace the leaf with id `from` by a Split of (from, new) in `dir`.
    /// Returns true if a replacement happened.
    pub fn split(&mut self, from: PaneId, new: PaneId, dir: SplitDir) -> bool {
        match self {
            PaneTree::Leaf(id) if *id == from => {
                let old = std::mem::replace(self, PaneTree::Leaf(from));
                *self = PaneTree::Split {
                    dir,
                    ratio: 0.5,
                    a: Box::new(old),
                    b: Box::new(PaneTree::Leaf(new)),
                };
                true
            }
            PaneTree::Leaf(_) => false,
            PaneTree::Split { a, b, .. } => a.split(from, new, dir) || b.split(from, new, dir),
        }
    }

    /// Remove the leaf with id `pane`, collapsing its parent. Returns true if
    /// the close happened. Closing the only pane (root leaf) is a no-op.
    pub fn close(&mut self, pane: PaneId) -> bool {
        // If we're a Split where one direct child is the target leaf, replace
        // ourselves with the other child.
        let mut replacement: Option<PaneTree> = None;
        if let PaneTree::Split { a, b, .. } = self {
            match (a.as_ref(), b.as_ref()) {
                (PaneTree::Leaf(id), _) if *id == pane => {
                    replacement = Some((**b).clone());
                }
                (_, PaneTree::Leaf(id)) if *id == pane => {
                    replacement = Some((**a).clone());
                }
                _ => {}
            }
        }
        if let Some(r) = replacement {
            *self = r;
            return true;
        }
        if let PaneTree::Split { a, b, .. } = self {
            return a.close(pane) || b.close(pane);
        }
        false
    }

    /// Exchange the positions of two leaves. Returns false if either is
    /// missing or they are the same pane.
    pub fn swap(&mut self, a: PaneId, b: PaneId) -> bool {
        if a == b {
            return false;
        }
        let ls = crate::leaves(self);
        if !ls.contains(&a) || !ls.contains(&b) {
            return false;
        }
        fn walk(t: &mut PaneTree, a: PaneId, b: PaneId) {
            match t {
                PaneTree::Leaf(id) => {
                    if *id == a {
                        *id = b;
                    } else if *id == b {
                        *id = a;
                    }
                }
                PaneTree::Split { a: l, b: r, .. } => {
                    walk(l, a, b);
                    walk(r, a, b);
                }
            }
        }
        walk(self, a, b);
        true
    }

    /// Find an ancestor split in the given direction containing `pane`, and
    /// adjust its ratio by `delta`. Returns true if a resize happened.
    pub fn resize(&mut self, pane: PaneId, dir: SplitDir, delta: f32) -> bool {
        // Recurse, returning whether `pane` is anywhere below. When we find
        // a Split matching `dir` that contains `pane` in one of its subtrees,
        // adjust ratio (direction of adjustment depends on which subtree).
        fn rec(node: &mut PaneTree, pane: PaneId, dir: SplitDir, delta: f32) -> (bool, bool) {
            // Returns (contains_pane, resized).
            match node {
                PaneTree::Leaf(id) => (*id == pane, false),
                PaneTree::Split {
                    dir: split_dir,
                    ratio,
                    a,
                    b,
                } => {
                    let (in_a, resized_a) = rec(a, pane, dir, delta);
                    if resized_a {
                        return (true, true);
                    }
                    let (in_b, resized_b) = rec(b, pane, dir, delta);
                    if resized_b {
                        return (true, true);
                    }
                    let contains = in_a || in_b;
                    if contains && *split_dir == dir {
                        let new = if in_a { *ratio + delta } else { *ratio - delta };
                        *ratio = new.clamp(0.05, 0.95);
                        return (true, true);
                    }
                    (contains, false)
                }
            }
        }
        rec(self, pane, dir, delta).1
    }

    /// Arrange `leaves` (non-empty, in order) in a preset shape.
    pub fn from_preset(leaves: &[PaneId], preset: LayoutPreset) -> Self {
        assert!(!leaves.is_empty(), "from_preset needs at least one pane");
        let lf = |ids: &[PaneId]| ids.iter().map(|id| PaneTree::Leaf(*id)).collect::<Vec<_>>();
        match preset {
            LayoutPreset::EvenHorizontal => even(lf(leaves), SplitDir::Vertical),
            LayoutPreset::EvenVertical => even(lf(leaves), SplitDir::Horizontal),
            LayoutPreset::MainVertical => main(leaves, SplitDir::Vertical, SplitDir::Horizontal),
            LayoutPreset::MainHorizontal => main(leaves, SplitDir::Horizontal, SplitDir::Vertical),
            LayoutPreset::Tiled => {
                let n = leaves.len();
                let cols = (n as f64).sqrt().ceil() as usize;
                let rows = leaves
                    .chunks(cols.max(1))
                    .map(|row| even(lf(row), SplitDir::Vertical))
                    .collect();
                even(rows, SplitDir::Horizontal)
            }
        }
    }

    pub fn layout(&self, rect: Rect) -> Vec<(PaneId, Rect)> {
        let mut out = Vec::new();
        self.layout_into(rect, &mut out);
        out
    }

    fn layout_into(&self, rect: Rect, out: &mut Vec<(PaneId, Rect)>) {
        match self {
            PaneTree::Leaf(id) => out.push((*id, rect)),
            PaneTree::Split { dir, ratio, a, b } => {
                let (ra, rb) = split_rect(rect, *dir, *ratio);
                a.layout_into(ra, out);
                b.layout_into(rb, out);
            }
        }
    }
}

/// Chain `parts` in `dir` with equal shares: the first gets 1/n, the
/// remainder recurses, so every part ends up the same size.
fn even(mut parts: Vec<PaneTree>, dir: SplitDir) -> PaneTree {
    let n = parts.len();
    if n <= 1 {
        return parts.pop().expect("even() needs at least one part");
    }
    let first = parts.remove(0);
    PaneTree::Split {
        dir,
        ratio: 1.0 / n as f32,
        a: Box::new(first),
        b: Box::new(even(parts, dir)),
    }
}

/// First pane gets 60% along `main_dir`; the rest share the remainder
/// evenly along `rest_dir`.
fn main(leaves: &[PaneId], main_dir: SplitDir, rest_dir: SplitDir) -> PaneTree {
    if leaves.len() == 1 {
        return PaneTree::Leaf(leaves[0]);
    }
    let rest = leaves[1..].iter().map(|id| PaneTree::Leaf(*id)).collect();
    PaneTree::Split {
        dir: main_dir,
        ratio: 0.6,
        a: Box::new(PaneTree::Leaf(leaves[0])),
        b: Box::new(even(rest, rest_dir)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rects(t: &PaneTree) -> Vec<(PaneId, Rect)> {
        t.layout(Rect::new(0, 0, 90, 30))
    }

    #[test]
    fn even_presets_share_space_equally() {
        let ids = [PaneId(1), PaneId(2), PaneId(3)];
        let t = PaneTree::from_preset(&ids, LayoutPreset::EvenHorizontal);
        let r = rects(&t);
        assert_eq!(r.len(), 3);
        assert!(r.iter().all(|(_, r)| r.y == 0 && r.h == 30));
        let ws: Vec<u16> = r.iter().map(|(_, r)| r.w).collect();
        assert!(ws.iter().all(|w| (*w as i32 - 30).abs() <= 1), "{ws:?}");
        let t = PaneTree::from_preset(&ids, LayoutPreset::EvenVertical);
        assert!(rects(&t).iter().all(|(_, r)| r.x == 0 && r.w == 90));
    }

    #[test]
    fn main_and_tiled_shapes() {
        let ids: Vec<PaneId> = (1..=4).map(PaneId).collect();
        let t = PaneTree::from_preset(&ids, LayoutPreset::MainVertical);
        let r = rects(&t);
        assert_eq!(r[0].0, PaneId(1));
        assert_eq!(r[0].1.h, 30);
        assert!(r[0].1.w >= 50, "main pane wide: {:?}", r[0].1);
        assert!(r[1..].iter().all(|(_, x)| x.x == r[1].1.x));
        let t = PaneTree::from_preset(&ids, LayoutPreset::Tiled);
        let r = rects(&t);
        // 2×2 grid: two distinct x and two distinct y origins.
        let xs: std::collections::BTreeSet<u16> = r.iter().map(|(_, r)| r.x).collect();
        let ys: std::collections::BTreeSet<u16> = r.iter().map(|(_, r)| r.y).collect();
        assert_eq!((xs.len(), ys.len()), (2, 2));
        assert_eq!(crate::leaves(&t), ids);
        let one = PaneTree::from_preset(&ids[..1], LayoutPreset::Tiled);
        assert!(matches!(one, PaneTree::Leaf(PaneId(1))));
    }

    #[test]
    fn swap_exchanges_leaves() {
        let mut t = PaneTree::single(PaneId(1));
        assert!(t.split(PaneId(1), PaneId(2), SplitDir::Vertical));
        assert!(t.split(PaneId(2), PaneId(3), SplitDir::Horizontal));
        assert_eq!(crate::leaves(&t), vec![PaneId(1), PaneId(2), PaneId(3)]);
        assert!(t.swap(PaneId(1), PaneId(3)));
        assert_eq!(crate::leaves(&t), vec![PaneId(3), PaneId(2), PaneId(1)]);
        assert!(!t.swap(PaneId(1), PaneId(9)));
        assert!(!t.swap(PaneId(2), PaneId(2)));
    }
    use pyre_protocol::PaneId;

    fn p(n: u64) -> PaneId {
        PaneId(n)
    }

    #[test]
    fn single_pane_layout_fills_rect() {
        let t = PaneTree::single(p(1));
        let layout = t.layout(Rect::new(0, 0, 80, 24));
        assert_eq!(layout, vec![(p(1), Rect::new(0, 0, 80, 24))]);
    }

    #[test]
    fn vertical_split_side_by_side() {
        let mut t = PaneTree::single(p(1));
        assert!(t.split(p(1), p(2), SplitDir::Vertical));
        let layout = t.layout(Rect::new(0, 0, 80, 24));
        assert_eq!(layout.len(), 2);
        assert_eq!(layout[0].0, p(1));
        assert_eq!(layout[1].0, p(2));
        assert_eq!(layout[0].1.h, 24);
        assert_eq!(layout[1].1.h, 24);
        assert_eq!(layout[0].1.w + layout[1].1.w, 80);
    }

    #[test]
    fn horizontal_split_stacks() {
        let mut t = PaneTree::single(p(1));
        assert!(t.split(p(1), p(2), SplitDir::Horizontal));
        let layout = t.layout(Rect::new(0, 0, 80, 24));
        assert_eq!(layout[0].1.w, 80);
        assert_eq!(layout[1].1.w, 80);
        assert_eq!(layout[0].1.h + layout[1].1.h, 24);
    }

    #[test]
    fn nested_splits_layout_correctly() {
        // | 1 | 2 |
        // | 1 | 3 |
        let mut t = PaneTree::single(p(1));
        t.split(p(1), p(2), SplitDir::Vertical);
        t.split(p(2), p(3), SplitDir::Horizontal);
        let layout = t.layout(Rect::new(0, 0, 80, 24));
        assert_eq!(layout.len(), 3);
        let by_id: std::collections::HashMap<_, _> = layout.into_iter().collect();
        assert!(by_id[&p(1)].h == 24);
        assert!(by_id[&p(2)].x > 0);
        assert_eq!(by_id[&p(2)].x, by_id[&p(3)].x);
        assert!(by_id[&p(2)].y < by_id[&p(3)].y);
    }

    #[test]
    fn close_pane_collapses_parent() {
        let mut t = PaneTree::single(p(1));
        t.split(p(1), p(2), SplitDir::Vertical);
        assert!(t.close(p(2)));
        assert!(matches!(t, PaneTree::Leaf(id) if id == p(1)));
    }

    #[test]
    fn close_only_pane_is_noop() {
        let mut t = PaneTree::single(p(1));
        assert!(!t.close(p(1)));
    }

    #[test]
    fn resize_adjusts_matching_split() {
        let mut t = PaneTree::single(p(1));
        t.split(p(1), p(2), SplitDir::Vertical); // side by side, ratio 0.5
        // Resize pane 1 wider by 10%.
        assert!(t.resize(p(1), SplitDir::Vertical, 0.10));
        if let PaneTree::Split { ratio, .. } = &t {
            assert!((*ratio - 0.6).abs() < 0.001);
        } else {
            panic!("expected split");
        }
    }
}
