//! Tree -> window rectangles. One pass, O(nodes), no allocation beyond the
//! caller's reusable output vector.

use tatami_protocol::{Axis, Layout, Rect, Size};

use crate::ids::{NodeId, WindowId};
use crate::tree::{Leaf, NodeKind, Tree};

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Insets {
    pub top: f64,
    pub bottom: f64,
    pub left: f64,
    pub right: f64,
}

impl Insets {
    pub fn uniform(v: f64) -> Self {
        Self {
            top: v,
            bottom: v,
            left: v,
            right: v,
        }
    }
    pub fn apply(&self, r: Rect) -> Rect {
        r.inset(self.left, self.top, self.right, self.bottom)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Gaps {
    pub inner: f64,
    pub outer: Insets,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    pub window: WindowId,
    pub rect: Rect,
    /// Stacking within the workspace: 0 is frontmost. Only accordions
    /// overlap, so tiles share their container's value.
    pub z: u16,
}

/// A window's minimum size, if its app has shown it has one.
pub type MinOf<'a> = &'a dyn Fn(WindowId) -> Option<Size>;

/// A window's maximum size per dimension (0: none), if its app has shown
/// it has one.
pub type MaxOf<'a> = &'a dyn Fn(WindowId) -> Option<Size>;

/// Everything a layout pass needs besides the tree.
pub struct Params<'a> {
    /// The monitor's visible frame; outer gaps are applied inside it.
    pub area: Rect,
    pub gaps: &'a Gaps,
    pub focused: Option<NodeId>,
    pub accordion_padding: f64,
    /// A master container's split until it is resized.
    pub master_ratio: f64,
    pub min: MinOf<'a>,
    pub max: MaxOf<'a>,
}

struct Ctx<'a> {
    inner: f64,
    focused: Option<NodeId>,
    pad: f64,
    ratio: f64,
    min: MinOf<'a>,
    max: MaxOf<'a>,
}

/// The least length `node` can take along `axis`: a window's known minimum;
/// for tiles along the same axis the children's minimums plus gaps, else
/// the largest child's.
fn min_len(tree: &Tree, node: NodeId, axis: Axis, inner: f64, min: MinOf<'_>) -> f64 {
    match &tree.node(node).kind {
        NodeKind::Leaf(Leaf::Window(w)) => min(*w)
            .map(|s| match axis {
                Axis::H => s.w,
                Axis::V => s.h,
            })
            .unwrap_or(0.0),
        NodeKind::Leaf(Leaf::Pending(_)) => 0.0,
        NodeKind::Container {
            layout, children, ..
        } => {
            if children.is_empty() {
                return 0.0;
            }
            let mut kids = children.iter().map(|&c| min_len(tree, c, axis, inner, min));
            if layout.is_master() && children.len() > 1 {
                // The master beside the stack, or the master above the
                // stack's row.
                let master = kids.next().unwrap_or(0.0);
                if layout.axis() == axis {
                    master + inner + kids.fold(0.0, f64::max)
                } else {
                    master.max(kids.sum::<f64>() + inner * (children.len() - 2) as f64)
                }
            } else if !layout.is_accordion() && layout.axis() == axis {
                kids.sum::<f64>() + inner * (children.len() - 1) as f64
            } else {
                kids.fold(0.0, f64::max)
            }
        }
    }
}

/// The most length `node` can use along `axis` (infinite: no limit): a
/// window's known maximum; for tiles along the same axis the children's
/// maximums plus gaps, else the largest child's, since each of them clamps
/// to its own inside the shared length.
fn max_len(tree: &Tree, node: NodeId, axis: Axis, inner: f64, max: MaxOf<'_>) -> f64 {
    match &tree.node(node).kind {
        NodeKind::Leaf(Leaf::Window(w)) => max(*w)
            .map(|s| match axis {
                Axis::H => s.w,
                Axis::V => s.h,
            })
            .filter(|&l| l > 0.0)
            .unwrap_or(f64::INFINITY),
        NodeKind::Leaf(Leaf::Pending(_)) => f64::INFINITY,
        NodeKind::Container {
            layout, children, ..
        } => {
            if children.is_empty() {
                return f64::INFINITY;
            }
            let mut kids = children.iter().map(|&c| max_len(tree, c, axis, inner, max));
            if layout.is_master() && children.len() > 1 {
                let master = kids.next().unwrap_or(f64::INFINITY);
                if layout.axis() == axis {
                    master + inner + kids.fold(0.0, f64::max)
                } else {
                    master.max(kids.sum::<f64>() + inner * (children.len() - 2) as f64)
                }
            } else if !layout.is_accordion() && layout.axis() == axis {
                kids.sum::<f64>() + inner * (children.len() - 1) as f64
            } else {
                kids.fold(0.0, f64::max)
            }
        }
    }
}

/// Where each child of a tiles container goes along its axis: `(start, len)`
/// per child, plus whether they overlap. Water-fill: a child whose share
/// would fall below its floor keeps the floor, and the rest share what is
/// left in their weight ratios, until stable. A child's floor is its known
/// minimum; a child the user grew (weight above the row's mean) also keeps
/// its weighted share, so a resize is never capped by a neighbour's
/// minimum: the default-weight neighbours give way first. A child whose
/// share would pass its known maximum (its cap) keeps the cap and the
/// others share the rest, so no space is given to a window that cannot
/// use it while a neighbour could; when every child is capped, the last
/// one's span takes what is left and its window sits in the corner of
/// it. Only when the floors alone exceed the space do the children
/// overlap, each at the larger of its floor and its share, spaced so the
/// first starts at the leading edge and the last ends at the trailing
/// one; `place` raises the focused one.
fn tile_spans(
    tree: &Tree,
    kids: &[NodeId],
    axis: Axis,
    start: f64,
    len: f64,
    ctx: &Ctx,
) -> (Vec<(f64, f64)>, bool) {
    let (inner, min) = (ctx.inner, ctx.min);
    let n = kids.len();
    let avail = (len - inner * (n - 1) as f64).max(0.0);
    let weights: Vec<f64> = kids.iter().map(|&c| weight(tree, c)).collect();
    let wsum: f64 = weights.iter().sum();
    let grown = wsum / n as f64 * (1.0 + 1e-3);
    let share: Vec<f64> = weights.iter().map(|w| avail * w / wsum).collect();
    let floor: Vec<f64> = kids
        .iter()
        .zip(&weights)
        .zip(&share)
        .map(|((&c, &w), &s)| {
            let m = min_len(tree, c, axis, inner, min);
            if w > grown { m.max(s) } else { m }
        })
        .collect();
    let mut out = Vec::with_capacity(n);
    if floor.iter().sum::<f64>() > avail + 0.5 {
        let lens: Vec<f64> = floor
            .iter()
            .zip(&share)
            .map(|(f, s)| f.max(*s).round())
            .collect();
        let total: f64 = lens.iter().sum();
        let last = lens[n - 1];
        let k = if total - last > 0.0 {
            ((len - last) / (total - last)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let mut cum = 0.0;
        for &l in &lens {
            out.push(((start + cum * k).round(), l));
            cum += l;
        }
        return (out, true);
    }
    // A cap below the floor is no cap: the minimum wins. Whole points, cut
    // down so a window is never asked past its maximum.
    let cap: Vec<f64> = kids
        .iter()
        .zip(&floor)
        .map(|(&c, &f)| max_len(tree, c, axis, inner, ctx.max).floor().max(f))
        .collect();
    // `Some(len)`: held at its floor or its cap; the rest share what is left.
    let mut fixed: Vec<Option<f64>> = vec![None; n];
    let (mut left, mut free_w) = (avail, wsum);
    loop {
        // Floors first: a child below its floor takes space from the
        // others, which can push another below its own.
        let mut more = false;
        for i in 0..n {
            if fixed[i].is_none() && left * weights[i] / free_w < floor[i] {
                fixed[i] = Some(floor[i]);
                more = true;
            }
        }
        if !more {
            for i in 0..n {
                if fixed[i].is_none() && left * weights[i] / free_w > cap[i] {
                    fixed[i] = Some(cap[i]);
                    more = true;
                }
            }
        }
        if !more {
            break;
        }
        left = avail - fixed.iter().flatten().sum::<f64>();
        free_w = (0..n)
            .filter(|&i| fixed[i].is_none())
            .map(|i| weights[i])
            .sum();
        if free_w <= 0.0 {
            break;
        }
    }
    // Whole points: a floor rounds up so it is never cut, a share to the
    // nearest, and the last child still sharing absorbs the difference
    // (the last one at all when every child is held).
    let mut lens: Vec<f64> = (0..n)
        .map(|i| match fixed[i] {
            Some(l) => l.ceil(),
            None => (left * weights[i] / free_w).round(),
        })
        .collect();
    let absorb = (0..n).rev().find(|&i| fixed[i].is_none()).unwrap_or(n - 1);
    lens[absorb] = (lens[absorb] + avail - lens.iter().sum::<f64>()).max(0.0);
    let mut cum = 0.0;
    for (i, &l) in lens.iter().enumerate() {
        out.push((start + cum + i as f64 * inner, l));
        cum += l;
    }
    (out, false)
}

/// The axis a layout's row of tiles runs along: a master layout's stack
/// runs across the split.
fn row_axis(layout: Layout) -> Axis {
    if layout.is_master() {
        layout.axis().other()
    } else {
        layout.axis()
    }
}

fn span(r: &Rect, axis: Axis) -> (f64, f64) {
    match axis {
        Axis::H => (r.x, r.w),
        Axis::V => (r.y, r.h),
    }
}

fn with_span(r: Rect, axis: Axis, start: f64, len: f64) -> Rect {
    match axis {
        Axis::H => Rect {
            x: start,
            w: len,
            ..r
        },
        Axis::V => Rect {
            y: start,
            h: len,
            ..r
        },
    }
}

fn weight(tree: &Tree, id: NodeId) -> f64 {
    f64::from(tree.node(id).weight).max(1e-3)
}

/// A master container's two areas: the master's rect and the stack's,
/// split along the layout's axis by the container's ratio, plus whether
/// they overlap. Each keeps its minimum while both fit. When the two
/// minimums exceed the length, each keeps its minimum anyway, the master
/// at the leading edge and the stack at the trailing one, and they
/// overlap by the shortfall: cut to the length, the stack's window kept
/// its minimum and ran off the monitor. While the minimums fit, a side
/// that cannot use its share (its maximum) gives the rest to the other.
fn master_split(tree: &Tree, id: NodeId, rect: Rect, ctx: &Ctx) -> (Rect, Rect, bool) {
    let layout = tree.layout_of(id);
    let axis = layout.axis();
    let kids = tree.children(id);
    let ratio = tree.ratio_of(id).map(f64::from).unwrap_or(ctx.ratio);
    let (start, len) = span(&rect, axis);
    let avail = (len - ctx.inner).max(0.0);
    let m_min = min_len(tree, kids[0], axis, ctx.inner, ctx.min);
    let s_min = kids[1..]
        .iter()
        .map(|&c| min_len(tree, c, axis, ctx.inner, ctx.min))
        .fold(0.0, f64::max);
    if m_min + s_min > avail + 0.5 {
        let m_len = m_min.ceil().min(len);
        let s_len = s_min.ceil().min(len);
        let master = with_span(rect, axis, start, m_len);
        let stack = with_span(rect, axis, start + len - s_len, s_len);
        return (master, stack, true);
    }
    let m_cap = max_len(tree, kids[0], axis, ctx.inner, ctx.max).floor();
    let s_cap = kids[1..]
        .iter()
        .map(|&c| max_len(tree, c, axis, ctx.inner, ctx.max))
        .fold(0.0, f64::max)
        .floor();
    // The master's length lies within its bounds and leaves the stack
    // within its own; a maximum that would cut into a minimum gives way.
    let (lo, hi) = (m_min.max(avail - s_cap), m_cap.min(avail - s_min));
    let (lo, hi) = if lo <= hi {
        (lo, hi)
    } else {
        (m_min, avail - s_min)
    };
    let m_len = (avail * ratio).round().min(hi).max(lo);
    let master = with_span(rect, axis, start, m_len);
    let stack = with_span(
        rect,
        axis,
        start + m_len + ctx.inner,
        (len - m_len - ctx.inner).max(0.0),
    );
    (master, stack, false)
}

/// AeroSpace's accordion offsets: the raised child leaves `pad` on each side
/// that has neighbours, and its immediate neighbours shift outward so a
/// sliver of them shows there.
fn accordion_insets(i: usize, n: usize, raised: usize, pad: f64) -> (f64, f64) {
    if n == 1 {
        (0.0, 0.0)
    } else if i == 0 {
        (0.0, pad)
    } else if i == n - 1 {
        (pad, 0.0)
    } else if i + 1 == raised {
        (0.0, 2.0 * pad)
    } else if i == raised + 1 {
        (2.0 * pad, 0.0)
    } else {
        (pad, pad)
    }
}

/// Child of `container` to raise: the one on the path to `focused`, else
/// the container's most recent, else the first.
fn raised_index(
    tree: &Tree,
    container: NodeId,
    children: &[NodeId],
    focused: Option<NodeId>,
) -> usize {
    let mut cur = focused;
    while let Some(c) = cur {
        let p = tree.parent(c);
        if p == Some(container) {
            return children.iter().position(|&k| k == c).unwrap_or(0);
        }
        cur = p;
    }
    tree.mru_of(container)
        .and_then(|m| children.iter().position(|&k| k == m))
        .unwrap_or(0)
}

/// Lay out the tree under `root` into `area` (the monitor's visible frame),
/// appending one placement per window. Pending leaves take space but emit
/// nothing.
pub fn compute(tree: &Tree, root: NodeId, p: &Params<'_>, out: &mut Vec<Placement>) {
    if !tree.contains(root) {
        return;
    }
    let ctx = Ctx {
        inner: p.gaps.inner,
        focused: p.focused,
        pad: p.accordion_padding,
        ratio: p.master_ratio,
        min: p.min,
        max: p.max,
    };
    place(tree, root, p.gaps.outer.apply(p.area), 0, &ctx, out);
}

fn place(tree: &Tree, id: NodeId, rect: Rect, z: u16, ctx: &Ctx, out: &mut Vec<Placement>) {
    match &tree.node(id).kind {
        NodeKind::Leaf(Leaf::Window(w)) => out.push(Placement {
            window: *w,
            rect,
            z,
        }),
        NodeKind::Leaf(Leaf::Pending(_)) => {}
        NodeKind::Container {
            layout, children, ..
        } => {
            let n = children.len();
            if n == 0 {
                return;
            }
            let axis = layout.axis();
            let (start, len) = span(&rect, axis);
            if layout.is_accordion() {
                let raised = raised_index(tree, id, children, ctx.focused);
                for (i, &c) in children.iter().enumerate() {
                    let (lead, trail) = accordion_insets(i, n, raised, ctx.pad);
                    let r = with_span(rect, axis, start + lead, (len - lead - trail).max(0.0));
                    let dz = if i == raised {
                        0
                    } else {
                        1 + i.abs_diff(raised)
                    };
                    let dz = u16::try_from(dz).unwrap_or(u16::MAX);
                    place(tree, c, r, z.saturating_add(dz), ctx, out);
                }
            } else if layout.is_master() && n > 1 {
                let (master, stack, overlap) = master_split(tree, id, rect, ctx);
                // Overlapping, the side on the way to the focused window
                // (or the container's most recent) is on top.
                let (mz, sz) = match overlap.then(|| raised_index(tree, id, children, ctx.focused))
                {
                    Some(0) => (z, z.saturating_add(1)),
                    Some(_) => (z.saturating_add(1), z),
                    None => (z, z),
                };
                place(tree, children[0], master, mz, ctx, out);
                place_row(tree, id, &children[1..], stack, sz, ctx, out);
            } else {
                place_row(tree, id, children, rect, z, ctx, out);
            }
        }
    }
}

/// Tile `kids` of `container` within `rect`: a tiles container's children
/// along its axis, a master container's stack across it.
fn place_row(
    tree: &Tree,
    container: NodeId,
    kids: &[NodeId],
    rect: Rect,
    z: u16,
    ctx: &Ctx,
    out: &mut Vec<Placement>,
) {
    let axis = row_axis(tree.layout_of(container));
    let (start, len) = span(&rect, axis);
    let (spans, overlap) = tile_spans(tree, kids, axis, start, len, ctx);
    // Overlapping tiles stack like an accordion: the focused one (or the
    // container's most recent) on top.
    let raised = if overlap {
        Some(raised_index(tree, container, kids, ctx.focused))
    } else {
        None
    };
    for (i, (&c, (pos, l))) in kids.iter().zip(spans).enumerate() {
        let dz = match raised {
            Some(r) if i != r => u16::try_from(1 + i.abs_diff(r)).unwrap_or(u16::MAX),
            _ => 0,
        };
        place(
            tree,
            c,
            with_span(rect, axis, pos, l),
            z.saturating_add(dz),
            ctx,
            out,
        );
    }
}

/// The rect `compute` gives `node` (container or leaf), without laying out
/// the rest of the tree: O(depth x siblings). Feeds `Tree::resize`.
pub fn node_rect(tree: &Tree, root: NodeId, prm: &Params<'_>, node: NodeId) -> Option<Rect> {
    if node == root {
        return tree.contains(root).then(|| prm.gaps.outer.apply(prm.area));
    }
    let (p, i) = tree.index_in_parent(node)?;
    let pr = node_rect(tree, root, prm, p)?;
    let ctx = Ctx {
        inner: prm.gaps.inner,
        focused: prm.focused,
        pad: prm.accordion_padding,
        ratio: prm.master_ratio,
        min: prm.min,
        max: prm.max,
    };
    let layout = tree.layout_of(p);
    let kids = tree.children(p);
    let n = kids.len();
    let axis = layout.axis();
    let (start, len) = span(&pr, axis);
    if layout.is_accordion() {
        let raised = raised_index(tree, p, kids, ctx.focused);
        let (lead, trail) = accordion_insets(i, n, raised, ctx.pad);
        return Some(with_span(
            pr,
            axis,
            start + lead,
            (len - lead - trail).max(0.0),
        ));
    }
    if layout.is_master() && n > 1 {
        let (master, stack, _) = master_split(tree, p, pr, &ctx);
        if i == 0 {
            return Some(master);
        }
        let axis = row_axis(layout);
        let (start, len) = span(&stack, axis);
        let (pos, l) = tile_spans(tree, &kids[1..], axis, start, len, &ctx).0[i - 1];
        return Some(with_span(stack, axis, pos, l));
    }
    let (pos, l) = tile_spans(tree, kids, axis, start, len, &ctx).0[i];
    Some(with_span(pr, axis, pos, l))
}

/// Our fullscreen: the monitor's visible frame, optionally keeping the
/// outer gaps.
pub fn fullscreen_rect(monitor_visible: Rect, gaps: &Gaps, no_outer_gaps: bool) -> Rect {
    if no_outer_gaps {
        monitor_visible
    } else {
        gaps.outer.apply(monitor_visible)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::tests::wids;

    fn run(
        t: &Tree,
        root: NodeId,
        area: Rect,
        gaps: &Gaps,
        focused: Option<NodeId>,
        pad: f64,
    ) -> Vec<Placement> {
        let mut out = Vec::new();
        let p = Params {
            area,
            gaps,
            focused,
            accordion_padding: pad,
            master_ratio: 0.55,
            min: &|_| None,
            max: &|_| None,
        };
        compute(t, root, &p, &mut out);
        out
    }

    fn gaps(inner: f64, outer: f64) -> Gaps {
        Gaps {
            inner,
            outer: Insets::uniform(outer),
        }
    }

    /// `h_tiles` of `n` windows laid out in `w` x 800 with `min`, no gaps.
    fn row(
        n: usize,
        w: f64,
        min: MinOf<'_>,
        grow: Option<(usize, f64)>,
    ) -> (Vec<WindowId>, Vec<Placement>) {
        let ws = wids(n);
        let mut t = Tree::new();
        let root = t.new_root(Layout::HTiles);
        let mut last = None;
        let mut leaves = Vec::new();
        for &x in &ws {
            last = Some(t.insert_window(root, last, x));
            leaves.extend(last);
        }
        if let Some((i, px)) = grow {
            assert!(t.resize(leaves[i], Axis::H, px, &|_| Some(w), 0.55));
        }
        let g = gaps(0.0, 0.0);
        let p = Params {
            area: Rect::new(0.0, 0.0, w, 800.0),
            gaps: &g,
            focused: None,
            accordion_padding: 0.0,
            master_ratio: 0.55,
            min,
            max: &|_| None,
        };
        let mut out = Vec::new();
        compute(&t, root, &p, &mut out);
        (ws, out)
    }

    fn rect_of(out: &[Placement], w: WindowId) -> Rect {
        out.iter().find(|p| p.window == w).unwrap().rect
    }

    #[test]
    fn a_minimum_above_its_share_shrinks_the_others_and_nothing_overlaps() {
        // Outlook, Teams and Zoom on one row, Teams with a minimum of 700:
        // the other two share what is left instead of being overlapped.
        let ws = wids(3);
        let min = |w: WindowId| (w == ws[1]).then_some(Size { w: 700.0, h: 0.0 });
        let (ws, out) = row(3, 1000.0, &min, None);
        let r = |w| rect_of(&out, w);
        assert_eq!(r(ws[1]).w, 700.0, "keeps its minimum");
        assert_eq!(r(ws[0]), Rect::new(0.0, 0.0, 150.0, 800.0));
        assert_eq!(r(ws[1]).x, 150.0);
        assert_eq!(r(ws[2]), Rect::new(850.0, 0.0, 150.0, 800.0));
        assert!(out.iter().all(|p| p.z == 0), "no overlap, nothing raised");
    }

    #[test]
    fn the_others_shrink_only_down_to_their_own_minimums() {
        // Two minimums above their shares: the third, with none, pays.
        let ws = wids(3);
        let min = |w: WindowId| {
            if w == ws[0] {
                Some(Size { w: 400.0, h: 0.0 })
            } else if w == ws[1] {
                Some(Size { w: 450.0, h: 0.0 })
            } else {
                Some(Size { w: 100.0, h: 0.0 })
            }
        };
        let (ws, out) = row(3, 1000.0, &min, None);
        let r = |w| rect_of(&out, w);
        assert_eq!((r(ws[0]).w, r(ws[1]).w, r(ws[2]).w), (400.0, 450.0, 150.0));
        assert_eq!(r(ws[2]).right(), 1000.0);
        assert!(out.iter().all(|p| p.z == 0));
    }

    #[test]
    fn a_resized_child_keeps_its_size_first() {
        // a grown to half the row; b has a minimum of 300 above its share.
        // a keeps its half, c gives way down to what is left.
        let ws = wids(3);
        let min = |w: WindowId| (w == ws[1]).then_some(Size { w: 300.0, h: 0.0 });
        let (ws, out) = row(3, 900.0, &min, Some((0, 150.0)));
        let r = |w| rect_of(&out, w);
        assert_eq!(r(ws[0]).w, 450.0, "the resize wins");
        assert_eq!(r(ws[1]).w, 300.0, "the minimum holds");
        assert_eq!(r(ws[2]), Rect::new(750.0, 0.0, 150.0, 800.0));
        assert!(out.iter().all(|p| p.z == 0));
        // Grown past what the minimums leave, it still grows, and only
        // then do the tiles overlap, on screen.
        let (ws, out) = row(3, 900.0, &min, Some((0, 500.0)));
        let r = |w| rect_of(&out, w);
        assert!(r(ws[0]).w > 700.0, "{:?}", r(ws[0]));
        assert_eq!(r(ws[1]).w, 300.0);
        assert_eq!(r(ws[0]).x, 0.0);
        assert_eq!(r(ws[2]).right(), 900.0);
        assert!(out.iter().any(|p| p.z > 0), "overlapping, one is raised");
    }

    #[test]
    fn rounding_with_a_minimum_leaves_no_gap() {
        let ws = wids(4);
        let min = |w: WindowId| (w == ws[2]).then_some(Size { w: 333.3, h: 0.0 });
        let (_, out) = row(4, 1001.5, &min, None);
        for pair in out.windows(2) {
            assert_eq!(pair[1].rect.x, pair[0].rect.right(), "no gap, no overlap");
        }
        assert_eq!(out[0].rect.x, 0.0);
        assert_eq!(out[3].rect.right(), 1001.5);
        assert!(out[2].rect.w >= 333.3, "a minimum is never cut by rounding");
        for p in &out[..3] {
            assert_eq!(p.rect.w.fract(), 0.0, "whole points");
        }
    }

    #[test]
    fn minimums_that_do_not_fit_overlap_evenly_and_stay_on_screen() {
        let ws = wids(3);
        let mut t = Tree::new();
        let root = t.new_root(Layout::HTiles);
        let a = t.insert_window(root, None, ws[0]);
        let b = t.insert_window(root, Some(a), ws[1]);
        t.insert_window(root, Some(b), ws[2]);
        let min = |_: WindowId| Some(Size { w: 600.0, h: 0.0 });
        let mut out = Vec::new();
        let g = gaps(0.0, 0.0);
        let p = Params {
            area: Rect::new(0.0, 0.0, 1000.0, 800.0),
            gaps: &g,
            focused: None,
            accordion_padding: 0.0,
            master_ratio: 0.55,
            min: &min,
            max: &|_| None,
        };
        compute(&t, root, &p, &mut out);
        let r = |w: WindowId| out.iter().find(|p| p.window == w).unwrap().rect;
        assert!(out.iter().all(|p| p.rect.w == 600.0));
        assert_eq!(r(ws[0]).x, 0.0);
        assert_eq!(r(ws[2]).right(), 1000.0);
        assert_eq!(r(ws[1]).x, 200.0, "evenly spaced between the two edges");
    }

    #[test]
    fn two_h_tiles_with_gaps_sum_exactly() {
        let ws = wids(2);
        let mut t = Tree::new();
        let root = t.new_root(Layout::HTiles);
        let a = t.insert_window(root, None, ws[0]);
        t.insert_window(root, Some(a), ws[1]);
        let out = run(
            &t,
            root,
            Rect::new(0.0, 25.0, 1512.0, 957.0),
            &gaps(10.0, 8.0),
            None,
            0.0,
        );
        assert_eq!(out.len(), 2);
        let (l, r) = (out[0].rect, out[1].rect);
        assert_eq!(l.x, 8.0);
        assert_eq!(l.y, 33.0);
        assert_eq!(l.h, 941.0);
        assert_eq!(r.x - l.right(), 10.0, "inner gap");
        assert_eq!(r.right(), 1504.0, "outer gap on the far side");
        assert_eq!(l.w + r.w + 10.0, 1512.0 - 16.0);
        assert!(out.iter().all(|p| p.z == 0));
    }

    #[test]
    fn weights_one_to_two() {
        let ws = wids(2);
        let mut t = Tree::new();
        let root = t.new_root(Layout::HTiles);
        let a = t.insert_window(root, None, ws[0]);
        let b = t.insert_window(root, Some(a), ws[1]);
        let sizes = |_: NodeId| Some(900.0);
        // 1:1 -> grow b by 300px of 900 => 1:2
        assert!(t.resize(b, Axis::H, 150.0, &sizes, 0.55));
        let out = run(
            &t,
            root,
            Rect::new(0.0, 0.0, 900.0, 600.0),
            &Gaps::default(),
            None,
            0.0,
        );
        assert_eq!(out[0].rect.w, 300.0);
        assert_eq!(out[1].rect.w, 600.0);
        assert_eq!(out[1].rect.x, 300.0);
    }

    #[test]
    fn nested_v_in_h() {
        let ws = wids(3);
        let mut t = Tree::new();
        let root = t.new_root(Layout::HTiles);
        let a = t.insert_window(root, None, ws[0]);
        let b = t.insert_window(root, Some(a), ws[1]);
        t.split(b, tatami_protocol::action::SplitArg::Vertical);
        t.insert_window(root, Some(b), ws[2]);
        let out = run(
            &t,
            root,
            Rect::new(0.0, 0.0, 1000.0, 800.0),
            &gaps(10.0, 0.0),
            None,
            0.0,
        );
        let r = |w| out.iter().find(|p| p.window == w).unwrap().rect;
        assert_eq!(r(ws[0]), Rect::new(0.0, 0.0, 495.0, 800.0));
        assert_eq!(r(ws[1]), Rect::new(505.0, 0.0, 495.0, 395.0));
        assert_eq!(r(ws[2]), Rect::new(505.0, 405.0, 495.0, 395.0));
    }

    #[test]
    fn rounding_leaves_no_gap_and_no_overlap() {
        let ws = wids(7);
        let mut t = Tree::new();
        let root = t.new_root(Layout::VTiles);
        let mut last = None;
        for &w in &ws {
            last = Some(t.insert_window(root, last, w));
        }
        let out = run(
            &t,
            root,
            Rect::new(0.0, 0.0, 800.0, 1001.5),
            &gaps(7.0, 0.0),
            None,
            0.0,
        );
        for pair in out.windows(2) {
            assert_eq!(pair[1].rect.y - pair[0].rect.bottom(), 7.0);
        }
        for p in &out[..6] {
            assert_eq!(p.rect.h.fract(), 0.0, "interior sizes are whole points");
        }
        assert_eq!(
            out.last().unwrap().rect.bottom(),
            1001.5,
            "last child absorbs the fraction"
        );
    }

    #[test]
    fn accordion_shows_neighbour_slivers_and_raises_focused() {
        let ws = wids(3);
        let mut t = Tree::new();
        let root = t.new_root(Layout::HAccordion);
        let a = t.insert_window(root, None, ws[0]);
        let b = t.insert_window(root, Some(a), ws[1]);
        t.insert_window(root, Some(b), ws[2]);
        let area = Rect::new(0.0, 0.0, 1000.0, 600.0);
        let out = run(&t, root, area, &Gaps::default(), Some(b), 30.0);
        let p = |w| *out.iter().find(|p| p.window == w).unwrap();
        // Raised middle child: inset on both ends; neighbours show 30pt slivers.
        assert_eq!(p(ws[1]).rect, Rect::new(30.0, 0.0, 940.0, 600.0));
        assert_eq!(p(ws[0]).rect, Rect::new(0.0, 0.0, 970.0, 600.0));
        assert_eq!(p(ws[2]).rect, Rect::new(30.0, 0.0, 970.0, 600.0));
        assert_eq!((p(ws[1]).z, p(ws[0]).z, p(ws[2]).z), (0, 2, 2));
        assert!(
            out.iter().all(|p| p.rect.h == 600.0),
            "full area on the cross axis"
        );

        // Focus on the first: the next one shifts right so its sliver shows.
        let out = run(&t, root, area, &Gaps::default(), Some(a), 30.0);
        let p = |w| *out.iter().find(|p| p.window == w).unwrap();
        assert_eq!(p(ws[0]).rect, Rect::new(0.0, 0.0, 970.0, 600.0));
        assert_eq!(p(ws[1]).rect, Rect::new(60.0, 0.0, 940.0, 600.0));
        assert!(
            p(ws[1]).z < p(ws[2]).z,
            "nearest neighbour stacks above the far one"
        );
    }

    #[test]
    fn accordion_without_focus_raises_most_recent() {
        let ws = wids(2);
        let mut t = Tree::new();
        let root = t.new_root(Layout::VAccordion);
        let a = t.insert_window(root, None, ws[0]);
        let b = t.insert_window(root, Some(a), ws[1]);
        t.note_focus(b);
        let out = run(
            &t,
            root,
            Rect::new(0.0, 0.0, 800.0, 1000.0),
            &Gaps::default(),
            None,
            20.0,
        );
        let p = |w| *out.iter().find(|p| p.window == w).unwrap();
        assert_eq!(p(ws[1]).z, 0);
        assert_eq!(p(ws[1]).rect, Rect::new(0.0, 20.0, 800.0, 980.0));
    }

    #[test]
    fn nested_accordion_z_adds_up() {
        // h_tiles[a, v_accordion[b, c]] focused on a: c is behind b inside the accordion.
        let ws = wids(3);
        let mut t = Tree::new();
        let root = t.new_root(Layout::HTiles);
        let a = t.insert_window(root, None, ws[0]);
        let b = t.insert_window(root, Some(a), ws[1]);
        t.split(b, tatami_protocol::action::SplitArg::Vertical);
        t.insert_window(root, Some(b), ws[2]);
        t.set_layout(b, Layout::VAccordion);
        let out = run(
            &t,
            root,
            Rect::new(0.0, 0.0, 1000.0, 1000.0),
            &Gaps::default(),
            Some(a),
            10.0,
        );
        let z = |w| out.iter().find(|p| p.window == w).unwrap().z;
        assert_eq!((z(ws[0]), z(ws[1]), z(ws[2])), (0, 0, 2));
    }

    #[test]
    fn pending_leaves_reserve_space() {
        let ws = wids(1);
        let mut t = Tree::new();
        let root = t.new_root(Layout::HTiles);
        let a = t.insert_window(root, None, ws[0]);
        t.insert_pending(root, Some(a), 1);
        let out = run(
            &t,
            root,
            Rect::new(0.0, 0.0, 1000.0, 500.0),
            &Gaps::default(),
            None,
            0.0,
        );
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].rect.w, 500.0);
    }

    #[test]
    fn node_rect_agrees_with_compute() {
        let ws = wids(4);
        let mut t = Tree::new();
        let root = t.new_root(Layout::HTiles);
        let a = t.insert_window(root, None, ws[0]);
        let b = t.insert_window(root, Some(a), ws[1]);
        t.split(b, tatami_protocol::action::SplitArg::Vertical);
        let c = t.insert_window(root, Some(b), ws[2]);
        t.insert_window(root, Some(c), ws[3]);
        t.resize(a, Axis::H, 77.0, &|_| Some(1000.0), 0.55);
        let area = Rect::new(3.0, 30.0, 1001.0, 777.0);
        let g = gaps(9.0, 5.0);
        let out = run(&t, root, area, &g, None, 0.0);
        for p in &out {
            let leaf = t.leaf_of_window(root, p.window).unwrap();
            assert_eq!(
                node_rect(
                    &t,
                    root,
                    &Params {
                        area,
                        gaps: &g,
                        focused: None,
                        accordion_padding: 0.0,
                        master_ratio: 0.55,
                        min: &|_| None,
                        max: &|_| None
                    },
                    leaf
                ),
                Some(p.rect)
            );
        }
        let v = t.parent(b).unwrap();
        let vr = node_rect(
            &t,
            root,
            &Params {
                area,
                gaps: &g,
                focused: None,
                accordion_padding: 0.0,
                master_ratio: 0.55,
                min: &|_| None,
                max: &|_| None,
            },
            v,
        )
        .unwrap();
        assert_eq!(vr.right(), area.right() - 5.0);
    }

    /// `h_master[a, b, c]` with its windows named by index.
    fn master(n: usize, layout: Layout) -> (Tree, NodeId, Vec<NodeId>, Vec<WindowId>) {
        let ws = wids(n);
        let mut t = Tree::new();
        let root = t.new_root(layout);
        let mut last = None;
        let leaves = ws
            .iter()
            .map(|&w| {
                let l = t.insert_window(root, last, w);
                last = Some(l);
                l
            })
            .collect();
        (t, root, leaves, ws)
    }

    #[test]
    fn master_takes_its_ratio_and_the_rest_stack_beside_it() {
        let (t, root, _, _) = master(3, Layout::HMaster);
        let area = Rect::new(0.0, 0.0, 900.0, 600.0);
        let out = run(&t, root, area, &gaps(10.0, 0.0), None, 0.0);
        // 890 usable across; 0.55 of it rounds to 490.
        assert_eq!(out[0].rect, Rect::new(0.0, 0.0, 490.0, 600.0));
        assert_eq!(out[1].rect, Rect::new(500.0, 0.0, 400.0, 295.0));
        assert_eq!(out[2].rect, Rect::new(500.0, 305.0, 400.0, 295.0));
        assert!(out.iter().all(|p| p.z == 0));
    }

    #[test]
    fn a_lone_master_fills_the_container_and_v_master_stacks_below() {
        let (t, root, _, _) = master(1, Layout::HMaster);
        let area = Rect::new(0.0, 0.0, 900.0, 600.0);
        let out = run(&t, root, area, &gaps(10.0, 0.0), None, 0.0);
        assert_eq!(out[0].rect, area);
        let (mut t, root, _, _) = master(3, Layout::VMaster);
        t.set_ratio(root, Some(0.5));
        let out = run(&t, root, area, &Gaps::default(), None, 0.0);
        assert_eq!(out[0].rect, Rect::new(0.0, 0.0, 900.0, 300.0));
        assert_eq!(out[1].rect, Rect::new(0.0, 300.0, 450.0, 300.0));
        assert_eq!(out[2].rect, Rect::new(450.0, 300.0, 450.0, 300.0));
    }

    #[test]
    fn master_node_rects_agree_with_compute_and_feed_resize() {
        let (mut t, root, l, _) = master(3, Layout::HMaster);
        let area = Rect::new(0.0, 0.0, 1000.0, 600.0);
        let g = gaps(10.0, 0.0);
        let p = Params {
            area,
            gaps: &g,
            focused: None,
            accordion_padding: 0.0,
            master_ratio: 0.55,
            min: &|_| None,
            max: &|_| None,
        };
        for pl in run(&t, root, area, &g, None, 0.0) {
            let leaf = t.leaf_of_window(root, pl.window).unwrap();
            assert_eq!(node_rect(&t, root, &p, leaf), Some(pl.rect));
        }
        // Widening a stack window narrows the master; 100 of 1000 is 0.1.
        let sizes = |_: NodeId| Some(1000.0);
        assert!(t.resize(l[1], Axis::H, 100.0, &sizes, 0.55));
        let out = run(&t, root, area, &g, None, 0.0);
        assert!(
            (out[0].rect.w - 990.0 * 0.45).abs() <= 1.0,
            "{}",
            out[0].rect.w
        );
        // Heights trade within the stack and leave the master alone.
        assert!(t.resize(l[1], Axis::V, 100.0, &|_| Some(600.0), 0.55));
        let out = run(&t, root, area, &g, None, 0.0);
        assert_eq!(out[0].rect.h, 600.0);
        assert!(out[1].rect.h > out[2].rect.h + 150.0);
        assert!(
            !t.resize(l[0], Axis::V, 100.0, &|_| Some(600.0), 0.55),
            "the master has nothing to trade height with"
        );
    }

    #[test]
    fn master_and_stack_minimums_that_fit_keep_both() {
        // Outlook as master with a minimum of 700 on a 1000 wide row: the
        // stack keeps its own 250 and the master gives up its ratio.
        let (t, root, _, ws) = master(3, Layout::HMaster);
        let min = |w: WindowId| {
            if w == ws[0] {
                Some(Size { w: 300.0, h: 0.0 })
            } else {
                Some(Size { w: 450.0, h: 0.0 })
            }
        };
        let g = gaps(0.0, 0.0);
        let p = Params {
            area: Rect::new(0.0, 0.0, 1000.0, 600.0),
            gaps: &g,
            focused: None,
            accordion_padding: 0.0,
            master_ratio: 0.6,
            min: &min,
            max: &|_| None,
        };
        let mut out = Vec::new();
        compute(&t, root, &p, &mut out);
        assert_eq!(out[0].rect, Rect::new(0.0, 0.0, 550.0, 600.0));
        assert_eq!(out[1].rect, Rect::new(550.0, 0.0, 450.0, 300.0));
        assert!(out.iter().all(|p| p.z == 0));
    }

    #[test]
    fn a_side_that_cannot_use_its_share_gives_it_to_the_other() {
        // The master stops at 400 wide: the stack takes the 600 left.
        // Then the stack's windows stop at 200: the master takes the rest,
        // though its own ratio is smaller.
        let (t, root, _, ws) = master(3, Layout::HMaster);
        let g = gaps(0.0, 0.0);
        let run = |max: &dyn Fn(WindowId) -> Option<Size>| {
            let p = Params {
                area: Rect::new(0.0, 0.0, 1000.0, 600.0),
                gaps: &g,
                focused: None,
                accordion_padding: 0.0,
                master_ratio: 0.55,
                min: &|_| None,
                max,
            };
            let mut out = Vec::new();
            compute(&t, root, &p, &mut out);
            out
        };
        let out = run(&|w| (w == ws[0]).then_some(Size { w: 400.0, h: 0.0 }));
        assert_eq!(out[0].rect, Rect::new(0.0, 0.0, 400.0, 600.0));
        assert_eq!(out[1].rect, Rect::new(400.0, 0.0, 600.0, 300.0));
        let out = run(&|w| (w != ws[0]).then_some(Size { w: 200.0, h: 0.0 }));
        assert_eq!(out[0].rect, Rect::new(0.0, 0.0, 800.0, 600.0));
        assert_eq!(out[1].rect, Rect::new(800.0, 0.0, 200.0, 300.0));
    }

    #[test]
    fn master_and_stack_minimums_above_the_width_overlap_on_screen() {
        // 700 + 500 in 1000: each keeps its minimum, the master from the
        // left edge and the stack to the right one, overlapping by the
        // 200 that does not fit; the focused side is on top.
        let (t, root, l, ws) = master(3, Layout::HMaster);
        let min = |w: WindowId| {
            if w == ws[0] {
                Some(Size { w: 700.0, h: 0.0 })
            } else {
                Some(Size { w: 500.0, h: 0.0 })
            }
        };
        let g = gaps(0.0, 0.0);
        let area = Rect::new(0.0, 0.0, 1000.0, 600.0);
        let mut p = Params {
            area,
            gaps: &g,
            focused: Some(l[2]),
            accordion_padding: 0.0,
            master_ratio: 0.55,
            min: &min,
            max: &|_| None,
        };
        let mut out = Vec::new();
        compute(&t, root, &p, &mut out);
        assert_eq!(out[0].rect, Rect::new(0.0, 0.0, 700.0, 600.0));
        assert_eq!(out[1].rect, Rect::new(500.0, 0.0, 500.0, 300.0));
        assert_eq!(out[2].rect, Rect::new(500.0, 300.0, 500.0, 300.0));
        assert!(
            out[0].z > 0 && out[1].z == 0 && out[2].z == 0,
            "stack on top"
        );
        for pl in &out {
            let leaf = t.leaf_of_window(root, pl.window).unwrap();
            assert_eq!(node_rect(&t, root, &p, leaf), Some(pl.rect));
        }
        p.focused = Some(l[0]);
        out.clear();
        compute(&t, root, &p, &mut out);
        assert!(out[0].z == 0 && out[1].z > 0, "master on top");
    }

    #[test]
    fn fullscreen_rect_with_and_without_outer_gaps() {
        let vis = Rect::new(0.0, 25.0, 1512.0, 957.0);
        let g = gaps(10.0, 8.0);
        assert_eq!(fullscreen_rect(vis, &g, true), vis);
        assert_eq!(
            fullscreen_rect(vis, &g, false),
            Rect::new(8.0, 33.0, 1496.0, 941.0)
        );
    }

    #[test]
    fn empty_or_dead_root_places_nothing() {
        let mut t = Tree::new();
        let root = t.new_root(Layout::HTiles);
        assert!(
            run(
                &t,
                root,
                Rect::new(0.0, 0.0, 10.0, 10.0),
                &Gaps::default(),
                None,
                0.0
            )
            .is_empty()
        );
        t.remove_root(root);
        assert!(
            run(
                &t,
                root,
                Rect::new(0.0, 0.0, 10.0, 10.0),
                &Gaps::default(),
                None,
                0.0
            )
            .is_empty()
        );
    }
}
