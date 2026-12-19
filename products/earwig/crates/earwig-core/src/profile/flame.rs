//! Flame graph layout, independent of any UI: rectangles in a unit-wide
//! coordinate space, one row per stack depth, callers above callees
//! (an icicle). A widget scales `x`/`width` to pixels.

use crate::model::CallNode;

/// One box of the flame graph.
#[derive(Clone, Debug, PartialEq)]
pub struct FlameRect {
    /// Row: 0 is the root of the laid-out subtree.
    pub depth: u32,
    /// Left edge, 0.0..1.0.
    pub x: f64,
    /// Share of the root's samples, 0.0..=1.0.
    pub width: f64,
    pub samples: u64,
    pub self_samples: u64,
    pub function: String,
    pub module: String,
    pub waiting: bool,
    pub thread: bool,
    /// Child indices from the laid-out root to this node; pass to
    /// [`subtree`] to zoom in on it.
    pub path: Vec<u32>,
}

/// Lay out `root` (usually a profile's call tree, or a zoomed subtree).
/// Boxes narrower than `min_width` (0.0..1.0) are left out with their
/// children. Children are placed busiest first, left to right.
pub fn flame_layout(root: &CallNode, min_width: f64) -> Vec<FlameRect> {
    let mut out = Vec::new();
    if root.samples == 0 {
        return out;
    }
    let total = root.samples as f64;
    let mut path = Vec::new();
    place(root, 0, 0.0, 1.0, total, min_width, &mut path, &mut out);
    out
}

#[allow(clippy::too_many_arguments)]
fn place(
    n: &CallNode,
    depth: u32,
    x: f64,
    max_width: f64,
    total: f64,
    min_width: f64,
    path: &mut Vec<u32>,
    out: &mut Vec<FlameRect>,
) {
    let width = (n.samples as f64 / total).min(max_width);
    if width < min_width || depth > 1024 {
        return;
    }
    out.push(FlameRect {
        depth,
        x,
        width,
        samples: n.samples,
        self_samples: n.self_samples,
        function: n.function.clone(),
        module: n.module.clone(),
        waiting: n.waiting,
        thread: n.thread,
        path: path.clone(),
    });
    let mut order: Vec<usize> = (0..n.children.len()).collect();
    order.sort_by(|&a, &b| n.children[b].samples.cmp(&n.children[a].samples));
    let mut cx = x;
    // Children never overflow the parent even if counts disagree.
    let limit = x + width;
    for i in order {
        let c = &n.children[i];
        if cx >= limit {
            break;
        }
        path.push(i as u32);
        place(c, depth + 1, cx, limit - cx, total, min_width, path, out);
        path.pop();
        cx += (c.samples as f64 / total).min(limit - cx);
    }
}

/// The node at `path` (child indices from `root`).
pub fn subtree<'a>(root: &'a CallNode, path: &[u32]) -> Option<&'a CallNode> {
    let mut n = root;
    for &i in path {
        n = n.children.get(i as usize)?;
    }
    Some(n)
}

/// `root` without the time spent waiting: nodes marked `waiting` (a
/// blocking call at the top of the stack) are removed and their samples
/// taken off every ancestor; nodes left with no samples go too. Shows
/// where the CPU went when most threads are idle.
pub fn busy_only(root: &CallNode) -> CallNode {
    fn strip(n: &CallNode) -> Option<CallNode> {
        if n.waiting {
            return None;
        }
        let mut out = CallNode {
            children: Vec::new(),
            ..n.clone()
        };
        let mut kept_child_samples = 0;
        for c in &n.children {
            if let Some(c) = strip(c) {
                kept_child_samples += c.samples;
                out.children.push(c);
            }
        }
        out.samples = out.self_samples.min(n.samples) + kept_child_samples;
        if out.samples == 0 {
            return None;
        }
        out.children.sort_by_key(|a| std::cmp::Reverse(a.samples));
        Some(out)
    }
    strip(root).unwrap_or_else(|| CallNode {
        children: Vec::new(),
        samples: 0,
        self_samples: 0,
        ..root.clone()
    })
}

/// Deepest row in a layout, plus one.
pub fn rows(layout: &[FlameRect]) -> u32 {
    layout.iter().map(|r| r.depth + 1).max().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> CallNode {
        let mut root = CallNode::leaf("", "all threads", 100);
        let mut main = CallNode::leaf("app", "main", 80);
        main.children = vec![
            CallNode::leaf("app", "small", 10),
            CallNode::leaf("app", "slow", 60),
            CallNode::leaf("app", "tiny", 1),
        ];
        main.self_samples = 9;
        root.children = vec![CallNode::leaf("libc", "idle", 20), main];
        root.self_samples = 0;
        root
    }

    #[test]
    fn busy_only_drops_waiting_time() {
        let mut t = tree();
        t.children[0].waiting = true;
        let b = busy_only(&t);
        assert_eq!(b.samples, 80);
        assert_eq!(b.children.len(), 1);
        assert_eq!(b.children[0].function, "main");
        // A thread that only waited disappears; one that never ran is empty.
        let mut only = CallNode::leaf("", "all threads", 5);
        only.self_samples = 0;
        let mut w = CallNode::leaf("libsystem_kernel.dylib", "__accept", 5);
        w.waiting = true;
        only.children = vec![w];
        let b = busy_only(&only);
        assert_eq!((b.samples, b.children.len()), (0, 0));
        assert!(flame_layout(&b, 0.0).len() <= 1);
    }

    #[test]
    fn widths_and_positions() {
        let l = flame_layout(&tree(), 0.0);
        assert_eq!(l.len(), 6);
        assert_eq!((l[0].depth, l[0].x, l[0].width), (0, 0.0, 1.0));
        // Busiest child first: main (0.8) at x=0, then idle (0.2) at 0.8.
        let main = l.iter().find(|r| r.function == "main").unwrap();
        assert_eq!((main.depth, main.x, main.width), (1, 0.0, 0.8));
        assert_eq!(main.path, vec![1]);
        let idle = l.iter().find(|r| r.function == "idle").unwrap();
        assert!((idle.x - 0.8).abs() < 1e-9);
        let slow = l.iter().find(|r| r.function == "slow").unwrap();
        assert_eq!((slow.depth, slow.x, slow.width), (2, 0.0, 0.6));
        let small = l.iter().find(|r| r.function == "small").unwrap();
        assert!((small.x - 0.6).abs() < 1e-9);
        // Children stay inside their parent.
        for r in &l {
            assert!(r.x >= 0.0 && r.x + r.width <= 1.0 + 1e-9, "{r:?}");
        }
        assert_eq!(rows(&l), 3);
        assert_eq!(subtree(&tree(), &slow.path).unwrap().function, "slow");
        assert!(subtree(&tree(), &[7]).is_none());
    }

    #[test]
    fn narrow_boxes_are_dropped_and_zoom_rescales() {
        let l = flame_layout(&tree(), 0.05);
        assert!(!l.iter().any(|r| r.function == "tiny"));
        let t = tree();
        let main = subtree(&t, &[1]).unwrap();
        let z = flame_layout(main, 0.0);
        assert_eq!(z[0].width, 1.0);
        let slow = z.iter().find(|r| r.function == "slow").unwrap();
        assert!((slow.width - 0.75).abs() < 1e-9);
        assert!(flame_layout(&CallNode::leaf("", "empty", 0), 0.0).is_empty());
    }

    #[test]
    fn inconsistent_counts_do_not_overflow() {
        let mut root = CallNode::leaf("", "r", 10);
        root.children = vec![CallNode::leaf("", "a", 8), CallNode::leaf("", "b", 8)];
        let l = flame_layout(&root, 0.0);
        for r in &l {
            assert!(r.x + r.width <= 1.0 + 1e-9, "{r:?}");
        }
    }
}
