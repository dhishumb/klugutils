use pyre_protocol::PaneId;

use crate::{PaneTree, Rect};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusDir {
    Left,
    Down,
    Up,
    Right,
}

/// Find the geometric neighbor of `from` in direction `dir` given the layout
/// computed for `rect`. None if there's no pane in that direction.
pub fn neighbor(tree: &PaneTree, from: PaneId, dir: FocusDir, rect: Rect) -> Option<PaneId> {
    neighbor_in(&tree.layout(rect), from, dir)
}

/// Same, over an explicit list of pane rects (tiled + floating).
pub fn neighbor_in(layout: &[(PaneId, Rect)], from: PaneId, dir: FocusDir) -> Option<PaneId> {
    let cur = layout.iter().find(|(id, _)| *id == from)?.1;
    let (cx, cy) = cur.center();

    let mut best: Option<(PaneId, i64)> = None;
    for (id, r) in layout {
        if *id == from {
            continue;
        }
        let (ox, oy) = r.center();
        let dx = ox - cx;
        let dy = oy - cy;
        let in_dir = match dir {
            FocusDir::Left => dx < 0 && dy.abs() <= dx.abs(),
            FocusDir::Right => dx > 0 && dy.abs() <= dx.abs(),
            FocusDir::Up => dy < 0 && dx.abs() <= dy.abs(),
            FocusDir::Down => dy > 0 && dx.abs() <= dy.abs(),
        };
        if !in_dir {
            continue;
        }
        let dist = (dx as i64) * (dx as i64) + (dy as i64) * (dy as i64);
        if best.is_none() || dist < best.as_ref().unwrap().1 {
            best = Some((*id, dist));
        }
    }
    best.map(|(id, _)| id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pyre_protocol::SplitDir;

    fn p(n: u64) -> PaneId {
        PaneId(n)
    }

    #[test]
    fn neighbor_right_of_left_pane() {
        let mut t = PaneTree::single(p(1));
        t.split(p(1), p(2), SplitDir::Vertical);
        let n = neighbor(&t, p(1), FocusDir::Right, Rect::new(0, 0, 80, 24));
        assert_eq!(n, Some(p(2)));
    }

    #[test]
    fn no_neighbor_off_edge() {
        let t = PaneTree::single(p(1));
        let n = neighbor(&t, p(1), FocusDir::Left, Rect::new(0, 0, 80, 24));
        assert_eq!(n, None);
    }

    #[test]
    fn neighbor_down_three_pane() {
        let mut t = PaneTree::single(p(1));
        t.split(p(1), p(2), SplitDir::Vertical);
        t.split(p(2), p(3), SplitDir::Horizontal); // pane 3 below pane 2
        let n = neighbor(&t, p(2), FocusDir::Down, Rect::new(0, 0, 80, 24));
        assert_eq!(n, Some(p(3)));
    }
}
