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
/// From this tab width on, the view has three columns.
pub const THREE_COL_MIN_W: u16 = 180;
/// Commits' share of a two-column left column once Stashes / PRs still
/// have rows to show.
pub const COMMITS_MAX_PCT: u32 = 60;
/// Three-column caps, as shares of the column height: Branches in
/// column 1, Status and Stashes in column 2.
pub const BRANCHES_MAX_PCT: u32 = 30;
pub const STATUS_MAX_PCT: u32 = 40;
pub const STASHES_MAX_PCT: u32 = 25;
/// Status' minimum in the three-column view, so it never reads as a
/// sliver.
pub const MIN_STATUS: u16 = 4;
/// PRs' minimum in the three-column view.
pub const MIN_PRS: u16 = 5;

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

/// Rows per pane for one stacked column `h` tall. `want[i]` is already
/// capped and at least [`MIN_PANE`]; `rest` takes whatever is left (it
/// starts at `rest_min`). Unfocused panes shrink first, largest first,
/// down to [`MIN_PANE`]; then the focused one. Below that, top to
/// bottom with the focused pane first.
fn stack(h: u16, want: &[u16], rest: usize, rest_min: u16, focus: Option<usize>) -> Vec<u16> {
    let n = want.len();
    let mut rows = want.to_vec();
    rows[rest] = rest_min;
    let total = |r: &[u16]| r.iter().map(|&x| u32::from(x)).sum::<u32>();
    for pass_focused in [false, true] {
        while total(&rows) > u32::from(h) {
            let pick = (0..n)
                .filter(|&i| (Some(i) == focus) == pass_focused && rows[i] > MIN_PANE)
                .max_by_key(|&i| (rows[i], std::cmp::Reverse(i)));
            let Some(i) = pick else { break };
            rows[i] -= 1;
        }
    }
    if total(&rows) > u32::from(h) {
        let mut left = h;
        let mut out = vec![0u16; n];
        let order = focus
            .into_iter()
            .chain((0..n).filter(|&i| Some(i) != focus));
        for i in order {
            out[i] = rows[i].min(left);
            left -= out[i];
        }
        out
    } else {
        rows[rest] += h - total(&rows) as u16;
        rows
    }
}

/// `items + 2` rows (an empty pane counts one item), capped at `cap`,
/// at least [`MIN_PANE`].
fn want_rows(items: usize, cap: u16) -> u16 {
    let want = (items.max(1).min(u16::MAX as usize - 2) as u16) + 2;
    want.min(cap).max(MIN_PANE)
}

/// Lay out the default view in `area`. Returns six rects: the five
/// [`LeftPane::ORDER`] panes, then the main (Preview) pane — in the
/// same order in both modes.
///
/// Below [`THREE_COL_MIN_W`] (two columns): the left column is
/// [`left_width`] wide; each left pane asks for `items + 2` rows (an
/// empty pane counts as one item), capped at Files 35% / Branches 25%
/// of the column, Stashes 6, PRs 8; Commits takes the remainder (at
/// least [`MIN_COMMITS`]) but at most [`COMMITS_MAX_PCT`] while Stashes /
/// PRs have rows left to show — they take the surplus up to their
/// counts, the rest goes back to Commits. If the column can't fit that,
/// unfocused panes (Commits included) give up rows first, largest first,
/// down to [`MIN_PANE`]; the focused pane keeps its size unless even
/// that is not enough. `focus` is `None` while the main pane is focused.
///
/// From [`THREE_COL_MIN_W`] on: column 1 (30%, at least 34) stacks
/// Branches (content-sized, at most [`BRANCHES_MAX_PCT`]) over
/// Commits, which take the rest. Column 2 (22%, at least 34) stacks
/// Files (content-sized, at most [`STATUS_MAX_PCT`], at least
/// [`MIN_STATUS`]), Stashes (content-sized, at most
/// [`STASHES_MAX_PCT`]) and PRs, which take the rest (at least
/// [`MIN_PRS`]); rows PRs don't need go back to Files, then Stashes, up
/// to their counts. The main pane gets the remaining width.
pub fn layout_git(area: Rect, counts: PaneCounts, focus: Option<LeftPane>) -> Vec<Rect> {
    let h = area.height;
    let pct = |p: u32| ((u32::from(h) * p / 100) as u16).max(MIN_PANE);
    let items = [
        counts.files,
        counts.branches,
        counts.commits,
        counts.stashes,
        counts.prs,
    ];
    let focused = focus.map(LeftPane::idx);
    let commits = LeftPane::Commits.idx();
    let mut out = Vec::with_capacity(6);

    if layout_git_is_three_column(area) {
        let side = |p: u32| ((u32::from(area.width) * p / 100) as u16).max(LEFT_MIN_W);
        let (w1, w2) = (side(30), side(22));
        let col_focus = |col: &[LeftPane]| focus.and_then(|f| col.iter().position(|&p| p == f));
        let [c1, c2] = columns(true) else {
            unreachable!()
        };
        let want1 = [
            want_rows(counts.branches, pct(BRANCHES_MAX_PCT)),
            MIN_COMMITS,
        ];
        let rows1 = stack(h, &want1, 1, MIN_COMMITS, col_focus(c1));
        let want2 = [
            want_rows(counts.files, pct(STATUS_MAX_PCT)).max(MIN_STATUS),
            want_rows(counts.stashes, pct(STASHES_MAX_PCT)),
            MIN_PRS,
        ];
        let mut rows2 = stack(h, &want2, 2, MIN_PRS, col_focus(c2));
        // PRs past what they show hand rows back to Files, then Stashes,
        // up to their counts.
        let keep = want_rows(counts.prs, u16::MAX).max(MIN_PRS);
        let mut surplus = rows2[2].saturating_sub(keep);
        let full = [
            want_rows(counts.files, u16::MAX).max(MIN_STATUS),
            want_rows(counts.stashes, u16::MAX),
        ];
        for i in 0..2 {
            let give = full[i].saturating_sub(rows2[i]).min(surplus);
            rows2[i] += give;
            rows2[2] -= give;
            surplus -= give;
        }
        let mut rects = [Rect::default(); 5];
        for (col, rows, x, w) in [(c1, &rows1, area.x, w1), (c2, &rows2, area.x + w1, w2)] {
            let mut y = area.y;
            for (&p, &r) in col.iter().zip(rows.iter()) {
                rects[p.idx()] = Rect::new(x, y, w, r);
                y += r;
            }
        }
        out.extend(rects);
        out.push(Rect::new(area.x + w1 + w2, area.y, area.width - w1 - w2, h));
        return out;
    }

    let lw = left_width(area.width);
    let caps = [pct(35), pct(25), u16::MAX, 6, 8];
    let want: Vec<u16> = (0..5).map(|i| want_rows(items[i], caps[i])).collect();
    let mut rows = stack(h, &want, commits, MIN_COMMITS, focused);
    // Commits past its share hands rows to Stashes / PRs still short of
    // their counts; whatever they don't need goes back.
    let cap = (u32::from(h) * COMMITS_MAX_PCT / 100) as u16;
    if rows[commits] > cap.max(MIN_COMMITS) {
        let mut surplus = rows[commits] - cap.max(MIN_COMMITS);
        rows[commits] -= surplus;
        for i in [LeftPane::Stashes.idx(), LeftPane::Prs.idx()] {
            let full = want_rows(items[i], u16::MAX);
            let give = full.saturating_sub(rows[i]).min(surplus);
            rows[i] += give;
            surplus -= give;
        }
        rows[commits] += surplus;
    }

    let mut y = area.y;
    for r in rows {
        out.push(Rect::new(area.x, y, lw, r));
        y += r;
    }
    out.push(Rect::new(area.x + lw, area.y, area.width - lw, h));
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
        let r = layout_git(Rect::new(0, 0, 170, 60), big, None);
        assert_eq!(heights(&r), vec![21, 15, 10, 6, 8]);
        assert_eq!(r[0].width, 60, "38% of 170 is capped at 60");
    }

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
    fn wide_tab_gets_three_columns() {
        let area = Rect::new(0, 0, 250, 65);
        assert!(layout_git_is_three_column(area));
        let r = layout_git(area, SCREENSHOT, Some(LeftPane::Files));
        assert_eq!(
            r,
            vec![
                Rect::new(75, 0, 55, 8),   // Status: 6 files + 2
                Rect::new(0, 0, 75, 6),    // Branches: 4 + 2
                Rect::new(0, 6, 75, 59),   // Log: the rest of column 1
                Rect::new(75, 8, 55, 3),   // Stashes: empty, title + line
                Rect::new(75, 11, 55, 54), // PRs: the rest of column 2
                Rect::new(130, 0, 120, 65),
            ]
        );
        // Focus doesn't move anything when everything fits.
        assert_eq!(layout_git(area, SCREENSHOT, None), r);
    }

    #[test]
    fn three_column_caps_and_the_surplus_going_back_to_status_and_stashes() {
        let area = Rect::new(0, 0, 250, 65);
        let lots = PaneCounts {
            files: 30,
            stashes: 20,
            prs: 2,
            ..SCREENSHOT
        };
        // Capped: Status 26 (40%), Stashes 16 (25%), PRs 23 — but 2 PRs
        // want 5 rows (MIN_PRS), so 18 go back: 6 to Status (30 + 2),
        // 6 to Stashes (20 + 2), 6 stay with PRs.
        let r = layout_git(area, lots, None);
        assert_eq!(r[0], Rect::new(75, 0, 55, 32));
        assert_eq!(r[3], Rect::new(75, 32, 55, 22));
        assert_eq!(r[4], Rect::new(75, 54, 55, 11));
        // PRs with rows to show keep the caps.
        let r = layout_git(area, PaneCounts { prs: 50, ..lots }, None);
        assert_eq!(
            [r[0].height, r[3].height, r[4].height],
            [26, 16, 23],
            "{r:?}"
        );
        // Few files: the surplus stops at Status' count, Stashes take theirs.
        let r = layout_git(
            area,
            PaneCounts {
                prs: 0,
                files: 1,
                ..lots
            },
            None,
        );
        assert_eq!([r[0].height, r[3].height, r[4].height], [4, 22, 39]);
        // Status never drops under 4 rows when there is room.
        let r = layout_git(
            area,
            PaneCounts {
                files: 0,
                ..SCREENSHOT
            },
            None,
        );
        assert_eq!(r[0].height, MIN_STATUS);
        // Branches cap at 30% of column 1.
        let r = layout_git(
            area,
            PaneCounts {
                branches: 50,
                ..lots
            },
            None,
        );
        assert_eq!((r[1].height, r[2].height), (19, 46));
    }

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
    fn two_column_log_caps_at_60_percent_while_prs_have_more() {
        // 8 + 6 + 3 + 8 (PRs capped) = 25 of 65 leaves Log 40 > 39:
        // one row goes to PRs (7 items want 9), none back.
        let r = layout_git(Rect::new(0, 0, 160, 65), SCREENSHOT, None);
        assert_eq!(heights(&r), vec![8, 6, 39, 3, 9]);
        // Surplus past what Stashes / PRs want goes back to Log.
        let r = layout_git(Rect::new(0, 0, 160, 80), SCREENSHOT, None);
        assert_eq!(heights(&r), vec![8, 6, 54, 3, 9]);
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
        assert_eq!(pane_at_row(&r, 1, 30), LeftPane::Prs);
        assert_eq!(pane_at_row(&r, 1, 1), LeftPane::Files);
        assert_eq!(pane_at_row(&r, 1, 9), LeftPane::Stashes);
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
