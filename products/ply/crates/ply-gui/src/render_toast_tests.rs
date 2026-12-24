//! The toasts: where the stack lands on the grid, what it says, that it
//! leaves the panes alone outside its box, and what a click on it hits.
//! Checked in cells and as the composed text; `cargo test -p ply-gui
//! --bins toast_tests::picture -- --nocapture` prints the stack over an
//! 80-column grid, and `PLY_TOAST_PICTURES=<dir> cargo test -p ply-gui
//! --bins toast_tests::pictures` draws the stack as PNGs (CPU, no window).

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

/// `(pane, y, h)` of each toast, top down.
fn boxes(st: &ToastStack) -> Vec<(u64, u16, u16)> {
    st.boxes.iter().map(|(p, b, _)| (p.0, b.y, b.h)).collect()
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
        // Every line fits inside the card's margins.
        for l in st.lines() {
            assert!(l.chars().count() <= (r.w - 2) as usize, "{l:?} at {cols}");
        }
        // Newest on top, each as tall as its lines, one under the other,
        // the hint under the last; the card is exactly that tall.
        let panes: Vec<u64> = st.boxes.iter().map(|(p, _, _)| p.0).collect();
        assert_eq!(panes, [7, 5, 3]);
        let mut y = 0;
        for (_, b, _) in &st.boxes {
            assert_eq!((b.x, b.y, b.w), (r.x, y, r.w), "cols {cols}");
            y += b.h;
        }
        assert_eq!(st.footer, ply_mux::Rect::new(r.x, y, r.w, 1));
        assert_eq!(r.h, y + 1);
        assert_eq!(st.lines().len(), r.h as usize, "a line per row");
    }
    // 200 and 80 columns: as wide as the longest line (the attention's
    // words, 45), every toast three lines: title, body, place.
    for cols in [200, 80] {
        let st = compose_toasts(&toasts, cols, 24, 0).unwrap();
        assert_eq!(st.rect.w, 47);
        assert_eq!(boxes(&st), [(7, 0, 3), (5, 3, 3), (3, 6, 3)]);
    }
    // 40 columns: the grid less a cell each side, and the attention's
    // words take two lines there.
    let st = compose_toasts(&toasts, 40, 24, 0).unwrap();
    assert_eq!(st.rect.w, 38);
    assert_eq!(boxes(&st), [(7, 0, 3), (5, 3, 4), (3, 7, 3)]);
    assert_eq!(
        &st.lines()[3..7],
        [
            "claude wants attention",
            "Claude Code: Claude is waiting for",
            "your input",
            "work · claude · pane 1"
        ]
    );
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

/// As a desktop banner reads: the title, the program's words, and where
/// it came from under them.
#[test]
fn a_toast_reads_title_body_then_place() {
    let st = compose_toasts(&three(), 80, 24, 0).unwrap();
    assert_eq!(
        st.lines(),
        [
            "signals failed (exit 2)",
            "cargo test · ran 4m 12s",
            "work · signals · pane 1",
            "claude wants attention",
            "Claude Code: Claude is waiting for your input",
            "work · claude · pane 1",
            "signals went quiet",
            "claude · ran 4m 12s",
            "work · signals · pane 2",
            &format!("{TOAST_HINT:>45}"),
        ]
    );
    // Spans: the title in its tone's kind, the body, the place, the
    // hint; a span a line.
    let kinds: Vec<u8> = st.spans.iter().map(|(_, k)| *k).collect();
    assert_eq!(kinds, [1, 4, 3, 2, 4, 3, 0, 4, 3, 5]);
}

/// The bug behind "it looks not correct here": the line breaks were in
/// no span, glyphon dropped them, and a toast's three lines ran into
/// one, the rest cut off at the card's edge. Every byte is in a span.
#[test]
fn every_byte_of_the_text_is_in_a_span_line_breaks_too() {
    let mut toasts = three();
    toasts.push(view(
        2,
        "web finished",
        "work · web · pane 1",
        "ran 9s",
        Tone::Done,
    ));
    for (cols, rows) in [(80, 24), (40, 24), (80, 6)] {
        let st = compose_toasts(&toasts, cols, rows, 0).unwrap();
        let mut at = 0;
        for (r, _) in &st.spans {
            assert_eq!(r.start, at, "a gap before {:?}", &st.text[r.clone()]);
            at = r.end;
        }
        assert_eq!(at, st.text.len());
        // What the buffer is given, run together, is the text.
        let given: String = st.spans.iter().map(|(r, _)| &st.text[r.clone()]).collect();
        assert_eq!(given, st.text);
        assert_eq!(given.matches('\n').count() + 1, st.rect.h as usize);
    }
}

/// The program's own words are shown whole where there is room: a long
/// attention body wraps over up to four lines; only past that is it cut,
/// with an ellipsis on the fourth. A long title takes two.
#[test]
fn a_long_attention_body_wraps_and_a_very_long_one_is_cut() {
    let words = "Claude Code: Claude needs your permission to use Bash: cargo test --workspace --no-fail-fast, in ~/source/rust/klugutils/products/ply";
    let toasts = [view(
        5,
        "claude wants attention",
        "work · claude · pane 1",
        words,
        Tone::Attention,
    )];
    let st = compose_toasts(&toasts, 120, 30, 0).unwrap();
    assert_eq!(st.rect.w, TOAST_MAX_COLS, "as wide as a banner, no wider");
    let inner = (st.rect.w - 2) as usize;
    let lines = st.lines();
    // Title, three lines of body, place, hint.
    assert_eq!(boxes(&st), [(5, 0, 5)]);
    let body = &lines[1..4];
    assert!(body.iter().all(|l| l.chars().count() <= inner), "{body:?}");
    assert_eq!(body.join(" "), words, "every word shown, in order");
    assert!(!body.iter().any(|l| l.contains('…')));
    assert_eq!(lines[4], "work · claude · pane 1");

    // Three times as long: four lines, the last cut with `…`.
    let long = [words, words, words].join(" ");
    let toasts = [view(
        5,
        "claude wants attention",
        "work · claude · pane 1",
        &long,
        Tone::Attention,
    )];
    let st = compose_toasts(&toasts, 120, 30, 0).unwrap();
    let lines = st.lines();
    assert_eq!(boxes(&st), [(5, 0, 1 + TOAST_BODY_LINES as u16 + 1)]);
    let body = &lines[1..1 + TOAST_BODY_LINES];
    assert!(body.iter().all(|l| l.chars().count() <= inner), "{body:?}");
    assert!(body[3].ends_with('…'), "{:?}", body[3]);
    assert_eq!(body[3].chars().count(), inner, "the last line is full");
    assert!(long.starts_with(&body[..3].join(" ")));

    // A long title takes two lines, a longer one is cut on the second;
    // a long place is cut on its one line.
    let title = "a-very-long-tab-name-for-the-integration-tests-of-the-daemon wants attention";
    let place = "work · a-very-long-tab-name-for-the-integration-tests-of-the-daemon · pane 1";
    let toasts = [view(1, title, place, "bell", Tone::Attention)];
    let st = compose_toasts(&toasts, 120, 30, 0).unwrap();
    let lines = st.lines();
    assert_eq!(boxes(&st), [(1, 0, 4)]);
    assert_eq!(
        lines[0],
        "a-very-long-tab-name-for-the-integration-tests-of-"
    );
    assert_eq!(lines[1], "the-daemon wants attention");
    assert_eq!(lines[2], "bell");
    assert!(lines[3].ends_with('…') && lines[3].chars().count() == inner);
    let longer = format!("{title} {title}");
    let toasts = [view(1, &longer, place, "bell", Tone::Attention)];
    let st = compose_toasts(&toasts, 120, 30, 0).unwrap();
    assert_eq!(boxes(&st), [(1, 0, 4)]);
    assert!(st.lines()[1].ends_with('…'));
}

#[test]
fn wrapping_breaks_at_spaces_and_long_words_where_the_line_ends() {
    assert_eq!(wrap_toast("one two three", 7, 4), ["one two", "three"]);
    assert_eq!(wrap_toast("  spaced   out  ", 20, 4), ["spaced out"]);
    assert_eq!(
        wrap_toast("abcdefghijkl mn", 5, 4),
        ["abcde", "fghij", "kl mn"]
    );
    assert_eq!(
        wrap_toast("one two three four", 7, 2),
        ["one two", "three …"]
    );
    assert_eq!(wrap_toast("", 7, 2), Vec::<String>::new());
    assert_eq!(wrap_toast("x", 0, 2), Vec::<String>::new());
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

/// Three tall toasts: as many as fit whole, newest first, and the hint
/// counts the rest; in a window too short for even the newest whole, it
/// shows shortened (a line of title, the body in the rows left), never
/// past the grid.
#[test]
fn tall_toasts_in_a_short_window_show_fewer_and_count_the_rest() {
    let words = "Claude Code: Claude needs your permission to use Bash: cargo test --workspace --no-fail-fast, in ~/source/rust/klugutils/products/ply and then some more words";
    let tall: Vec<ToastView> = [5, 6, 7]
        .into_iter()
        .map(|p| {
            view(
                p,
                "claude wants attention",
                "work · claude · pane 1",
                words,
                Tone::Attention,
            )
        })
        .collect();
    // Each: a title line, four of body, the place: six rows.
    let st = compose_toasts(&tall, 120, 30, 0).unwrap();
    assert_eq!(boxes(&st), [(5, 0, 6), (6, 6, 6), (7, 12, 6)]);
    assert_eq!(st.lines()[18].trim_start(), TOAST_HINT);
    for (rows, shown) in [(19, 3), (18, 2), (13, 2), (12, 1), (7, 1)] {
        let st = compose_toasts(&tall, 120, rows, 0).unwrap();
        assert_eq!(st.boxes.len(), shown, "{rows} rows");
        assert!(st.rect.h <= rows, "{rows} rows: {:?}", st.rect);
        let hint = st.lines().last().unwrap().trim_start().to_string();
        match 3 - shown {
            0 => assert_eq!(hint, TOAST_HINT),
            more => assert_eq!(hint, format!("+{more} more · {TOAST_HINT}")),
        }
    }
    // Six rows: the newest, shortened to five, and the hint.
    let st = compose_toasts(&tall, 120, 6, 0).unwrap();
    assert_eq!(boxes(&st), [(5, 0, 5)]);
    let lines = st.lines();
    assert_eq!(lines[0], "claude wants attention");
    assert!(lines[3].ends_with('…'), "{:?}", lines[3]);
    assert_eq!(lines[4], "work · claude · pane 1");
    assert_eq!(lines[5].trim_start(), format!("+2 more · {TOAST_HINT}"));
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
    // A card too narrow for the count (beside a wide sidebar): plain,
    // and the lines wrap to the narrow card.
    let st = compose_toasts(&toasts, 80, 24, 64).unwrap();
    assert!(st.rect.w < 23, "{:?}", st.rect);
    assert_eq!(st.lines().last().unwrap().trim_start(), TOAST_HINT);
    for l in st.lines() {
        assert!(l.chars().count() <= (st.rect.w - 2) as usize, "{l:?}");
    }
}

/// The card is a desktop banner's: a solid blue from the theme (its
/// ANSI blue at the banner's weight) or the banner's own, white text at
/// AAA contrast on it in every built-in theme, the dim lines easy to
/// read, and each tone's stripe one that stands out from the card — a
/// failure is never a dark red on dark blue.
#[test]
fn the_card_is_blue_and_its_text_reads_in_every_built_in_theme() {
    let mut themes = vec![("signature".to_string(), palette::ThemeColors::default())];
    for name in ply_config::builtin_theme_names() {
        let t = ply_config::preset_theme(name).unwrap_or_else(|| panic!("{name}"));
        themes.push((name.to_string(), palette::ThemeColors::from(&t)));
    }
    assert!(themes.len() > 20);
    for (name, theme) in &themes {
        let card = toast_card(theme);
        let [r, g, b] = card;
        assert!(b > r && b >= g, "{name}: {card:?} is not blue");
        let text = contrast(TOAST_TEXT, card);
        assert!(text >= TOAST_TEXT_CONTRAST, "{name}: text {text:.2}");
        let dim = contrast(toast_dim(card), card);
        assert!(dim >= TOAST_DIM_CONTRAST, "{name}: dim {dim:.2}");
        for tone in 0..3 {
            let c = toast_tone(theme, card, tone);
            let k = contrast(c, card);
            assert!(k >= TOAST_TONE_CONTRAST, "{name}: tone {tone} {c:?} {k:.2}");
        }
        // Failed still reads red: more red than green or blue.
        let [fr, fg, fb] = toast_tone(theme, card, 1);
        assert!(fr > fg && fr > fb, "{name}: failed is {:?}", [fr, fg, fb]);
    }
    // The banner's own blue where a theme has none.
    let mut grey = palette::ThemeColors::default();
    grey.ansi[4] = [0x80, 0x80, 0x80];
    assert_eq!(toast_card(&grey), BANNER_BLUE);
    grey.ansi[4] = [0xd0, 0x40, 0x40];
    assert_eq!(toast_card(&grey), BANNER_BLUE);
    assert!(contrast(TOAST_TEXT, BANNER_BLUE) >= TOAST_TEXT_CONTRAST);
}

/// The look: the card solid (no glass), titles bold, the stripe inside
/// the card for every toast, as tall as the toast.
#[test]
fn the_card_is_solid_with_bold_titles_and_a_stripe_a_toast() {
    let st = compose_toasts(&three(), 80, 24, 0).unwrap();
    let (cw, lh) = (10.0, 20.0);
    let px = [
        8.0 + st.rect.x as f32 * cw,
        0.0,
        st.rect.w as f32 * cw,
        st.rect.h as f32 * lh,
    ];
    let theme = palette::ThemeColors::default();
    let look = toast_look(&theme, &st, px, 0.0, (cw, lh), 2.0);
    let card = look.rects[0];
    assert_eq!(card.alpha, 1.0);
    assert_eq!(card.color, toast_card(&theme));
    for (k, (_, bold)) in look.text.iter().take(3).enumerate() {
        assert!(bold, "title {k} bold");
    }
    assert!(!look.text[3].1 && !look.text[4].1 && !look.text[5].1);
    for (_, b, tone) in &st.boxes {
        let c = toast_tone(&theme, card.color, tone_index(*tone));
        let stripe = look
            .rects
            .iter()
            .find(|r| r.color == c && r.y >= b.y as f32 * lh && r.y < (b.y + b.h) as f32 * lh)
            .unwrap_or_else(|| panic!("no stripe for {b:?}"));
        assert!(stripe.x > px[0] && stripe.x + stripe.w <= px[0] + cw);
        assert!(stripe.y + stripe.h <= (b.y + b.h) as f32 * lh);
    }
}

/// Outside its box every cell is the pane's; inside, the grid's text is
/// cut away exactly at the box (it is one of the holes the rows' bounds
/// go round), and the rows below it keep their whole width. A tall stack
/// too.
#[test]
fn the_panes_underneath_are_untouched_outside_the_box() {
    let (cols, rows) = (80u16, 24u16);
    let words = "Claude Code: Claude needs your permission to use Bash: cargo test --workspace --no-fail-fast";
    let mut tall = three();
    tall.insert(
        0,
        view(
            1,
            "claude wants attention",
            "work · claude · pane 1",
            words,
            Tone::Attention,
        ),
    );
    for toasts in [three(), tall] {
        let st = compose_toasts(&toasts, cols, rows, 0).unwrap();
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
    let w = st.rect.w as f32 * 10.0;
    let y0 = 28.0;
    assert_eq!(b[0], (Some(PaneId(7)), [x0, y0, w, 60.0]));
    let mid = x0 + w / 2.0;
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
    assert_eq!(hit_toast(&b, x0 + w, y0 + 10.0), None);
    assert_eq!(hit_toast(&b, mid, y0 - 1.0), None);
    assert_eq!(hit_toast(&b, mid, y0 + 200.0), None);
    assert_eq!(hit_toast(&[], mid, y0 + 10.0), None, "no toasts: nothing");
}

/// A tall toast is one target: a click on any of its lines — the title,
/// every wrapped line of the body, the place — goes to its pane, and the
/// next toast starts where it ends.
#[test]
fn a_click_on_any_line_of_a_tall_toast_names_its_pane() {
    let chrome = Chrome {
        width: 1216.0,
        height: 600.0,
        padding: 8.0,
        padding_y: 0.0,
        cell: (10.0, 20.0),
        lights: 28.0,
        tab_bar: TabBar::Hidden,
        banner: 0.0,
    };
    let words = "Claude Code: Claude needs your permission to use Bash: cargo test --workspace --no-fail-fast, in ~/source/rust/klugutils/products/ply";
    let toasts = [
        view(
            5,
            "claude wants attention",
            "work · claude · pane 1",
            words,
            Tone::Attention,
        ),
        view(
            7,
            "signals failed (exit 2)",
            "work · signals · pane 1",
            "cargo test · ran 4m 12s",
            Tone::Failed,
        ),
    ];
    let st = compose_toasts(&toasts, 120, 28, 0).unwrap();
    assert_eq!(boxes(&st), [(5, 0, 5), (7, 5, 3)]);
    let b = toast_bounds(&st, &chrome);
    let mid = 8.0 + (st.rect.x as f32 + st.rect.w as f32 / 2.0) * 10.0;
    for row in 0..5 {
        let y = 28.0 + row as f32 * 20.0 + 10.0;
        assert_eq!(
            hit_toast(&b, mid, y),
            Some(ToastHit::Pane(PaneId(5))),
            "line {row}: {:?}",
            st.lines()[row]
        );
    }
    for row in 5..8 {
        let y = 28.0 + row as f32 * 20.0 + 10.0;
        assert_eq!(hit_toast(&b, mid, y), Some(ToastHit::Pane(PaneId(7))));
    }
    assert_eq!(
        hit_toast(&b, mid, 28.0 + 8.0 * 20.0 + 10.0),
        Some(ToastHit::Dismiss)
    );
    assert_eq!(hit_toast(&b, mid, 28.0 + 9.0 * 20.0 + 10.0), None);
}
/// Not a check: the stack over an 80-column grid, as cells.
#[test]
fn picture() {
    let st = compose_toasts(&three(), 80, 14, 0).unwrap();
    let drawn = with_stack(&pane_cells(80, 14), &st);
    println!("{}", show(&drawn));
}

/// Not a check: `PLY_TOAST_PICTURES=<dir> cargo test -p ply-gui --bins
/// toast_tests::pictures -- --nocapture` draws the toasts as the window
/// does (`compose_toasts`, `toast_look`, the same text attributes),
/// rasterised on the CPU over a grid of pane text: no GPU, no window.
/// One PNG per scene and theme. Without the variable it does nothing.
#[test]
fn pictures() {
    let Some(dir) = std::env::var_os("PLY_TOAST_PICTURES") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).unwrap();
    let family = if family_usable("Iosevka") {
        "Iosevka"
    } else {
        "Menlo"
    };
    const SIZE: f32 = 26.0;
    const LINE: f32 = 34.0;
    let fonts = font_db(family);
    let mut fs = fonts.font_system();
    let mut cache = SwashCache::new();
    let cell_w = estimate_cell_width(&mut fs, SIZE, LINE, family);
    let attention = view(
        5,
        "claude wants attention",
        "work · claude · pane 1",
        "Claude Code: Claude needs your permission to use Bash: cargo test --workspace --no-fail-fast -- --test-threads=1, in ~/source/rust/klugutils/products/ply",
        Tone::Attention,
    );
    let failed = view(
        7,
        "build failed (exit 101)",
        "work · build · pane 1",
        "cargo test --workspace --no-fail-fast · ran 3m 12s",
        Tone::Failed,
    );
    let finished = view(
        9,
        "build finished",
        "work · build · pane 2",
        "cargo build --release · ran 1m 4s",
        Tone::Done,
    );
    let mut five = vec![attention, failed, finished];
    five.extend([
        view(
            2,
            "web finished",
            "work · web · pane 1",
            "npm run build · ran 21s",
            Tone::Done,
        ),
        view(
            3,
            "signals went quiet",
            "work · signals · pane 2",
            "claude · ran 4m 12s",
            Tone::Done,
        ),
    ]);
    let scenes: [(&str, Vec<ToastView>); 4] = [
        ("attention", vec![attention]),
        ("failed", vec![failed]),
        ("finished", vec![finished]),
        ("stacked", five),
    ];
    let themes = [
        ("default", palette::ThemeColors::default()),
        (
            "github-light",
            palette::ThemeColors::from(&ply_config::preset_theme("GitHub Light").unwrap()),
        ),
    ];
    let (cols, rows) = (110u16, 30u16);
    let pad = 16.0f32;
    let width = (pad * 2.0 + cols as f32 * cell_w).ceil() as u32;
    let height = (pad * 2.0 + rows as f32 * LINE).ceil() as u32;
    for (tname, theme) in &themes {
        for (sname, toasts) in &scenes {
            let mut img = image::RgbImage::from_pixel(width, height, image::Rgb(theme.bg));
            // The panes: a shell's worth of text on every row.
            let pane_text: Vec<String> = pane_cells(cols, rows)
                .iter()
                .map(|r| r.iter().collect())
                .collect();
            let mut buf = Buffer::new(&mut fs, Metrics::new(SIZE, LINE));
            buf.set_size(&mut fs, Some(width as f32), Some(height as f32));
            buf.set_wrap(&mut fs, glyphon::cosmic_text::Wrap::None);
            buf.set_text(
                &mut fs,
                &pane_text.join("\n"),
                Attrs::new().family(fam(family)),
                Shaping::Advanced,
            );
            buf.shape_until_scroll(&mut fs, false);
            let fg = theme.fg;
            paint_text(
                &mut img,
                &mut fs,
                &mut cache,
                &buf,
                (pad, pad),
                Color::rgb(fg[0], fg[1], fg[2]),
                None,
            );
            let st = compose_toasts(toasts, cols, rows, 0).expect("shows");
            let px = [
                pad + st.rect.x as f32 * cell_w,
                pad + st.rect.y as f32 * LINE,
                st.rect.w as f32 * cell_w,
                st.rect.h as f32 * LINE,
            ];
            // The grid's text is cut around the card (it is a hole).
            fill(&mut img, px, theme.bg, 1.0);
            let look = toast_look(theme, &st, px, pad, (cell_w, LINE), 2.0);
            for r in &look.rects {
                fill(&mut img, [r.x, r.y, r.w, r.h], r.color, r.alpha);
            }
            let base = Attrs::new().family(fam(family));
            let attrs = look.text.map(|(c, bold)| {
                let a = base.color(Color::rgba(c[0], c[1], c[2], c[3]));
                if bold { a.weight(Weight::BOLD) } else { a }
            });
            let mut tb = Buffer::new(&mut fs, Metrics::new(SIZE, LINE));
            tb.set_size(&mut fs, Some(px[2] - cell_w * 2.0 + 1.0), Some(px[3]));
            tb.set_wrap(&mut fs, glyphon::cosmic_text::Wrap::None);
            set_rich_pinned(
                &mut tb,
                &mut fs,
                st.spans
                    .iter()
                    .map(|(r, k)| (&st.text[r.clone()], attrs[(*k as usize).min(5)])),
                base,
            );
            tb.shape_until_scroll(&mut fs, false);
            paint_text(
                &mut img,
                &mut fs,
                &mut cache,
                &tb,
                (px[0] + cell_w, px[1]),
                Color::rgb(255, 255, 255),
                Some(px),
            );
            let path = dir.join(format!("{tname}-{sname}.png"));
            img.save(&path).unwrap();
            println!("{}", path.display());
        }
    }
}

/// `[x, y, w, h]` px of `img` in `color` at `alpha` over what is there.
fn fill(img: &mut image::RgbImage, [x, y, w, h]: [f32; 4], color: [u8; 3], alpha: f32) {
    let (x0, y0) = (x.round().max(0.0) as u32, y.round().max(0.0) as u32);
    let (x1, y1) = (
        ((x + w).round() as u32).min(img.width()),
        ((y + h).round() as u32).min(img.height()),
    );
    for py in y0..y1 {
        for px in x0..x1 {
            let p = img.get_pixel_mut(px, py);
            for i in 0..3 {
                p.0[i] = (color[i] as f32 * alpha + p.0[i] as f32 * (1.0 - alpha)).round() as u8;
            }
        }
    }
}

/// Rasterise `buf` with its top left at `at`, inside `clip` if given.
fn paint_text(
    img: &mut image::RgbImage,
    fs: &mut FontSystem,
    cache: &mut SwashCache,
    buf: &Buffer,
    at: (f32, f32),
    color: Color,
    clip: Option<[f32; 4]>,
) {
    let [cx, cy, cw, ch] = clip.unwrap_or([0.0, 0.0, img.width() as f32, img.height() as f32]);
    buf.draw(fs, cache, color, |gx, gy, w, h, c| {
        let a = c.a() as f32 / 255.0;
        for dy in 0..h as i32 {
            for dx in 0..w as i32 {
                let (px, py) = (at.0 as i32 + gx + dx, at.1 as i32 + gy + dy);
                if (px as f32) < cx
                    || (py as f32) < cy
                    || px as f32 >= cx + cw
                    || py as f32 >= cy + ch
                    || px < 0
                    || py < 0
                    || px >= img.width() as i32
                    || py >= img.height() as i32
                {
                    continue;
                }
                let p = img.get_pixel_mut(px as u32, py as u32);
                for (i, v) in [c.r(), c.g(), c.b()].into_iter().enumerate() {
                    p.0[i] = (v as f32 * a + p.0[i] as f32 * (1.0 - a)).round() as u8;
                }
            }
        }
    });
}
