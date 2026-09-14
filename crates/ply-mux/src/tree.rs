use ply_protocol::{LayoutPreset, PaneId, SplitDir};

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
    /// Several panes in one slot. Only `panes[active]` gets a content
    /// rect from `layout`; the rest are one-row title bars above (those
    /// before it) and below (those after it) — see `stack_bars`.
    Stack {
        panes: Vec<PaneId>,
        active: usize,
    },
}

/// A collapsed member of a stack: where its one-row title bar goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StackBar {
    pub pane: PaneId,
    pub rect: Rect,
    /// Position within the stack, 0-based, and the stack's size.
    pub index: usize,
    pub len: usize,
}

/// Content rect of the active pane within a stack slot `rect`, given
/// how many bars sit above and below it.
fn stack_content(rect: Rect, above: usize, below: usize) -> Rect {
    let bars = (above + below) as u16;
    let h = rect.h.saturating_sub(bars).max(1);
    let y = rect.y + (above as u16).min(rect.h.saturating_sub(1));
    Rect::new(rect.x, y, rect.w, h)
}

/// Title-bar rects of every collapsed stack member in the tree.
pub fn stack_bars(tree: &PaneTree, rect: Rect) -> Vec<StackBar> {
    fn rec(t: &PaneTree, rect: Rect, out: &mut Vec<StackBar>) {
        match t {
            PaneTree::Leaf(_) => {}
            PaneTree::Split { dir, ratio, a, b } => {
                let (ra, rb) = split_rect(rect, *dir, *ratio);
                rec(a, ra, out);
                rec(b, rb, out);
            }
            PaneTree::Stack { panes, active } => {
                let len = panes.len();
                let content = stack_content(rect, *active, len - 1 - *active);
                for (i, id) in panes.iter().enumerate() {
                    if i == *active {
                        continue;
                    }
                    let y = if i < *active {
                        rect.y + i as u16
                    } else {
                        content.y + content.h + (i - active - 1) as u16
                    };
                    if y >= rect.y + rect.h {
                        continue;
                    }
                    out.push(StackBar {
                        pane: *id,
                        rect: Rect::new(rect.x, y, rect.w, 1),
                        index: i,
                        len,
                    });
                }
            }
        }
    }
    let mut out = Vec::new();
    rec(tree, rect, &mut out);
    out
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
            // Splitting from a stacked pane splits the whole stack slot.
            PaneTree::Stack { panes, .. } if panes.contains(&from) => {
                let old = std::mem::replace(self, PaneTree::Leaf(from));
                *self = PaneTree::Split {
                    dir,
                    ratio: 0.5,
                    a: Box::new(old),
                    b: Box::new(PaneTree::Leaf(new)),
                };
                true
            }
            PaneTree::Stack { .. } => false,
        }
    }

    /// The stack holding `pane`: its members and the active index.
    pub fn stack_of(&self, pane: PaneId) -> Option<(&[PaneId], usize)> {
        match self {
            PaneTree::Leaf(_) => None,
            PaneTree::Split { a, b, .. } => a.stack_of(pane).or_else(|| b.stack_of(pane)),
            PaneTree::Stack { panes, active } if panes.contains(&pane) => {
                Some((panes.as_slice(), *active))
            }
            PaneTree::Stack { .. } => None,
        }
    }

    /// Make `pane` the visible member of its stack. Returns whether the
    /// pane is stacked at all.
    pub fn set_stack_active(&mut self, pane: PaneId) -> bool {
        match self {
            PaneTree::Leaf(_) => false,
            PaneTree::Split { a, b, .. } => a.set_stack_active(pane) || b.set_stack_active(pane),
            PaneTree::Stack { panes, active } => match panes.iter().position(|p| *p == pane) {
                Some(i) => {
                    *active = i;
                    true
                }
                None => false,
            },
        }
    }

    /// Put `new` into `existing`'s stack right after it (creating a stack
    /// of the two if `existing` is a plain leaf) and make it active.
    pub fn push_stacked(&mut self, existing: PaneId, new: PaneId) -> bool {
        match self {
            PaneTree::Leaf(id) if *id == existing => {
                *self = PaneTree::Stack {
                    panes: vec![existing, new],
                    active: 1,
                };
                true
            }
            PaneTree::Leaf(_) => false,
            PaneTree::Split { a, b, .. } => {
                a.push_stacked(existing, new) || b.push_stacked(existing, new)
            }
            PaneTree::Stack { panes, active } => match panes.iter().position(|p| *p == existing) {
                Some(i) => {
                    panes.insert(i + 1, new);
                    *active = i + 1;
                    true
                }
                None => false,
            },
        }
    }

    /// Stack `pane` (a plain leaf) with its sibling: the other child of
    /// its parent split, which must be a leaf or a stack. Returns false
    /// when the pane has no such sibling (root, sibling is a split, or
    /// the pane is already stacked).
    pub fn stack_with_sibling(&mut self, pane: PaneId) -> bool {
        let PaneTree::Split { a, b, .. } = self else {
            return false;
        };
        let (mine, other) = match (a.as_ref(), b.as_ref()) {
            (PaneTree::Leaf(id), o) if *id == pane => (true, o.clone()),
            (o, PaneTree::Leaf(id)) if *id == pane => (false, o.clone()),
            _ => return a.stack_with_sibling(pane) || b.stack_with_sibling(pane),
        };
        let merged = match other {
            PaneTree::Leaf(o) => {
                // Keep visual order: the pane above / left comes first.
                let panes = if mine { vec![pane, o] } else { vec![o, pane] };
                let active = if mine { 0 } else { 1 };
                PaneTree::Stack { panes, active }
            }
            PaneTree::Stack { mut panes, .. } => {
                if mine {
                    panes.insert(0, pane);
                    PaneTree::Stack { panes, active: 0 }
                } else {
                    panes.push(pane);
                    let active = panes.len() - 1;
                    PaneTree::Stack { panes, active }
                }
            }
            PaneTree::Split { .. } => return false,
        };
        *self = merged;
        true
    }

    /// Take `pane` out of its stack and split it out beside the stack
    /// (below for a stack that is wider than tall, else to the right).
    /// Returns false if the pane is not in a stack of two or more.
    pub fn unstack(&mut self, pane: PaneId, rect: Rect) -> bool {
        fn rec(t: &mut PaneTree, pane: PaneId, rect: Rect) -> bool {
            match t {
                PaneTree::Leaf(_) => false,
                PaneTree::Split { dir, ratio, a, b } => {
                    let (ra, rb) = split_rect(rect, *dir, *ratio);
                    rec(a, pane, ra) || rec(b, pane, rb)
                }
                PaneTree::Stack { panes, active } => {
                    let Some(i) = panes.iter().position(|p| *p == pane) else {
                        return false;
                    };
                    if panes.len() < 2 {
                        return false;
                    }
                    panes.remove(i);
                    if *active >= panes.len() {
                        *active = panes.len() - 1;
                    } else if *active > i {
                        *active -= 1;
                    }
                    let rest = if panes.len() == 1 {
                        PaneTree::Leaf(panes[0])
                    } else {
                        PaneTree::Stack {
                            panes: panes.clone(),
                            active: *active,
                        }
                    };
                    let dir = if rect.w >= rect.h * 2 {
                        SplitDir::Vertical
                    } else {
                        SplitDir::Horizontal
                    };
                    *t = PaneTree::Split {
                        dir,
                        ratio: 0.5,
                        a: Box::new(rest),
                        b: Box::new(PaneTree::Leaf(pane)),
                    };
                    true
                }
            }
        }
        rec(self, pane, rect)
    }

    /// Remove the leaf with id `pane`, collapsing its parent. Returns true if
    /// the close happened. Closing the only pane (root leaf) is a no-op.
    pub fn close(&mut self, pane: PaneId) -> bool {
        // A stack member just leaves the stack; a stack of one becomes a leaf.
        if let PaneTree::Stack { panes, active } = self
            && let Some(i) = panes.iter().position(|p| *p == pane)
        {
            if panes.len() == 1 {
                return false;
            }
            panes.remove(i);
            if *active >= panes.len() {
                *active = panes.len() - 1;
            } else if *active > i {
                *active -= 1;
            }
            if panes.len() == 1 {
                *self = PaneTree::Leaf(panes[0]);
            }
            return true;
        }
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
                PaneTree::Stack { panes, .. } => {
                    for id in panes.iter_mut() {
                        if *id == a {
                            *id = b;
                        } else if *id == b {
                            *id = a;
                        }
                    }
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
                PaneTree::Stack { panes, .. } => (panes.contains(&pane), false),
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
                        // The divider moves in the direction pressed
                        // (delta < 0 = left / up) whichever side the
                        // pane is on — one mental model for ⌘←/→/↑/↓.
                        *ratio = (*ratio + delta).clamp(0.05, 0.95);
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
            PaneTree::Stack { panes, active } => {
                let content = stack_content(rect, *active, panes.len() - 1 - *active);
                out.push((panes[*active], content));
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
    fn stacks_collapse_members_to_bars() {
        let mut t = PaneTree::single(PaneId(1));
        assert!(t.split(PaneId(1), PaneId(2), SplitDir::Horizontal));
        // 1 above 2: stacking 2 with its sibling gives [1, 2] with 2 active.
        assert!(t.stack_with_sibling(PaneId(2)));
        assert_eq!(
            t.stack_of(PaneId(1)).map(|(p, a)| (p.to_vec(), a)),
            Some((vec![PaneId(1), PaneId(2)], 1))
        );
        let r = Rect::new(0, 0, 80, 24);
        let l = t.layout(r);
        assert_eq!(l, vec![(PaneId(2), Rect::new(0, 1, 80, 23))]);
        let bars = stack_bars(&t, r);
        assert_eq!(bars.len(), 1);
        assert_eq!(bars[0].pane, PaneId(1));
        assert_eq!(bars[0].rect, Rect::new(0, 0, 80, 1));
        // Activate 1: its bar disappears, 2's bar sits at the bottom.
        assert!(t.set_stack_active(PaneId(1)));
        assert_eq!(t.layout(r), vec![(PaneId(1), Rect::new(0, 0, 80, 23))]);
        assert_eq!(stack_bars(&t, r)[0].rect, Rect::new(0, 23, 80, 1));
        // Push a third, split from a stacked pane splits the slot.
        assert!(t.push_stacked(PaneId(1), PaneId(3)));
        assert_eq!(crate::leaves(&t), vec![PaneId(1), PaneId(3), PaneId(2)]);
        assert!(t.split(PaneId(3), PaneId(4), SplitDir::Vertical));
        assert_eq!(t.layout(r).len(), 2);
        // Closing a member keeps the stack; unstacking splits it out.
        assert!(t.close(PaneId(2)));
        assert_eq!(t.stack_of(PaneId(3)).map(|(p, _)| p.len()), Some(2));
        assert!(t.unstack(PaneId(3), r));
        assert!(t.stack_of(PaneId(3)).is_none());
        assert_eq!(crate::leaves(&t).len(), 3);
        assert!(t.close(PaneId(3)));
        assert!(t.close(PaneId(4)));
        assert!(matches!(t, PaneTree::Leaf(PaneId(1))));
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
    use ply_protocol::PaneId;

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
    fn resize_moves_the_divider_in_the_pressed_direction() {
        let mut t = PaneTree::single(p(1));
        t.split(p(1), p(2), SplitDir::Vertical); // side by side, ratio 0.5
        // "Right" from the left pane: divider moves right, pane 1 grows.
        assert!(t.resize(p(1), SplitDir::Vertical, 0.10));
        if let PaneTree::Split { ratio, .. } = &t {
            assert!((*ratio - 0.6).abs() < 0.001);
        } else {
            panic!("expected split");
        }
        // "Right" from the right pane: same divider, same direction.
        assert!(t.resize(p(2), SplitDir::Vertical, 0.10));
        if let PaneTree::Split { ratio, .. } = &t {
            assert!((*ratio - 0.7).abs() < 0.001);
        } else {
            panic!("expected split");
        }
        // No matching split direction: nothing to resize.
        assert!(!t.resize(p(2), SplitDir::Horizontal, 0.10));
    }
}
