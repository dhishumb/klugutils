//! The lines between panes (`pane_dividers`), the floats' frames and the
//! edge columns' run into the side padding (`edge_bleed`), tested on
//! geometry alone, and drawn to PNGs to look at.
//!
//! `PLY_BORDER_DUMP=<dir> cargo test -p ply-gui pictures` writes, for a
//! handful of layouts at scale 1 and 2, what the frame looked like with
//! a frame round every pane (`before-*`) and what it looks like now
//! (`after-*`), plus 6x crops of the window's edges and the focused
//! pane's corner (`*-zoom.png`). The window's background is translucent
//! over a stand-in desktop, blended the way the quad pipeline does it.

use super::*;
use ply_mux::{Rect as CellRect, split_rect};
use ply_protocol::SplitDir;

const AREA: [f32; 4] = [0.0, 0.0, 1000.0, 700.0];

/// Two-row brackets at scale 2, no tab strip.
pub(super) const OPEN: Brackets = Brackets {
    len: 36.0,
    ruled: [false; 2],
};

/// Two panes side by side on a 1000x700 window, 4 px padding, 7 px
/// cells: the left one 70 cells wide.
fn side_by_side() -> [[f32; 4]; 2] {
    [[4.0, 0.0, 490.0, 684.0], [494.0, 0.0, 490.0, 684.0]]
}

/// A 2x2 grid split at x = 494, y = 342.
fn grid() -> [[f32; 4]; 4] {
    [
        [4.0, 0.0, 490.0, 342.0],
        [4.0, 342.0, 490.0, 342.0],
        [494.0, 0.0, 490.0, 342.0],
        [494.0, 342.0, 490.0, 342.0],
    ]
}

fn strokes(s: &[Stroke], edge: PaneEdge) -> Vec<[f32; 4]> {
    s.iter()
        .filter(|s| s.edge == edge)
        .map(|s| s.rect)
        .collect()
}

/// Is pixel `(px, py)` covered by any of `rects`?
fn covered(rects: &[[f32; 4]], px: f32, py: f32) -> bool {
    rects
        .iter()
        .any(|r| px >= r[0] && px < r[0] + r[2] && py >= r[1] && py < r[1] + r[3])
}

/// How many separate runs of line pixels a horizontal scan at `y`
/// crosses between `x0` and `x1`, and how wide each is.
fn runs_across(rects: &[[f32; 4]], y: f32, x0: f32, x1: f32) -> Vec<f32> {
    let mut out = Vec::new();
    let mut run = 0.0;
    let mut x = x0;
    while x < x1 {
        if covered(rects, x + 0.5, y + 0.5) {
            run += 1.0;
        } else if run > 0.0 {
            out.push(run);
            run = 0.0;
        }
        x += 1.0;
    }
    if run > 0.0 {
        out.push(run);
    }
    out
}

fn all(s: &[Stroke]) -> Vec<[f32; 4]> {
    s.iter().map(|s| s.rect).collect()
}

#[test]
fn neighbours_share_exactly_one_line() {
    for t in [1.0, 2.0] {
        let s = pane_dividers(&side_by_side(), None, AREA, t, OPEN);
        // Across the middle of the window: one line, `t` wide, on the
        // boundary at x = 494, and nothing else from edge to edge.
        assert_eq!(runs_across(&all(&s), 300.0, 0.0, 1000.0), vec![t], "t={t}");
        let r = s[0].rect;
        assert!(
            r[0] <= 494.0 && r[0] + r[2] >= 494.0,
            "on the boundary: {r:?}"
        );
        // Grid: one line down and one across, crossing once.
        let s = pane_dividers(&grid(), None, AREA, t, OPEN);
        let rects = all(&s);
        for y in [100.0, 500.0] {
            assert_eq!(runs_across(&rects, y, 0.0, 1000.0), vec![t], "t={t} y={y}");
        }
        // Down the left column: just the one horizontal line.
        let column: Vec<[f32; 4]> = rects.iter().map(|r| [r[1], r[0], r[3], r[2]]).collect();
        for x in [100.0, 800.0] {
            assert_eq!(runs_across(&column, x, 0.0, 700.0), vec![t], "t={t} x={x}");
        }
    }
}

#[test]
fn nothing_runs_along_the_windows_edges() {
    for focused in [None, Some(0), Some(1)] {
        let s = pane_dividers(&grid(), focused, AREA, 2.0, OPEN);
        for r in all(&s) {
            let (horizontal, vertical) = (r[2] > r[3], r[3] > r[2]);
            // A line may end on an edge, but never lie along one, except
            // the focus brackets, which are short.
            let long = r[2].max(r[3]) > 36.0;
            if long && horizontal {
                assert!(r[1] > 0.0 && r[1] + r[3] < 700.0, "{r:?} along top/bottom");
            }
            if long && vertical {
                assert!(r[0] > 0.0 && r[0] + r[2] < 1000.0, "{r:?} along a side");
            }
        }
    }
    // With nothing focused there are no brackets at all, and no line in
    // the padding strip down either side.
    let s = pane_dividers(&side_by_side(), None, AREA, 2.0, OPEN);
    for r in all(&s) {
        assert!(
            r[0] >= 4.0 && r[0] + r[2] <= 984.0,
            "{r:?} in the side padding"
        );
    }
}

#[test]
fn dividers_run_to_the_areas_edges() {
    // The grid stops short of the bottom (a part row) and sits under a
    // 30 px strip: the divider runs from the strip to the window's foot.
    let panes = [[4.0, 30.0, 490.0, 648.0], [494.0, 30.0, 490.0, 648.0]];
    let s = pane_dividers(&panes, None, [0.0, 30.0, 1000.0, 670.0], 2.0, OPEN);
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].rect, [493.0, 30.0, 2.0, 670.0]);
}

#[test]
fn the_accent_covers_exactly_the_focused_panes_side() {
    let t = 2.0;
    // Top-left of a 2x2 focused: its right side (top half of the
    // vertical divider) and its bottom side (left half of the
    // horizontal one), each with the joint, and nothing of the rest.
    let s = pane_dividers(&grid(), Some(0), AREA, t, OPEN);
    let active = strokes(&s, PaneEdge::Active);
    let x_div = 493.0; // 494 - t/2
    let y_div = 341.0; // 342 - t/2
    assert!(active.contains(&[x_div, 0.0, t, y_div + t]), "{active:?}");
    assert!(active.contains(&[0.0, y_div, x_div + t, t]), "{active:?}");
    // Down the vertical divider: active above the crossing, muted below.
    assert!(covered(&active, x_div + 0.5, 340.5));
    assert!(!covered(&active, x_div + 0.5, 344.5));
    assert!(covered(
        &strokes(&s, PaneEdge::Inactive),
        x_div + 0.5,
        344.5
    ));
    // Along the horizontal one: active left of the crossing only.
    assert!(covered(&active, 490.5, y_div + 0.5));
    assert!(!covered(&active, 497.5, y_div + 0.5));
    // Muted strokes are drawn first, the accent on top.
    let first_active = s.iter().position(|s| s.edge == PaneEdge::Active).unwrap();
    assert!(s[first_active..].iter().all(|s| s.edge == PaneEdge::Active));
    // No focus (the window is in the background): all muted.
    let s = pane_dividers(&grid(), None, AREA, t, OPEN);
    assert!(strokes(&s, PaneEdge::Active).is_empty());
}

#[test]
fn a_focus_bracket_says_which_side_of_a_lone_divider_has_focus() {
    // Two panes, one divider: lit alike whichever has focus. The
    // brackets along the window's top and bottom edges point into the
    // focused one.
    let (l, r) = (
        pane_dividers(&side_by_side(), Some(0), AREA, 2.0, OPEN),
        pane_dividers(&side_by_side(), Some(1), AREA, 2.0, OPEN),
    );
    let (la, ra) = (strokes(&l, PaneEdge::Active), strokes(&r, PaneEdge::Active));
    assert_ne!(la, ra);
    // Left focused: brackets end at the divider and reach left.
    assert!(la.contains(&[459.0, 0.0, 36.0, 2.0]), "{la:?}");
    assert!(la.contains(&[459.0, 698.0, 36.0, 2.0]), "{la:?}");
    // Right focused: they start at the divider and reach right.
    assert!(ra.contains(&[493.0, 0.0, 36.0, 2.0]), "{ra:?}");
    assert!(ra.contains(&[493.0, 698.0, 36.0, 2.0]), "{ra:?}");
    // Never a second line beside the divider: across the window the
    // scan meets one line only.
    for y in [100.0, 350.0, 600.0] {
        assert_eq!(runs_across(&all(&l), y, 0.0, 1000.0), vec![2.0]);
    }
    // Under a top tab strip: none along its hairline, the bottom ones
    // stay.
    let ruled = Brackets {
        ruled: [true, false],
        ..OPEN
    };
    let s = pane_dividers(&side_by_side(), Some(0), AREA, 2.0, ruled);
    let a = strokes(&s, PaneEdge::Active);
    assert!(!a.contains(&[459.0, 0.0, 36.0, 2.0]), "{a:?}");
    assert!(a.contains(&[459.0, 698.0, 36.0, 2.0]), "{a:?}");
    // The middle of three columns: both dividers lit, brackets at all
    // four of its corners, none in the outer columns.
    let cols = [
        [4.0, 0.0, 322.0, 684.0],
        [326.0, 0.0, 329.0, 684.0],
        [655.0, 0.0, 329.0, 684.0],
    ];
    let s = pane_dividers(&cols, Some(1), AREA, 2.0, OPEN);
    let a = strokes(&s, PaneEdge::Active);
    assert_eq!(a.len(), 6, "{a:?}");
    for r in &a {
        assert!(
            r[0] >= 325.0 && r[0] + r[2] <= 656.0,
            "{r:?} outside the middle"
        );
    }
}

#[test]
fn lines_are_whole_pixels_and_t_thick_at_every_scale() {
    // Fractional cells (8.43 px, a Menlo-like face) at scale 1, 1.5
    // and 2: every stroke on whole pixels, exactly `t` across.
    for scale in [1.0f32, 1.5, 2.0] {
        let t = scale.max(1.0).round();
        let cw = 8.428_711 * scale;
        let lh = 18.0 * scale;
        let pad = 4.0 * scale;
        let full = CellRect::new(0, 0, 117, 38);
        let (a, b) = split_rect(full, SplitDir::Vertical, 0.5);
        let (b1, b2) = split_rect(b, SplitDir::Horizontal, 0.3);
        let px = |r: CellRect| {
            [
                r.x as f32 * cw + pad,
                r.y as f32 * lh,
                r.w as f32 * cw,
                r.h as f32 * lh,
            ]
        };
        let panes = [px(a), px(b1), px(b2)];
        let area = [0.0, 0.0, (1000.0 * scale).round(), (700.0 * scale).round()];
        for f in [None, Some(0), Some(1), Some(2)] {
            for s in pane_dividers(
                &panes,
                f,
                area,
                t,
                Brackets {
                    len: (lh * 2.0).round(),
                    ruled: [false; 2],
                },
            ) {
                let [x, y, w, h] = s.rect;
                for v in [x, y, w, h] {
                    assert_eq!(v, v.round(), "scale {scale}: {:?}", s.rect);
                }
                assert!(
                    w == t || h == t,
                    "scale {scale}: {:?} not {t} thick",
                    s.rect
                );
            }
        }
    }
    assert_eq!(1.5f32.max(1.0).round(), 2.0, "scale 1.5 draws 2 px lines");
}

#[test]
fn a_lone_pane_has_no_lines() {
    for f in [None, Some(0)] {
        assert!(pane_dividers(&[[4.0, 0.0, 980.0, 684.0]], f, AREA, 2.0, OPEN).is_empty());
    }
    assert!(pane_dividers(&[], None, AREA, 2.0, OPEN).is_empty());
}

#[test]
fn floats_keep_their_frames() {
    // A float is drawn on its own (`pane_border`), all four sides,
    // whatever the tiled panes under it do.
    let win = (1000.0, 700.0);
    let frame = pane_border([200.0, 100.0, 400.0, 300.0], 2.0, win);
    assert_eq!(frame[0], [198.0, 98.0, 404.0, 2.0]);
    assert_eq!(frame[3], [600.0, 98.0, 2.0, 304.0]);
    // The tiled dividers never see the float: they are the same with
    // or without it laid over them.
    let s = pane_dividers(&side_by_side(), Some(0), AREA, 2.0, OPEN);
    assert_eq!(strokes(&s, PaneEdge::Active).len(), 3);
}

#[test]
fn edge_columns_run_on_to_the_windows_edge() {
    let tiled = [4.0, 0.0, 980.0, 684.0];
    let [l, r] = side_by_side();
    // The left pane's left column to x = 0; its right side is inner.
    assert_eq!(edge_bleed(l, tiled, 1000.0), [4.0, 0.0]);
    // The right pane's last column through the padding and the part
    // column left over, to x = 1000.
    assert_eq!(edge_bleed(r, tiled, 1000.0), [0.0, 16.0]);
    // A lone pane both ways; nothing without tiled panes.
    assert_eq!(edge_bleed(tiled, tiled, 1000.0), [4.0, 16.0]);
    assert_eq!(edge_bleed(tiled, [0.0; 4], 1000.0), [0.0, 0.0]);
}

// ---------------------------------------------------------------------
// Pictures.

/// The quad pipeline's blend on a premultiplied surface: colour
/// `src * a + dst * (1 - a)`, alpha replaced.
#[derive(Clone)]
struct Canvas {
    w: usize,
    h: usize,
    px: Vec<[f32; 4]>,
}

impl Canvas {
    /// Cleared the way the frame is: `bg * opacity`, alpha `opacity`.
    fn new(w: usize, h: usize, bg: [u8; 3], opacity: f32) -> Self {
        let c = |v: u8| v as f32 / 255.0 * opacity;
        Self {
            w,
            h,
            px: vec![[c(bg[0]), c(bg[1]), c(bg[2]), opacity]; w * h],
        }
    }

    /// A rect the way the GPU rasterises it: pixels whose centres fall
    /// inside.
    fn rect(&mut self, [x, y, w, h]: [f32; 4], color: [u8; 3], alpha: f32) {
        let span = |lo: f32, hi: f32, max: usize| {
            let a = (lo - 0.5).ceil().max(0.0) as usize;
            let b = ((hi - 0.5).ceil().max(0.0) as usize).min(max);
            a..b
        };
        for py in span(y, y + h, self.h) {
            for px in span(x, x + w, self.w) {
                let d = &mut self.px[py * self.w + px];
                for i in 0..3 {
                    d[i] = color[i] as f32 / 255.0 * alpha + d[i] * (1.0 - alpha);
                }
                d[3] = alpha;
            }
        }
    }

    /// Composited (premultiplied) over a blurred stand-in desktop.
    fn over_desktop(&self) -> image::RgbImage {
        image::RgbImage::from_fn(self.w as u32, self.h as u32, |x, y| {
            let p = self.px[y as usize * self.w + x as usize];
            let (u, v) = (x as f32 / self.w as f32, y as f32 / self.h as f32);
            let desk = [0.75 - 0.4 * v, 0.45 + 0.3 * u, 0.35 + 0.5 * (1.0 - u)];
            let mut out = [0u8; 3];
            for i in 0..3 {
                out[i] = ((p[i] + desk[i] * (1.0 - p[3])).clamp(0.0, 1.0) * 255.0).round() as u8;
            }
            image::Rgb(out)
        })
    }
}

/// One tiled or floating pane in a picture.
struct Pic {
    rect: CellRect,
    floating: bool,
    focused: bool,
    /// Paints its own background, as an editor with a theme does.
    painted: bool,
}

struct Geom {
    scale: f32,
    cell: (f32, f32),
    pad: f32,
    win: (f32, f32),
}

impl Geom {
    /// Iosevka 14 / 18 (a 7 px advance, measured), the default 4 px
    /// side padding and no top / bottom padding, on a 1280x800 window.
    fn at(scale: f32) -> Self {
        Self {
            scale,
            cell: (7.0 * scale, 18.0 * scale),
            pad: 4.0 * scale,
            win: (1280.0 * scale, 800.0 * scale),
        }
    }

    fn grid(&self) -> CellRect {
        let (cols, rows) = cells_in(
            self.win.0 as u32,
            self.win.1 as u32,
            (self.pad * 2.0, 0.0),
            self.cell,
        );
        CellRect::new(0, 0, cols, rows)
    }

    fn px(&self, r: CellRect) -> [f32; 4] {
        [
            r.x as f32 * self.cell.0 + self.pad,
            r.y as f32 * self.cell.1,
            r.w as f32 * self.cell.0,
            r.h as f32 * self.cell.1,
        ]
    }

    fn t(&self) -> f32 {
        self.scale.max(1.0).round()
    }
}

const EDITOR_BG: [u8; 3] = [0x1a, 0x1b, 0x26];

/// Stand-in glyphs: a few words per row, in from each cell's sides the
/// way a real glyph's bearings are, drawn last as text is.
fn fake_text(c: &mut Canvas, m: &Geom, p: &Pic, over: &[Pic]) {
    let [x0, y0, _, _] = m.px(p.rect);
    // Tiled cells under a float draw nothing (`coverage` in `render`).
    let hidden = |col: u16, row: u16| {
        let (gx, gy) = (p.rect.x + col, p.rect.y + row);
        !p.floating
            && over.iter().any(|f| {
                f.floating
                    && gx >= f.rect.x
                    && gx < f.rect.x + f.rect.w
                    && gy >= f.rect.y
                    && gy < f.rect.y + f.rect.h
            })
    };
    let (cw, lh) = m.cell;
    for row in 0..p.rect.h {
        let mut col = 0u16;
        let mut seed = (row as u32 + 7).wrapping_mul(2_654_435_761) ^ (p.rect.x as u32 * 97);
        while col < p.rect.w {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let len = 2 + (seed >> 16) as u16 % 9;
            let end = (col + len).min(p.rect.w);
            if row % 5 != 4 {
                for k in (col..end).filter(|&k| !hidden(k, row)) {
                    let gx = x0 + k as f32 * cw + cw * 0.15;
                    let gy = y0 + row as f32 * lh + lh * 0.28;
                    c.rect([gx, gy, cw * 0.7, lh * 0.5], [0x8a, 0x8c, 0x96], 1.0);
                }
            }
            col = end + 1 + ((seed >> 8) as u16 % 3);
            if col > p.rect.w / 2 + (seed >> 4) as u16 % (p.rect.w / 2 + 1) {
                break;
            }
        }
    }
}

/// The frame as it was: in layout order, each pane its frame (when there
/// is more than one pane) and then its cells, edge columns kept to the
/// pane.
fn before(m: &Geom, panes: &[Pic], theme: &ThemeColors) -> Canvas {
    let mut c = Canvas::new(m.win.0 as usize, m.win.1 as usize, theme.bg, 0.85);
    let multi = panes.len() > 1;
    for p in panes {
        let r = m.px(p.rect);
        if p.floating {
            c.rect(r, theme.bg, 1.0);
        }
        if multi || p.floating {
            let color = if p.focused {
                theme.border_active
            } else {
                theme.border_inactive
            };
            for b in pane_border(r, m.t(), m.win) {
                c.rect(b, color, 1.0);
            }
        }
        if p.painted {
            c.rect([r[0], r[1], r[2] + 1.0, r[3] + 1.0], EDITOR_BG, 1.0);
        }
    }
    for p in panes {
        fake_text(&mut c, m, p, panes);
    }
    c
}

/// The frame now: the tiled panes' cells (edge columns run on through
/// the side padding), the dividers, then the floats.
fn after(m: &Geom, panes: &[Pic], theme: &ThemeColors) -> Canvas {
    let mut c = Canvas::new(m.win.0 as usize, m.win.1 as usize, theme.bg, 0.85);
    let tiled: Vec<&Pic> = panes.iter().filter(|p| !p.floating).collect();
    let slots: Vec<[f32; 4]> = tiled.iter().map(|p| m.px(p.rect)).collect();
    let bbox = bounding(&slots);
    for p in &tiled {
        if p.painted {
            let r = m.px(p.rect);
            let [l, rt] = edge_bleed(r, bbox, m.win.0);
            c.rect(
                [r[0] - l, r[1], l + r[2] + rt.max(1.0), r[3] + 1.0],
                EDITOR_BG,
                1.0,
            );
        }
    }
    let focused = tiled.iter().position(|p| p.focused);
    let area = [0.0, 0.0, m.win.0, m.win.1];
    let tick = (m.cell.1 * 2.0).round();
    for s in pane_dividers(
        &slots,
        focused,
        area,
        m.t(),
        Brackets {
            len: tick,
            ruled: [false; 2],
        },
    ) {
        let color = match s.edge {
            PaneEdge::Active => theme.border_active,
            PaneEdge::Inactive => theme.border_inactive,
        };
        c.rect(s.rect, color, 1.0);
    }
    for p in panes.iter().filter(|p| p.floating) {
        let r = m.px(p.rect);
        c.rect(r, theme.bg, 1.0);
        let color = if p.focused {
            theme.border_active
        } else {
            theme.border_inactive
        };
        for b in pane_border(r, m.t(), m.win) {
            c.rect(b, color, 1.0);
        }
        if p.painted {
            c.rect([r[0], r[1], r[2] + 1.0, r[3] + 1.0], EDITOR_BG, 1.0);
        }
    }
    for p in panes {
        fake_text(&mut c, m, p, panes);
    }
    c
}

fn pane_at(rect: CellRect, focused: bool, painted: bool) -> Pic {
    Pic {
        rect,
        floating: false,
        focused,
        painted,
    }
}

/// The layouts to draw, by name.
fn layouts(grid: CellRect) -> Vec<(&'static str, Vec<Pic>)> {
    use SplitDir::{Horizontal as Stacked, Vertical as Beside};
    let (l, r) = split_rect(grid, Beside, 0.5);
    let (t, b) = split_rect(grid, Stacked, 0.5);
    let (tl, bl) = split_rect(l, Stacked, 0.5);
    let (tr, br) = split_rect(r, Stacked, 0.5);
    let (c1, rest) = split_rect(grid, Beside, 1.0 / 3.0);
    let (c2, c3) = split_rect(rest, Beside, 0.5);
    let float = CellRect::new(grid.w / 4, grid.h / 5, grid.w / 2, grid.h * 3 / 5);
    vec![
        ("lone", vec![pane_at(grid, true, true)]),
        (
            "side-by-side",
            vec![pane_at(l, true, true), pane_at(r, false, false)],
        ),
        (
            "stacked",
            vec![pane_at(t, false, true), pane_at(b, true, false)],
        ),
        (
            "grid-2x2",
            vec![
                pane_at(tl, true, true),
                pane_at(bl, false, false),
                pane_at(tr, false, false),
                pane_at(br, false, true),
            ],
        ),
        (
            "three-columns",
            vec![
                pane_at(c1, false, false),
                pane_at(c2, true, true),
                pane_at(c3, false, false),
            ],
        ),
        (
            "float-over-split",
            vec![
                pane_at(l, false, true),
                pane_at(r, false, false),
                Pic {
                    rect: float,
                    floating: true,
                    focused: true,
                    painted: false,
                },
            ],
        ),
    ]
}

/// 6x crops (at scale 1; 3x at scale 2, the same size on screen) of the
/// window's left and right edges halfway down, and the focused pane's
/// top-right corner (top-left when it is on the right), side by side.
fn zoom(img: &image::RgbImage, m: &Geom, panes: &[Pic]) -> image::RgbImage {
    let side = (40.0 * m.scale) as u32;
    let mag = (6.0 / m.scale) as u32;
    let (w, h) = (img.width(), img.height());
    let f = panes.iter().find(|p| p.focused).map(|p| m.px(p.rect));
    let corner = match f {
        Some([x, y, fw, _]) if (x + fw) < m.win.0 - m.pad * 2.0 => (x + fw, y),
        Some([x, y, _, _]) => (x, y),
        None => (m.win.0 / 2.0, 0.0),
    };
    let centres = [(0.0, m.win.1 / 2.0), (m.win.0, m.win.1 / 2.0), corner];
    let gap = 8;
    let out_w = centres.len() as u32 * (side * mag + gap);
    let mut out = image::RgbImage::from_pixel(out_w, side * mag, image::Rgb([255, 255, 255]));
    for (i, (cx, cy)) in centres.into_iter().enumerate() {
        let x0 = (cx as i64 - side as i64 / 2).clamp(0, (w - side) as i64) as u32;
        let y0 = (cy as i64 - side as i64 / 2).clamp(0, (h - side) as i64) as u32;
        for y in 0..side * mag {
            for x in 0..side * mag {
                let p = *img.get_pixel(x0 + x / mag, y0 + y / mag);
                out.put_pixel(i as u32 * (side * mag + gap) + x, y, p);
            }
        }
    }
    out
}

/// Not a check: writes the pictures when `PLY_BORDER_DUMP` names a
/// directory, and prints the old frames' geometry.
#[test]
fn pictures() {
    let Some(dir) = std::env::var_os("PLY_BORDER_DUMP") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).expect("dump dir");
    let theme = ThemeColors::default();
    for scale in [1.0, 2.0] {
        let m = Geom::at(scale);
        let grid = m.grid();
        let s = scale as u32;
        eprintln!(
            "scale {scale}: grid {}x{} cells, x {}..{} of {}, y 0..{} of {}",
            grid.w,
            grid.h,
            m.pad,
            m.pad + grid.w as f32 * m.cell.0,
            m.win.0,
            grid.h as f32 * m.cell.1,
            m.win.1
        );
        for (name, panes) in layouts(grid) {
            if panes.len() > 1 {
                for p in &panes {
                    eprintln!(
                        "  {name}: old frame of {:?}: {:?}",
                        m.px(p.rect),
                        pane_border(m.px(p.rect), m.t(), m.win)
                    );
                }
            }
            for (when, canvas) in [
                ("before", before(&m, &panes, &theme)),
                ("after", after(&m, &panes, &theme)),
            ] {
                let img = canvas.over_desktop();
                img.save(dir.join(format!("{when}-{name}-x{s}.png")))
                    .expect("save");
                zoom(&img, &m, &panes)
                    .save(dir.join(format!("{when}-{name}-x{s}-zoom.png")))
                    .expect("save zoom");
            }
        }
    }
}
