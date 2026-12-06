//! Pane marks as a window shows them. plyd keeps the marks (one per
//! pane: ✓ done, ✗ failed, • wants attention) and sends the whole set
//! whenever it changes (`ServerMsg::Marks`); this turns them into what a
//! tab, a session row and the corner badge say.
//!
//! - A tab shows one mark: its most urgent pane's (✗, then •, then ✓).
//! - A session row, and the badge, count: "2✗ • 3✓" — a count only
//!   when it is more than one, most urgent first.

use std::collections::HashMap;

use ply_protocol::{Mark, PaneId};

pub type Marks = HashMap<PaneId, Mark>;

pub fn symbol(m: Mark) -> &'static str {
    match m {
        Mark::Done => "✓",
        Mark::Failed => "✗",
        Mark::Attention => "•",
    }
}

fn urgency(m: Mark) -> u8 {
    match m {
        Mark::Failed => 3,
        Mark::Attention => 2,
        Mark::Done => 1,
    }
}

/// The mark a tab of these panes shows.
pub fn worst<'a>(panes: impl IntoIterator<Item = &'a PaneId>, marks: &Marks) -> Option<Mark> {
    panes
        .into_iter()
        .filter_map(|p| marks.get(p).copied())
        .max_by_key(|m| urgency(*m))
}

/// How many panes carry each mark.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Tally {
    pub failed: u32,
    pub attention: u32,
    pub done: u32,
}

impl Tally {
    pub fn of<'a>(panes: impl IntoIterator<Item = &'a PaneId>, marks: &Marks) -> Self {
        let mut t = Tally::default();
        for m in panes.into_iter().filter_map(|p| marks.get(p)) {
            match m {
                Mark::Failed => t.failed += 1,
                Mark::Attention => t.attention += 1,
                Mark::Done => t.done += 1,
            }
        }
        t
    }

    /// `[("2✗", Failed), ("•", Attention), ("3✓", Done)]`, most urgent
    /// first; a mark nobody has is left out.
    pub fn parts(&self) -> Vec<(String, Mark)> {
        [
            (self.failed, Mark::Failed),
            (self.attention, Mark::Attention),
            (self.done, Mark::Done),
        ]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, m)| {
            let text = if n == 1 {
                symbol(m).to_string()
            } else {
                format!("{n}{}", symbol(m))
            };
            (text, m)
        })
        .collect()
    }
}

/// Every pane of a tab as the layout has it: tiled, stacked and floating.
pub fn tab_panes(w: &ply_protocol::WindowSnapshot) -> Vec<PaneId> {
    let mut v = ply_mux::leaves(&ply_mux::from_wire(&w.tree));
    v.extend(w.floating.iter().map(|f| f.pane));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marks(v: &[(u64, Mark)]) -> Marks {
        v.iter().map(|(p, m)| (PaneId(*p), *m)).collect()
    }

    #[test]
    fn a_tab_shows_its_most_urgent_pane() {
        let m = marks(&[(1, Mark::Done), (2, Mark::Attention), (3, Mark::Failed)]);
        assert_eq!(worst(&[PaneId(1)], &m), Some(Mark::Done));
        assert_eq!(worst(&[PaneId(1), PaneId(2)], &m), Some(Mark::Attention));
        assert_eq!(
            worst(&[PaneId(2), PaneId(3), PaneId(1)], &m),
            Some(Mark::Failed)
        );
        assert_eq!(worst(&[PaneId(9)], &m), None);
    }

    #[test]
    fn a_session_counts_its_marks() {
        let m = marks(&[
            (1, Mark::Done),
            (2, Mark::Done),
            (3, Mark::Failed),
            (4, Mark::Attention),
            (5, Mark::Done),
        ]);
        let all: Vec<PaneId> = (1..=6).map(PaneId).collect();
        let t = Tally::of(&all, &m);
        assert_eq!(
            t,
            Tally {
                failed: 1,
                attention: 1,
                done: 3
            }
        );
        let text: Vec<String> = t.parts().into_iter().map(|(s, _)| s).collect();
        assert_eq!(text, ["✗", "•", "3✓"]);
        assert_eq!(Tally::of(&[PaneId(6)], &m), Tally::default());
        assert!(Tally::default().parts().is_empty());
    }

    #[test]
    fn a_tabs_panes_include_floats_and_stacks() {
        let w = ply_protocol::WindowSnapshot {
            name: "1".into(),
            tree: ply_protocol::TreeNode::Split {
                dir: ply_protocol::SplitDir::Vertical,
                ratio: 0.5,
                a: Box::new(ply_protocol::TreeNode::Leaf(PaneId(1))),
                b: Box::new(ply_protocol::TreeNode::Stack {
                    panes: vec![PaneId(2), PaneId(3)],
                    active: 0,
                }),
            },
            focused: PaneId(1),
            zoomed: None,
            sync: false,
            floating: vec![ply_protocol::FloatSnapshot {
                pane: PaneId(4),
                x: 0,
                y: 0,
                w: 10,
                h: 5,
            }],
            floating_visible: false,
            master: false,
            masters: 1,
        };
        let mut p = tab_panes(&w);
        p.sort();
        assert_eq!(p, [PaneId(1), PaneId(2), PaneId(3), PaneId(4)]);
    }
}
