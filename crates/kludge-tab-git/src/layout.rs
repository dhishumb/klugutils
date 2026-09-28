//! The default view's geometry, lazygit-shaped: a left column of
//! stacked, content-sized panes and a right main pane (the Preview).
//!
//! Pure so the rules are unit-tested without a terminal.

use ratatui::layout::Rect;

/// A pane in the left column, top to bottom.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeftPane {
    Files,
    Branches,
    Commits,
    Stashes,
    Prs,
}

impl LeftPane {
    /// Top-to-bottom order; also the index into `layout_git`'s result.
    pub const ORDER: [LeftPane; 5] = [
        LeftPane::Files,
        LeftPane::Branches,
        LeftPane::Commits,
        LeftPane::Stashes,
        LeftPane::Prs,
    ];

    fn idx(self) -> usize {
        self as usize
    }
}

/// Rows each left pane has to show.
#[derive(Clone, Copy, Debug, Default)]
pub struct PaneCounts {
    pub files: usize,
    pub branches: usize,
    pub commits: usize,
    pub stashes: usize,
    pub prs: usize,
}

/// A pane's minimum: border, one line, border.
pub const MIN_PANE: u16 = 3;
/// Commits' minimum when there is room for it.
pub const MIN_COMMITS: u16 = 5;
/// Left column width: `max(LEFT_MIN_W, 38%)`, at most `LEFT_MAX_W`.
pub const LEFT_MIN_W: u16 = 34;
pub const LEFT_MAX_W: u16 = 60;

/// Left column width for a tab body `width` wide.
pub fn left_width(width: u16) -> u16 {
    let pct = (u32::from(width) * 38 / 100) as u16;
    pct.clamp(LEFT_MIN_W, LEFT_MAX_W).min(width)
}

/// Lay out the default view in `area`. Returns six rects: the five
/// [`LeftPane::ORDER`] panes, then the main (Preview) pane.
///
/// Rules: each left pane asks for `items + 2` rows (an empty pane
/// counts as one item), capped at Files 35% / Branches 25% of the
/// column, Stashes 6, PRs 8; Commits takes the remainder (at least
/// [`MIN_COMMITS`]). If the column can't fit that, unfocused panes
/// (Commits included) give up rows first, largest first, down to
/// [`MIN_PANE`]; the focused pane keeps its size unless even that is
/// not enough. `focus` is `None` while the main pane is focused.
pub fn layout_git(area: Rect, counts: PaneCounts, focus: Option<LeftPane>) -> Vec<Rect> {
    let lw = left_width(area.width);
    let h = area.height;
    let pct = |p: u32| ((u32::from(h) * p / 100) as u16).max(MIN_PANE);
    let caps = [pct(35), pct(25), u16::MAX, 6, 8];
    let items = [
        counts.files,
        counts.branches,
        counts.commits,
        counts.stashes,
        counts.prs,
    ];
    let mut rows = [0u16; 5];
    for i in 0..5 {
        let want = (items[i].max(1).min(u16::MAX as usize - 2) as u16) + 2;
        rows[i] = want.min(caps[i]).max(MIN_PANE);
    }
    let commits = LeftPane::Commits.idx();
    rows[commits] = MIN_COMMITS;

    let total = |r: &[u16; 5]| r.iter().map(|&x| u32::from(x)).sum::<u32>();
    let focused = focus.map(LeftPane::idx);
    // Unfocused panes shrink first, then the focused one.
    for pass_focused in [false, true] {
        while total(&rows) > u32::from(h) {
            let pick = (0..5)
                .filter(|&i| (Some(i) == focused) == pass_focused && rows[i] > MIN_PANE)
                .max_by_key(|&i| (rows[i], std::cmp::Reverse(i)));
            let Some(i) = pick else { break };
            rows[i] -= 1;
        }
    }
    if total(&rows) > u32::from(h) {
        // Not even `MIN_PANE` each: top to bottom until the column
        // runs out, the focused pane first.
        let mut left = h;
        let mut out = [0u16; 5];
        let order = focused
            .into_iter()
            .chain((0..5).filter(|&i| Some(i) != focused));
        for i in order {
            out[i] = rows[i].min(left);
            left -= out[i];
        }
        rows = out;
    } else {
        // Commits takes whatever is left.
        rows[commits] += h - total(&rows) as u16;
    }

    let mut out = Vec::with_capacity(6);
    let mut y = area.y;
    for r in rows {
        out.push(Rect::new(area.x, y, lw, r));
        y += r;
    }
    out.push(Rect::new(area.x + lw, area.y, area.width - lw, h));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heights(r: &[Rect]) -> Vec<u16> {
        r[..5].iter().map(|r| r.height).collect()
    }

    const TYPICAL: PaneCounts = PaneCounts {
        files: 6,
        branches: 3,
        commits: 40,
        stashes: 0,
        prs: 2,
    };

    #[test]
    fn wide_tab_is_content_sized_with_commits_taking_the_rest() {
        let r = layout_git(Rect::new(0, 0, 160, 50), TYPICAL, Some(LeftPane::Files));
        assert_eq!(heights(&r), vec![8, 5, 30, 3, 4]);
        assert!(r[..5].iter().all(|p| p.width == 60 && p.x == 0));
        assert_eq!(r[5], Rect::new(60, 0, 100, 50));
        // Stacked with no gaps.
        let ys: Vec<u16> = r[..5].iter().map(|p| p.y).collect();
        assert_eq!(ys, vec![0, 8, 13, 43, 46]);
    }

    #[test]
    fn small_tab_keeps_every_pane_at_least_three_and_sums_to_the_height() {
        for focus in [None, Some(LeftPane::Files), Some(LeftPane::Stashes)] {
            let r = layout_git(Rect::new(0, 0, 100, 30), TYPICAL, focus);
            let h = heights(&r);
            assert!(h.iter().all(|&x| x >= 3), "{h:?}");
            assert_eq!(h.iter().sum::<u16>(), 30);
            assert_eq!(r[0].width, 38);
            assert_eq!(r[5], Rect::new(38, 0, 62, 30));
        }
        let r = layout_git(Rect::new(0, 0, 100, 30), TYPICAL, None);
        assert_eq!(heights(&r), vec![8, 5, 10, 3, 4]);
    }

    #[test]
    fn focused_stashes_grow_to_their_cap_while_others_shrink() {
        let many = PaneCounts {
            stashes: 20,
            ..TYPICAL
        };
        // Room for everything: capped at 6 either way.
        let r = layout_git(Rect::new(0, 0, 160, 50), many, Some(LeftPane::Stashes));
        assert_eq!(r[3].height, 6);
        // A tight column: 7 (Files' 35% cap) + 5 + 5 + 6 + 4 = 27 asked of 22.
        let area = Rect::new(0, 0, 100, 22);
        let r = layout_git(area, many, Some(LeftPane::Stashes));
        let h = heights(&r);
        assert_eq!(h[3], 6, "focused pane keeps its cap: {h:?}");
        assert_eq!(h.iter().sum::<u16>(), 22);
        assert!(h.iter().all(|&x| x >= 3), "{h:?}");
        // Unfocused, Stashes gives rows up like the rest.
        let r = layout_git(area, many, Some(LeftPane::Files));
        let h = heights(&r);
        assert!(h[3] < 6, "{h:?}");
        assert_eq!(h[0], 7, "focused Files keeps its cap: {h:?}");
        assert_eq!(h.iter().sum::<u16>(), 22);
    }

    #[test]
    fn empty_panes_get_a_title_and_one_line() {
        let r = layout_git(Rect::new(0, 0, 120, 40), PaneCounts::default(), None);
        assert_eq!(heights(&r), vec![3, 3, 28, 3, 3]);
    }

    #[test]
    fn caps_hold_for_long_lists() {
        let big = PaneCounts {
            files: 500,
            branches: 500,
            commits: 500,
            stashes: 500,
            prs: 500,
        };
        let r = layout_git(Rect::new(0, 0, 200, 60), big, None);
        assert_eq!(heights(&r), vec![21, 15, 10, 6, 8]);
        assert_eq!(r[0].width, 60, "38% of 200 is capped at 60");
    }

    #[test]
    fn narrow_width_uses_the_minimum_column() {
        assert_eq!(left_width(80), 34);
        assert_eq!(left_width(20), 20, "never wider than the tab");
    }

    #[test]
    fn degenerate_heights_still_sum_to_the_height() {
        for h in 0..16 {
            let r = layout_git(Rect::new(0, 0, 100, h), TYPICAL, Some(LeftPane::Prs));
            assert_eq!(heights(&r).iter().sum::<u16>(), h, "h={h}");
        }
    }
}
