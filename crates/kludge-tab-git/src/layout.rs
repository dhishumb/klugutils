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
/// A pane that gives rows away keeps at least this share of the column
/// height (and at least [`MIN_KEEP`] rows, and its own `items + 2`).
pub const KEEP_PCT: u32 = 25;
/// A giving pane's row floor, so it never reads as a sliver.
pub const MIN_KEEP: u16 = 4;
/// Left column width: `max(LEFT_MIN_W, 38%)`, at most `LEFT_MAX_W`.
pub const LEFT_MIN_W: u16 = 34;
pub const LEFT_MAX_W: u16 = 60;
/// From this tab width on, the view has three columns.
pub const THREE_COL_MIN_W: u16 = 180;

/// Left column width for a tab body `width` wide.
pub fn left_width(width: u16) -> u16 {
    let pct = (u32::from(width) * 38 / 100) as u16;
    pct.clamp(LEFT_MIN_W, LEFT_MAX_W).min(width)
}

/// Whether `layout_git` lays `area` out in three columns (Branches /
/// Log, then Status / Stashes / PRs, then the Preview).
pub fn layout_git_is_three_column(area: Rect) -> bool {
    area.width >= THREE_COL_MIN_W
}

/// The columns the left panes stack in, top to bottom: one column
/// below [`THREE_COL_MIN_W`], two from it on (Branches / Log, then
/// Status / Stashes / PRs).
pub fn columns(three: bool) -> &'static [&'static [LeftPane]] {
    const ONE: &[&[LeftPane]] = &[&LeftPane::ORDER];
    const TWO: &[&[LeftPane]] = &[
        &[LeftPane::Branches, LeftPane::Commits],
        &[LeftPane::Files, LeftPane::Stashes, LeftPane::Prs],
    ];
    if three { TWO } else { ONE }
}

/// Which of [`columns`] `pane` is in.
pub fn column_of(pane: LeftPane, three: bool) -> usize {
    columns(three)
        .iter()
        .position(|c| c.contains(&pane))
        .unwrap_or(0)
}

/// Rows per pane for one stacked column `h` tall when it can't give
/// every pane [`MIN_PANE`]: the focused pane is filled first, then top
/// to bottom.
fn squeeze(h: u16, n: usize, focus: Option<usize>) -> Vec<u16> {
    let mut left = h;
    let mut out = vec![0u16; n];
    let order = focus
        .into_iter()
        .filter(|&f| f < n)
        .chain((0..n).filter(|&i| Some(i) != focus));
    for i in order {
        out[i] = MIN_PANE.min(left);
        left -= out[i];
    }
    out
}

/// Split `total` over `weights` in proportion, each part at most its
/// weight (`total` must not exceed their sum). Remainders go to the
/// largest fractions first, then the earlier index.
fn apportion(total: u32, weights: &[u32]) -> Vec<u32> {
    let sum: u32 = weights.iter().sum();
    if sum == 0 {
        return vec![0; weights.len()];
    }
    let mut out: Vec<u32> = weights
        .iter()
        .map(|&w| (u64::from(total) * u64::from(w) / u64::from(sum)) as u32)
        .collect();
    let mut left = total - out.iter().sum::<u32>();
    let mut order: Vec<usize> = (0..weights.len()).collect();
    order.sort_by_key(|&i| {
        let frac = u64::from(total) * u64::from(weights[i]) % u64::from(sum);
        (std::cmp::Reverse(frac), i)
    });
    for i in order.into_iter().cycle() {
        if left == 0 {
            break;
        }
        if out[i] < weights[i] {
            out[i] += 1;
            left -= 1;
        }
    }
    out
}

/// Rows per pane for one stacked column `h` tall, `items[i]` rows each
/// to show. Every pane starts with an equal share (the remainder to the
/// bottom panes). A pane whose `items + 2` (an empty pane counts one
/// item) is over its share is hungry; one under it gives rows to the
/// hungry ones, down to `max(items + 2, KEEP_PCT of h, MIN_KEEP)`, and
/// the hungry receive in proportion to their overflow. With nothing
/// hungry the shares stay equal. Under [`MIN_PANE`] rows each, see
/// [`squeeze`].
fn balance(h: u16, items: &[usize], focus: Option<usize>) -> Vec<u16> {
    let n = items.len();
    if n == 0 {
        return Vec::new();
    }
    if u32::from(h) < u32::from(MIN_PANE) * n as u32 {
        return squeeze(h, n, focus);
    }
    let h32 = u32::from(h);
    let base = h32 / n as u32;
    let extra = (h32 % n as u32) as usize;
    let mut rows: Vec<u32> = (0..n).map(|i| base + u32::from(i >= n - extra)).collect();
    let need: Vec<u32> = items
        .iter()
        .map(|&c| c.max(1).min(u32::MAX as usize - 2) as u32 + 2)
        .collect();
    let keep = (h32 * KEEP_PCT / 100).max(u32::from(MIN_KEEP));
    let overflow: Vec<u32> = (0..n).map(|i| need[i].saturating_sub(rows[i])).collect();
    let spare: Vec<u32> = (0..n)
        .map(|i| {
            if need[i] < rows[i] {
                rows[i].saturating_sub(need[i].max(keep))
            } else {
                0
            }
        })
        .collect();
    let moved = overflow.iter().sum::<u32>().min(spare.iter().sum());
    let take = apportion(moved, &spare);
    let give = apportion(moved, &overflow);
    for i in 0..n {
        rows[i] = rows[i] - take[i] + give[i];
    }
    rows.into_iter().map(|r| r as u16).collect()
}

/// Lay out the default view in `area`. Returns six rects: the five
/// [`LeftPane::ORDER`] panes, then the main (Preview) pane — in the
/// same order in both modes.
///
/// Below [`THREE_COL_MIN_W`] (two columns): one left column,
/// [`left_width`] wide, stacking all five panes. From it on: column 1
/// (30%, at least 34) stacks Branches over Commits, column 2 (22%, at
/// least 34) stacks Files, Stashes and PRs; the main pane gets the rest
/// of the width. Heights in every column come from `balance`: equal
/// shares that bend toward the panes with more items than rows, while
/// the others keep at least `max(items + 2, `[`KEEP_PCT`]` of the
/// height, `[`MIN_KEEP`]`)`. A column too short for [`MIN_PANE`] rows
/// each fills the focused pane first, then top to bottom. `focus` is
/// `None` while the main pane is focused.
pub fn layout_git(area: Rect, counts: PaneCounts, focus: Option<LeftPane>) -> Vec<Rect> {
    let h = area.height;
    let items = [
        counts.files,
        counts.branches,
        counts.commits,
        counts.stashes,
        counts.prs,
    ];
    let three = layout_git_is_three_column(area);
    let widths: Vec<u16> = if three {
        let side = |p: u32| ((u32::from(area.width) * p / 100) as u16).max(LEFT_MIN_W);
        vec![side(30), side(22)]
    } else {
        vec![left_width(area.width)]
    };
    let mut rects = [Rect::default(); 5];
    let mut x = area.x;
    for (col, &w) in columns(three).iter().zip(widths.iter()) {
        let col_items: Vec<usize> = col.iter().map(|p| items[p.idx()]).collect();
        let col_focus = focus.and_then(|f| col.iter().position(|&p| p == f));
        let mut y = area.y;
        for (&p, r) in col.iter().zip(balance(h, &col_items, col_focus)) {
            rects[p.idx()] = Rect::new(x, y, w, r);
            y += r;
        }
        x += w;
    }
    let mut out = rects.to_vec();
    out.push(Rect::new(x, area.y, area.width - (x - area.x), h));
    out
}

/// A vertical move in the left column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Up,
    Down,
}

/// Where `Down` / `Up` from row `cursor` of a `len`-row pane goes when
/// it leaves the pane: `Some(next)` for the pane below (from the last
/// row) or above (from the first row) in the same column, `None` to
/// stay and move within the pane. An empty pane (`len == 0`) is on its
/// first and last row at once. Panes move within [`columns`]`(three)`.
pub fn next_pane(
    focus: LeftPane,
    cursor: usize,
    len: usize,
    dir: Dir,
    three: bool,
) -> Option<LeftPane> {
    let col = columns(three)[column_of(focus, three)];
    let at = col.iter().position(|&p| p == focus)?;
    match dir {
        Dir::Down if cursor + 1 >= len => col.get(at + 1).copied(),
        Dir::Up if cursor == 0 => at.checked_sub(1).map(|i| col[i]),
        _ => None,
    }
}

/// The pane in column `col` of the three-column view whose rows cover
/// screen row `row`, else that column's top pane. `rects` is
/// [`layout_git`]'s result.
pub fn pane_at_row(rects: &[Rect], col: usize, row: u16) -> LeftPane {
    let panes = columns(true)[col.min(1)];
    panes
        .iter()
        .copied()
        .find(|p| {
            rects
                .get(p.idx())
                .is_some_and(|r| r.height > 0 && row >= r.y && row < r.y + r.height)
        })
        .unwrap_or(panes[0])
}

/// Screen row of row `cursor` in a bordered list drawn in `rect` with a
/// fresh `ListState` (ratatui scrolls just enough to show it).
pub fn cursor_screen_row(rect: Rect, cursor: usize) -> u16 {
    let inner = rect.height.saturating_sub(2);
    let off = (cursor.min(usize::from(inner.saturating_sub(1)))) as u16;
    rect.y + 1.min(rect.height) + off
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
    fn narrow_width_uses_the_minimum_column() {
        assert_eq!(left_width(80), 34);
        assert_eq!(left_width(20), 20, "never wider than the tab");
    }

    const SCREENSHOT: PaneCounts = PaneCounts {
        files: 6,
        branches: 4,
        commits: 60,
        stashes: 0,
        prs: 7,
    };

    #[test]
    fn three_columns_start_at_180_with_34_col_minimums() {
        let r = layout_git(Rect::new(0, 0, 180, 50), SCREENSHOT, None);
        let xs: Vec<(u16, u16)> = r.iter().map(|p| (p.x, p.width)).collect();
        assert_eq!(xs[1], (0, 54));
        assert_eq!(xs[0], (54, 39));
        assert_eq!(xs[3], (54, 39));
        assert_eq!(xs[5], (93, 87));
        let r = layout_git(Rect::new(0, 0, 179, 50), SCREENSHOT, None);
        assert!(!layout_git_is_three_column(Rect::new(0, 0, 179, 50)));
        assert!(r[..5].iter().all(|p| p.x == 0 && p.width == 60), "{r:?}");
        assert_eq!(r[5], Rect::new(60, 0, 119, 50));
    }

    #[test]
    fn three_column_heights_sum_to_the_height_at_any_size() {
        for h in 0..70 {
            for focus in [None, Some(LeftPane::Files), Some(LeftPane::Prs)] {
                let r = layout_git(Rect::new(0, 0, 250, h), SCREENSHOT, focus);
                assert_eq!(r[1].height + r[2].height, h, "col 1 h={h}");
                assert_eq!(r[0].height + r[3].height + r[4].height, h, "col 2 h={h}");
            }
        }
    }

    #[test]
    fn three_columns_start_even_and_hold_short_panes_at_a_quarter() {
        let area = Rect::new(0, 0, 250, 65);
        assert!(layout_git_is_three_column(area));
        let r = layout_git(area, SCREENSHOT, Some(LeftPane::Files));
        assert_eq!(
            r,
            vec![
                Rect::new(75, 0, 55, 21),  // Status: a third
                Rect::new(0, 0, 75, 16),   // Branches: held at 25% of 65
                Rect::new(0, 16, 75, 49),  // Log: its half + Branches' spare
                Rect::new(75, 21, 55, 22), // Stashes: empty, still a third
                Rect::new(75, 43, 55, 22), // PRs: 7 fit, nothing hungry
                Rect::new(130, 0, 120, 65),
            ]
        );
        // Focus doesn't move anything.
        assert_eq!(layout_git(area, SCREENSHOT, None), r);
    }

    #[test]
    fn three_column_hungry_panes_take_what_short_ones_can_spare() {
        let area = Rect::new(0, 0, 250, 65);
        let lots = PaneCounts {
            files: 30,
            stashes: 20,
            prs: 2,
            ..SCREENSHOT
        };
        // Thirds 21 / 22 / 22. Status wants 32 (11 over), Stashes want
        // exactly their 22, 2 PRs want 4: PRs give 6, down to 25% (16).
        let r = layout_git(area, lots, None);
        assert_eq!(r[0], Rect::new(75, 0, 55, 27));
        assert_eq!(r[3], Rect::new(75, 27, 55, 22));
        assert_eq!(r[4], Rect::new(75, 49, 55, 16));
        // Two hungry panes share in proportion to their overflow:
        // Status 11 over, Stashes 30 - 22 + 2 = 10 over, 6 to share.
        let r = layout_git(
            area,
            PaneCounts {
                stashes: 30,
                ..lots
            },
            None,
        );
        assert_eq!([r[0].height, r[3].height, r[4].height], [24, 25, 16]);
        // Everyone hungry: nobody gives, thirds stay.
        let r = layout_git(area, PaneCounts { prs: 50, ..lots }, None);
        assert_eq!([r[0].height, r[3].height, r[4].height], [21, 22, 22]);
        // A full pane keeps its own items + 2 when that beats 25%.
        let r = layout_git(area, PaneCounts { prs: 18, ..lots }, None);
        assert_eq!([r[0].height, r[3].height, r[4].height], [23, 22, 20]);
        // Column 1: many branches over a long log stay 50/50.
        let r = layout_git(
            area,
            PaneCounts {
                branches: 50,
                ..lots
            },
            None,
        );
        assert_eq!((r[1].height, r[2].height), (32, 33));
    }

    #[test]
    fn two_columns_split_the_left_column_in_fifths() {
        let short = PaneCounts {
            files: 2,
            branches: 3,
            commits: 5,
            stashes: 0,
            prs: 1,
        };
        let r = layout_git(Rect::new(0, 0, 160, 50), short, Some(LeftPane::Files));
        let h = heights(&r);
        assert_eq!(h, vec![10, 10, 10, 10, 10]);
        let (lo, hi) = (h.iter().min().unwrap(), h.iter().max().unwrap());
        assert!(hi - lo <= 3, "{h:?}");
        assert!(r[..5].iter().all(|p| p.width == 60 && p.x == 0));
        assert_eq!(r[5], Rect::new(60, 0, 100, 50));
        let ys: Vec<u16> = r[..5].iter().map(|p| p.y).collect();
        assert_eq!(ys, vec![0, 10, 20, 30, 40]);
        // A fifth (20%) is under the 25% a giving pane keeps, so a long
        // Log gets no more than its fifth here.
        let r = layout_git(Rect::new(0, 0, 160, 50), TYPICAL, None);
        assert_eq!(heights(&r), vec![10, 10, 10, 10, 10]);
        // The remainder goes to the bottom panes.
        let r = layout_git(Rect::new(0, 0, 100, 33), TYPICAL, None);
        assert_eq!(heights(&r), vec![6, 6, 7, 7, 7]);
        assert_eq!(r[0].width, 38);
    }

    #[test]
    fn short_columns_keep_three_rows_each_then_fill_the_focused_pane() {
        let r = layout_git(Rect::new(0, 0, 100, 15), TYPICAL, Some(LeftPane::Prs));
        assert_eq!(heights(&r), vec![3, 3, 3, 3, 3]);
        let r = layout_git(Rect::new(0, 0, 100, 10), TYPICAL, Some(LeftPane::Prs));
        assert_eq!(heights(&r), vec![3, 3, 1, 0, 3]);
        let r = layout_git(Rect::new(0, 0, 100, 10), TYPICAL, None);
        assert_eq!(heights(&r), vec![3, 3, 3, 1, 0]);
    }

    #[test]
    fn next_pane_crosses_only_at_the_edges() {
        use LeftPane::*;
        let two = false;
        assert_eq!(next_pane(Files, 5, 6, Dir::Down, two), Some(Branches));
        assert_eq!(next_pane(Files, 4, 6, Dir::Down, two), None);
        assert_eq!(next_pane(Commits, 39, 40, Dir::Down, two), Some(Stashes));
        assert_eq!(next_pane(Stashes, 0, 0, Dir::Down, two), Some(Prs), "empty");
        assert_eq!(
            next_pane(Stashes, 0, 0, Dir::Up, two),
            Some(Commits),
            "empty"
        );
        assert_eq!(
            next_pane(Prs, 1, 2, Dir::Down, two),
            None,
            "bottom of the stack"
        );
        assert_eq!(
            next_pane(Files, 0, 6, Dir::Up, two),
            None,
            "top of the stack"
        );
        assert_eq!(next_pane(Prs, 0, 2, Dir::Up, two), Some(Stashes));
        assert_eq!(next_pane(Branches, 1, 3, Dir::Up, two), None);
        // Three columns: moves stay inside a column — Branches > Log,
        // Status > Stashes > PRs.
        let three = true;
        assert_eq!(next_pane(Commits, 39, 40, Dir::Down, three), None);
        assert_eq!(next_pane(Branches, 0, 3, Dir::Up, three), None);
        assert_eq!(next_pane(Branches, 2, 3, Dir::Down, three), Some(Commits));
        assert_eq!(next_pane(Commits, 0, 40, Dir::Up, three), Some(Branches));
        assert_eq!(next_pane(Files, 0, 6, Dir::Up, three), None);
        assert_eq!(next_pane(Files, 5, 6, Dir::Down, three), Some(Stashes));
        assert_eq!(next_pane(Stashes, 0, 0, Dir::Up, three), Some(Files));
        assert_eq!(next_pane(Stashes, 0, 0, Dir::Down, three), Some(Prs));
        assert_eq!(next_pane(Prs, 1, 2, Dir::Down, three), None);
    }

    #[test]
    fn pane_at_row_picks_the_overlapping_pane_or_the_top_one() {
        let r = layout_git(Rect::new(0, 0, 250, 65), SCREENSHOT, None);
        assert_eq!(pane_at_row(&r, 1, 50), LeftPane::Prs);
        assert_eq!(pane_at_row(&r, 1, 1), LeftPane::Files);
        assert_eq!(pane_at_row(&r, 1, 30), LeftPane::Stashes);
        assert_eq!(pane_at_row(&r, 0, 30), LeftPane::Commits);
        assert_eq!(pane_at_row(&r, 0, 3), LeftPane::Branches);
        assert_eq!(pane_at_row(&r, 0, 200), LeftPane::Branches, "off the end");
        assert_eq!(pane_at_row(&r, 1, 200), LeftPane::Files, "off the end");
    }

    #[test]
    fn cursor_screen_row_follows_list_scrolling() {
        let r = Rect::new(0, 14, 75, 51);
        assert_eq!(cursor_screen_row(r, 0), 15);
        assert_eq!(cursor_screen_row(r, 16), 31);
        // 49 inner rows: past them the list scrolls, cursor on the last.
        assert_eq!(cursor_screen_row(r, 59), 63);
    }

    #[test]
    fn degenerate_heights_still_sum_to_the_height() {
        for h in 0..16 {
            let r = layout_git(Rect::new(0, 0, 100, h), TYPICAL, Some(LeftPane::Prs));
            assert_eq!(heights(&r).iter().sum::<u16>(), h, "h={h}");
        }
    }
}
