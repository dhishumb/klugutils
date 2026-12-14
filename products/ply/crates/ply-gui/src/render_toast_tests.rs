//! The toasts: where the stack lands on the grid, what it says, that it
//! leaves the panes alone outside its box, and what a click on it hits.
//! Checked in cells and as the composed text; `cargo test -p ply-gui
//! --bins toast_tests::picture -- --nocapture` prints the stack over an
//! 80-column grid.

use super::*;
use crate::toast::Tone;

fn view<'a>(pane: u64, title: &'a str, place: &'a str, body: &'a str, tone: Tone) -> ToastView<'a> {
    ToastView {
        pane: PaneId(pane),
        title,
        place,
        body,
        tone,
    }
}

/// Newest first, as the window hands them over.
fn three() -> Vec<ToastView<'static>> {
    vec![
        view(
            7,
            "signals failed (exit 2)",
            "work · signals · pane 1",
            "cargo test · ran 4m 12s",
            Tone::Failed,
        ),
        view(
            5,
            "claude wants attention",
            "work · claude · pane 1",
            "Claude Code: Claude is waiting for your input",
            Tone::Attention,
        ),
        view(
            3,
            "signals went quiet",
            "work · signals · pane 2",
            "claude · ran 4m 12s",
            Tone::Done,
        ),
    ]
}

/// A grid of pane text, `cols` × `rows`, and the same with the stack's
/// cells written over it: what each cell shows.
fn pane_cells(cols: u16, rows: u16) -> Vec<Vec<char>> {
    (0..rows)
        .map(|r| {
            let line = format!("{r:02} $ ls -la ~/source/rust/klugutils/products/ply/crates ");
            line.chars().cycle().take(cols as usize).collect()
        })
        .collect()
}

fn with_stack(cells: &[Vec<char>], st: &ToastStack) -> Vec<Vec<char>> {
    let mut out = cells.to_vec();
    let lines = st.lines();
    for dy in 0..st.rect.h {
        let row = &mut out[(st.rect.y + dy) as usize];
        for dx in 0..st.rect.w {
            row[(st.rect.x + dx) as usize] = ' ';
        }
        // One cell of margin inside the card's left edge.
        for (i, ch) in lines[dy as usize].chars().enumerate() {
            row[(st.rect.x + 1) as usize + i] = ch;
        }
    }
    out
}

fn show(cells: &[Vec<char>]) -> String {
    cells
        .iter()
        .map(|r| r.iter().collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn the_stack_sits_top_right_and_fits_every_width() {
    let toasts = three();
    for cols in [200u16, 80, 40] {
        let st = compose_toasts(&toasts, cols, 24, 0).expect("shows");
        let r = st.rect;
        // One cell in from the right edge, at the grid's top.
        assert_eq!(r.x + r.w, cols - 1, "cols {cols}");
        assert_eq!(r.y, 0);
        assert!(r.x >= 1, "a cell clear on the left too: cols {cols}");
        assert!(r.w <= TOAST_MAX_COLS, "cols {cols}");
        assert_eq!(r.h, 3 * 3 + 1, "three toasts and the hint line");
        // Every line fits inside the card's margins.
        for l in st.lines() {
            assert!(l.chars().count() <= (r.w - 2) as usize, "{l:?} at {cols}");
        }
        // Newest on top, each three rows, the hint under them.
        let panes: Vec<u64> = st.boxes.iter().map(|(p, _, _)| p.0).collect();
        assert_eq!(panes, [7, 5, 3]);
        for (i, (_, b, _)) in st.boxes.iter().enumerate() {
            assert_eq!((b.x, b.y, b.w, b.h), (r.x, i as u16 * 3, r.w, 3));
        }
        assert_eq!(st.footer, ply_mux::Rect::new(r.x, 9, r.w, 1));
    }
    // 200 and 80 columns: as wide as the longest line allows, 40 cells.
    assert_eq!(compose_toasts(&toasts, 200, 24, 0).unwrap().rect.w, 40);
    assert_eq!(compose_toasts(&toasts, 80, 24, 0).unwrap().rect.w, 40);
    // 40 columns: the grid less a cell each side.
    assert_eq!(compose_toasts(&toasts, 40, 24, 0).unwrap().rect.w, 38);
    // Short lines make a narrower card, never narrower than the hint.
    let short = [view(
        1,
        "a finished",
        "w · a · pane 1",
        "ran 12s",
        Tone::Done,
    )];
    let st = compose_toasts(&short, 80, 24, 0).unwrap();
    assert_eq!(st.rect.w as usize, "w · a · pane 1".chars().count() + 2);
    let tiny = [view(1, "x", "y", "z", Tone::Done)];
    let st = compose_toasts(&tiny, 80, 24, 0).unwrap();
    assert_eq!(st.rect.w as usize, TOAST_HINT.len() + 2);
}

#[test]
fn a_window_too_small_shows_none() {
    let toasts = three();
    assert!(compose_toasts(&toasts, 25, 24, 0).is_none(), "25 columns");
    assert!(compose_toasts(&toasts, 29, 24, 0).is_none());
    assert!(compose_toasts(&toasts, 30, 24, 0).is_some());
    assert!(compose_toasts(&toasts, 80, 5, 0).is_none(), "5 rows");
    assert!(compose_toasts(&[], 200, 50, 0).is_none(), "no toasts");
    // Six rows: room for the newest and the hint; nine, two; ten,
    // three.
    let n = |rows| compose_toasts(&toasts, 80, rows, 0).unwrap().boxes.len();
    assert_eq!((n(6), n(9), n(10)), (1, 2, 3));
    assert_eq!(
        compose_toasts(&toasts, 80, 6, 0).unwrap().boxes[0].0,
        PaneId(7)
    );
    // The sidebar keeps its side: the card narrows to the right of it,
    // and goes when that leaves no room.
    let st = compose_toasts(&toasts, 80, 24, 50).unwrap();
    assert!(st.rect.x > 50 && st.rect.w == 28, "{:?}", st.rect);
    assert!(compose_toasts(&toasts, 80, 24, 70).is_none());
}

/// Every toast is kept now, so the card draws the newest three and
/// counts the rest on the hint line; a grid too short for three counts
/// the ones it couldn't fit too. Where the count makes the hint too wide
/// for the room, the plain hint.
#[test]
fn more_than_three_draws_three_and_counts_the_rest() {
    let mut toasts = three();
    toasts.insert(
        0,
        view(
            9,
            "build finished",
            "work · build · pane 1",
            "ran 3s",
            Tone::Done,
        ),
    );
    toasts.push(view(
        2,
        "web finished",
        "work · web · pane 1",
        "ran 9s",
        Tone::Done,
    ));
    let st = compose_toasts(&toasts, 80, 24, 0).unwrap();
    let panes: Vec<u64> = st.boxes.iter().map(|(p, _, _)| p.0).collect();
    assert_eq!(panes, [9, 7, 5], "the newest three");
    assert_eq!(st.rect.h, 3 * 3 + 1);
    let lines = st.lines();
    assert_eq!(lines[9].trim_start(), "+2 more · Esc dismiss");
    // Room for one: four more.
    let st = compose_toasts(&toasts, 80, 6, 0).unwrap();
    assert_eq!(st.boxes.len(), 1);
    assert_eq!(st.lines()[3].trim_start(), "+4 more · Esc dismiss");
    // Three or fewer: the plain hint, as before.
    let st = compose_toasts(&three(), 80, 24, 0).unwrap();
    assert_eq!(st.lines()[9].trim_start(), TOAST_HINT);
    // A card too narrow for the count (beside a wide sidebar): plain.
    let st = compose_toasts(&toasts, 80, 24, 64).unwrap();
    assert!(st.rect.w < 23, "{:?}", st.rect);
    assert_eq!(st.lines()[9].trim_start(), TOAST_HINT);
}

#[test]
fn long_lines_are_cut_with_an_ellipsis() {
    let long = "x".repeat(100);
    let toasts = [view(
        1,
        "a-very-long-tab-name-indeed finished",
        "work · a-very-long-tab-name-indeed · pane 1",
        &long,
        Tone::Done,
    )];
    let st = compose_toasts(&toasts, 80, 24, 0).unwrap();
    let lines = st.lines();
    assert_eq!(
        lines[0], "a-very-long-tab-name-indeed finished",
        "fits: whole"
    );
    assert_eq!(lines[1], "work · a-very-long-tab-name-indeed · …");
    assert_eq!(lines[2], format!("{}…", "x".repeat(37)));
    for l in &lines {
        assert!(l.chars().count() <= 38);
    }
    assert_eq!(lines[3], format!("{TOAST_HINT:>38}"));
    // Spans cover every line's text, coloured by kind: failed and
    // attention titles have their own.
    let kinds: Vec<u8> = st.spans.iter().map(|(_, k)| *k).collect();
    assert_eq!(kinds, [0, 3, 4, 5]);
    let st = compose_toasts(&three(), 80, 24, 0).unwrap();
    let kinds: Vec<u8> = st.spans.iter().map(|(_, k)| *k).collect();
    assert_eq!(kinds, [1, 3, 4, 2, 3, 4, 0, 3, 4, 5]);
}

/// Outside its box every cell is the pane's; inside, the grid's text is
/// cut away exactly at the box (it is one of the holes the rows' bounds
/// go round), and the rows below it keep their whole width.
#[test]
fn the_panes_underneath_are_untouched_outside_the_box() {
    let (cols, rows) = (80u16, 24u16);
    let st = compose_toasts(&three(), cols, rows, 0).unwrap();
    let base = pane_cells(cols, rows);
    let drawn = with_stack(&base, &st);
    let r = st.rect;
    for y in 0..rows {
        for x in 0..cols {
            let inside = x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h;
            if !inside {
                assert_eq!(drawn[y as usize][x as usize], base[y as usize][x as usize]);
            }
        }
    }
    // The pixels: a grid row's text bounds.
    let chrome = Chrome {
        width: 80.0 * 10.0 + 16.0,
        height: 24.0 * 20.0,
        padding: 8.0,
        padding_y: 0.0,
        cell: (10.0, 20.0),
        lights: 0.0,
        tab_bar: TabBar::Hidden,
        banner: 0.0,
    };
    let hole = [
        chrome.padding + r.x as f32 * 10.0,
        chrome.grid_top() + r.y as f32 * 20.0,
        r.w as f32 * 10.0,
        r.h as f32 * 20.0,
    ];
    let right = chrome.width as i32;
    for y in 0..rows {
        let top = chrome.grid_top() + y as f32 * 20.0;
        let (gaps, n) = row_gaps(&[hole], top, top + 20.0, right);
        if y < r.y + r.h {
            assert_eq!(
                &gaps[..n],
                &[(0, hole[0] as i32), ((hole[0] + hole[2]) as i32, right)],
                "row {y}"
            );
        } else {
            assert_eq!(&gaps[..n], &[(0, right)], "row {y}");
        }
    }
    // With the other three holes up too, each still cuts its own.
    let others = [
        [0.0, 0.0, 100.0, 400.0],
        [300.0, 380.0, 100.0, 40.0],
        [700.0, 440.0, 100.0, 40.0],
    ];
    let all = [others[0], others[1], others[2], hole];
    let (gaps, n) = row_gaps(&all, 0.0, 20.0, right);
    assert_eq!(
        &gaps[..n],
        &[(100, hole[0] as i32), ((hole[0] + hole[2]) as i32, right)]
    );
}

#[test]
fn a_click_inside_a_toast_names_its_pane_and_outside_nothing() {
    let chrome = Chrome {
        width: 816.0,
        height: 480.0,
        padding: 8.0,
        padding_y: 0.0,
        cell: (10.0, 20.0),
        lights: 28.0,
        tab_bar: TabBar::Hidden,
        banner: 0.0,
    };
    let st = compose_toasts(&three(), 80, 22, 0).unwrap();
    let b = toast_bounds(&st, &chrome);
    assert_eq!(b.len(), 4);
    // Cell (r.x, 0) is at padding + x * 10, below the lights' band.
    let x0 = 8.0 + st.rect.x as f32 * 10.0;
    let y0 = 28.0;
    assert_eq!(b[0], (Some(PaneId(7)), [x0, y0, 400.0, 60.0]));
    let mid = x0 + 200.0;
    assert_eq!(
        hit_toast(&b, mid, y0 + 1.0),
        Some(ToastHit::Pane(PaneId(7)))
    );
    assert_eq!(
        hit_toast(&b, mid, y0 + 70.0),
        Some(ToastHit::Pane(PaneId(5)))
    );
    assert_eq!(
        hit_toast(&b, mid, y0 + 179.0),
        Some(ToastHit::Pane(PaneId(3)))
    );
    assert_eq!(hit_toast(&b, mid, y0 + 185.0), Some(ToastHit::Dismiss));
    // Just outside each edge: the panes'.
    assert_eq!(hit_toast(&b, x0 - 1.0, y0 + 10.0), None);
    assert_eq!(hit_toast(&b, x0 + 400.0, y0 + 10.0), None);
    assert_eq!(hit_toast(&b, mid, y0 - 1.0), None);
    assert_eq!(hit_toast(&b, mid, y0 + 200.0), None);
    assert_eq!(hit_toast(&[], mid, y0 + 10.0), None, "no toasts: nothing");
}

/// Not a check: the stack over an 80-column grid, as cells.
#[test]
fn picture() {
    let st = compose_toasts(&three(), 80, 14, 0).unwrap();
    let drawn = with_stack(&pane_cells(80, 14), &st);
    println!("{}", show(&drawn));
}
