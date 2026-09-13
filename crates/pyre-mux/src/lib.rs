// Pane tree + layout math for the multiplexer.
//
// A `PaneTree` is either a leaf holding a `PaneId` or a split with a direction
// and a 0..1 ratio. Layouts are computed against a `Rect` and yield each leaf's
// cell-space rectangle.

use pyre_protocol::{PaneId, SplitDir};

mod tree;
pub use tree::PaneTree;

mod navigation;
pub use navigation::{FocusDir, neighbor, neighbor_in};
pub use tree::{StackBar, stack_bars};

/// Rect in cell coordinates (cols, rows). Origin top-left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
}

impl Rect {
    pub fn new(x: u16, y: u16, w: u16, h: u16) -> Self {
        Self { x, y, w, h }
    }

    pub fn center(&self) -> (i32, i32) {
        (
            (self.x as i32 + self.w as i32 / 2),
            (self.y as i32 + self.h as i32 / 2),
        )
    }
}

pub fn split_rect(rect: Rect, dir: SplitDir, ratio: f32) -> (Rect, Rect) {
    let ratio = ratio.clamp(0.05, 0.95);
    match dir {
        // Horizontal split = horizontal split line ⇒ stacked vertically.
        SplitDir::Horizontal => {
            let a_h = ((rect.h as f32 * ratio).round() as u16)
                .max(1)
                .min(rect.h.saturating_sub(1).max(1));
            let b_h = rect.h.saturating_sub(a_h);
            (
                Rect::new(rect.x, rect.y, rect.w, a_h),
                Rect::new(rect.x, rect.y + a_h, rect.w, b_h),
            )
        }
        // Vertical split = vertical split line ⇒ side-by-side.
        SplitDir::Vertical => {
            let a_w = ((rect.w as f32 * ratio).round() as u16)
                .max(1)
                .min(rect.w.saturating_sub(1).max(1));
            let b_w = rect.w.saturating_sub(a_w);
            (
                Rect::new(rect.x, rect.y, a_w, rect.h),
                Rect::new(rect.x + a_w, rect.y, b_w, rect.h),
            )
        }
    }
}

/// Convert the in-memory tree to the wire form used in the protocol.
pub fn to_wire(tree: &PaneTree) -> pyre_protocol::TreeNode {
    match tree {
        PaneTree::Leaf(id) => pyre_protocol::TreeNode::Leaf(*id),
        PaneTree::Split { dir, ratio, a, b } => pyre_protocol::TreeNode::Split {
            dir: *dir,
            ratio: *ratio,
            a: Box::new(to_wire(a)),
            b: Box::new(to_wire(b)),
        },
        PaneTree::Stack { panes, active } => pyre_protocol::TreeNode::Stack {
            panes: panes.clone(),
            active: *active,
        },
    }
}

/// Build the in-memory tree from the wire form.
pub fn from_wire(node: &pyre_protocol::TreeNode) -> PaneTree {
    match node {
        pyre_protocol::TreeNode::Leaf(id) => PaneTree::Leaf(*id),
        pyre_protocol::TreeNode::Split { dir, ratio, a, b } => PaneTree::Split {
            dir: *dir,
            ratio: *ratio,
            a: Box::new(from_wire(a)),
            b: Box::new(from_wire(b)),
        },
        pyre_protocol::TreeNode::Stack { panes, active } => PaneTree::Stack {
            panes: panes.clone(),
            active: (*active).min(panes.len().saturating_sub(1)),
        },
    }
}

pub fn leaves(tree: &PaneTree) -> Vec<PaneId> {
    let mut out = Vec::new();
    walk(tree, &mut |id| out.push(id));
    out
}

fn walk<F: FnMut(PaneId)>(tree: &PaneTree, f: &mut F) {
    match tree {
        PaneTree::Leaf(id) => f(*id),
        PaneTree::Split { a, b, .. } => {
            walk(a, f);
            walk(b, f);
        }
        PaneTree::Stack { panes, .. } => {
            for id in panes {
                f(*id);
            }
        }
    }
}
