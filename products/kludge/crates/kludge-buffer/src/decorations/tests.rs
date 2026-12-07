use super::*;
use edtui::{EditorTheme, EditorView};
use ratatui::widgets::Widget;

fn state(text: &str) -> EditorState {
    EditorState::new(Lines::from(text))
}

fn opts() -> RenderOpts {
    RenderOpts {
        whitespace: WhitespaceMode::All,
        indent_guides: true,
        indent_width: IndentWidth::Fixed(2),
        cursor_line: true,
        trailing_whitespace: true,
        bracket_pairs: true,
        rulers: vec![],
        tab_width: 4,
        wrap: true,
        unicode_glyphs: false,
        ..RenderOpts::default()
    }
}

/// Render a fixture through the real `EditorView` and hand back the
/// resulting cell buffer plus the viewport offset edtui settled on.
fn render_edtui(st: &mut EditorState, area: Rect, wrap: bool, tab_width: usize) -> CellBuffer {
    let mut buf = CellBuffer::empty(area);
    let view = EditorView::new(st)
        .theme(
            EditorTheme::default()
                .base(Style::default())
                .hide_status_line(),
        )
        .wrap(wrap)
        .tab_width(tab_width);
    Widget::render(view, area, &mut buf);
    buf
}

// -------------------------------------------------------------------
// ScreenMap ≡ EditorView
// -------------------------------------------------------------------

/// The only fragile piece: assert the map agrees with what edtui really
/// painted, so an edtui upgrade fails loudly instead of drawing dots in
/// the wrong column.
fn assert_map_matches(name: &str, text: &str, cursor: Index2, area: Rect, wrap: bool, tw: usize) {
    assert_map_matches_hidden(name, text, cursor, area, wrap, tw, HiddenRows::default());
}

fn assert_map_matches_hidden(
    name: &str,
    text: &str,
    cursor: Index2,
    area: Rect,
    wrap: bool,
    tw: usize,
    hidden: HiddenRows,
) {
    let mut st = state(text);
    st.cursor = cursor;
    st.hidden = hidden;
    let buf = render_edtui(&mut st, area, wrap, tw);
    let map =
        ScreenMap::build_with_hidden(&st.lines, st.viewport_offset(), area, wrap, tw, &st.hidden);

    for y in 0..area.height as usize {
        for x in 0..area.width as usize {
            let cell = &buf[(area.x + x as u16, area.y + y as u16)];
            match map.at(x, y) {
                Some((row, col, true)) => {
                    let ch = st.lines.get(RowIndex::new(row)).and_then(|l| l.get(col));
                    let Some(&ch) = ch else { continue };
                    if ch == ' ' || ch == '\t' {
                        continue;
                    }
                    assert_eq!(
                        cell.symbol(),
                        ch.to_string(),
                        "{name}: cell ({x},{y}) should show {ch:?} from ({row},{col})"
                    );
                }
                // Continuation cells of a wide char / tab: ratatui
                // blanks them, nothing to assert.
                Some((_, _, false)) => {}
                None => assert_eq!(
                    cell.symbol(),
                    " ",
                    "{name}: cell ({x},{y}) is past end-of-line and should be blank"
                ),
            }
        }
    }
}

/// Plan test 5 (breakindent): a wrapped indented line's continuation rows
/// start at its indent, in the patched `EditorView` and in the map; the
/// cursor on a continuation row is drawn there too; a line too deep for
/// `BREAK_INDENT_MIN_WIDTH` wraps without one.
#[test]
fn screen_map_matches_edtui_break_indent() {
    let text = "top\n        abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJ\nend\n";
    let area = Rect::new(0, 0, 30, 6);
    let mut st = state(text);
    // On `z`, which wraps onto the second visual row of line 1.
    st.cursor = Index2::new(1, 8 + 25);
    let mut buf = CellBuffer::empty(area);
    let view = EditorView::new(&mut st)
        .theme(EditorTheme::default().base(Style::default()).hide_status_line())
        .wrap(true)
        .tab_width(4)
        .break_indent(true);
    Widget::render(view, area, &mut buf);
    let map = ScreenMap::build_full(
        &st.lines,
        st.viewport_offset(),
        area,
        true,
        4,
        &st.hidden,
        true,
    );
    // Row 2 (line 1's continuation) starts at column 8.
    assert_eq!(map.at(7, 2), None, "the indent is blank");
    assert_eq!(map.at(8, 2).map(|(r, _, _)| r), Some(1));
    let row2: String = (0..30).map(|x| buf[(x, 2)].symbol().to_string()).collect();
    // 30 cells, then 22 per continuation row.
    assert_eq!(row2.trim_end(), format!("{}wxyz0123456789ABCDEFGH", " ".repeat(8)));
    let row3: String = (0..30).map(|x| buf[(x, 3)].symbol().to_string()).collect();
    assert_eq!(row3.trim_end(), format!("{}IJ", " ".repeat(8)));
    for y in 0..area.height as usize {
        for x in 0..area.width as usize {
            if let Some((row, col, true)) = map.at(x, y) {
                let ch = st.lines.get(RowIndex::new(row)).and_then(|l| l.get(col)).copied();
                if let Some(ch) = ch.filter(|c| *c != ' ') {
                    assert_eq!(buf[(x as u16, y as u16)].symbol(), ch.to_string(), "({x},{y})");
                }
            }
        }
    }
    let p = st.cursor_screen_position().expect("cursor drawn");
    assert_eq!((p.x, p.y), (8 + 3, 2), "the cursor sits after the indent");
    // Too deep to indent: 30 - 20 < 12.
    assert_eq!(edtui::break_indent_width(&['\t'; 3], 30, 4), 0);
    assert_eq!(edtui::break_indent_width(&[' ', ' ', 'x'], 30, 4), 2);
}

#[test]
fn screen_map_matches_edtui_plain_ascii() {
    assert_map_matches(
        "ascii",
        "fn main() {\n    let x = 1;\n}\n",
        Index2::new(0, 0),
        Rect::new(0, 0, 20, 6),
        true,
        2,
    );
}

#[test]
fn screen_map_matches_edtui_tabs_width_2() {
    assert_map_matches(
        "tabs2",
        "\tone\n\t\ttwo\nzero\n",
        Index2::new(0, 0),
        Rect::new(0, 0, 20, 5),
        true,
        2,
    );
}

#[test]
fn screen_map_matches_edtui_tabs_width_4() {
    assert_map_matches(
        "tabs4",
        "\tone\n\t\ttwo\nzero\n",
        Index2::new(0, 0),
        Rect::new(0, 0, 20, 5),
        true,
        4,
    );
}

#[test]
fn screen_map_matches_edtui_wrapped_long_line() {
    assert_map_matches(
        "wrapped",
        "abcdefghijklmnopqrstuvwxyz0123456789\nshort\n",
        Index2::new(0, 0),
        Rect::new(0, 0, 10, 8),
        true,
        2,
    );
}

#[test]
fn screen_map_matches_edtui_nowrap_scrolled() {
    // Cursor far past the right edge: edtui scrolls horizontally and the
    // map has to reproduce the `col_skips` char skip.
    assert_map_matches(
        "nowrap-scrolled",
        "abcdefghijklmnopqrstuvwxyz0123456789\nshort\n",
        Index2::new(0, 30),
        Rect::new(0, 0, 10, 4),
        false,
        2,
    );
}

#[test]
fn screen_map_matches_edtui_wide_chars() {
    assert_map_matches(
        "wide",
        "a🦀b é c\nplain\n",
        Index2::new(0, 0),
        Rect::new(0, 0, 12, 4),
        true,
        2,
    );
}

/// Plan test 10: a closed fold (rows 2..=5 hidden) must drop out of the
/// map exactly as it drops out of the patched `EditorView`, wrapped or
/// not, scrolled or not.
#[test]
fn screen_map_matches_edtui_closed_fold() {
    let text =
        "fn a() {\n    one\n    two two two two two\n    three\n    four\n}\nfn b() {\n    x\n}\n";
    for wrap in [true, false] {
        assert_map_matches_hidden(
            "fold",
            text,
            Index2::new(6, 0),
            Rect::new(0, 0, 12, 5),
            wrap,
            4,
            HiddenRows::new(std::iter::once(1..5)),
        );
    }
    // Cursor far below, so the viewport has scrolled past the fold.
    let long: String = (0..40).map(|i| format!("row {i}\n")).collect();
    assert_map_matches_hidden(
        "fold-scrolled",
        &long,
        Index2::new(30, 0),
        Rect::new(0, 0, 12, 6),
        true,
        4,
        HiddenRows::new([3..20, 24..27]),
    );
}

#[test]
fn screen_map_marks_tab_cells() {
    let st = state("\tx\n");
    let map = ScreenMap::build(&st.lines, (0, 0), Rect::new(0, 0, 10, 2), true, 4);
    assert_eq!(map.at(0, 0), Some((0, 0, true)));
    assert_eq!(map.at(1, 0), Some((0, 0, false)));
    assert_eq!(map.at(3, 0), Some((0, 0, false)));
    assert_eq!(map.at(4, 0), Some((0, 1, true)));
    assert_eq!(map.at(5, 0), None);
}

// -------------------------------------------------------------------
// Whitespace modes
// -------------------------------------------------------------------

fn marked(text: &str, mode: WhitespaceMode, selection: Option<(usize, usize)>) -> Vec<usize> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    mark_whitespace(&chars, mode, selection, &mut out);
    out.iter()
        .enumerate()
        .filter(|(_, m)| **m)
        .map(|(i, _)| i)
        .collect()
}

#[test]
fn whitespace_modes() {
    let line = "  a b  ";
    assert_eq!(
        marked(line, WhitespaceMode::Boundary, None),
        vec![0, 1, 5, 6]
    );
    assert_eq!(marked(line, WhitespaceMode::All, None), vec![0, 1, 3, 5, 6]);
    assert_eq!(marked(line, WhitespaceMode::Trailing, None), vec![5, 6]);
    assert_eq!(
        marked(line, WhitespaceMode::None, None),
        Vec::<usize>::new()
    );
    assert_eq!(
        marked(line, WhitespaceMode::Selection, Some((0, 3))),
        vec![0, 1, 3]
    );
}

#[test]
fn whitespace_boundary_marks_inner_runs_of_two() {
    assert_eq!(marked("a  b c", WhitespaceMode::Boundary, None), vec![1, 2]);
    // A tab always shows, even alone between words.
    assert_eq!(marked("a\tb", WhitespaceMode::Boundary, None), vec![1]);
}

// -------------------------------------------------------------------
// Glyph painting
// -------------------------------------------------------------------

/// Run the full post-pass over a fixture and return the painted cells.
fn paint(
    text: &str,
    cursor: Index2,
    area: Rect,
    o: &RenderOpts,
    focused: bool,
    iw: usize,
) -> (CellBuffer, EditorState) {
    let mut st = state(text);
    st.cursor = cursor;
    let mut buf = render_edtui(&mut st, area, o.wrap, o.tab_width);
    let map = ScreenMap::build(&st.lines, st.viewport_offset(), area, o.wrap, o.tab_width);
    paint_glyphs(&mut buf, area, &map, &st, o, focused, iw);
    (buf, st)
}

fn row_symbols(buf: &CellBuffer, area: Rect, y: u16) -> String {
    (0..area.width)
        .map(|x| buf[(area.x + x, area.y + y)].symbol().to_string())
        .collect()
}

#[test]
fn tabs_draw_ascii_arrow_then_blanks() {
    let mut o = opts();
    o.tab_width = 4;
    o.indent_guides = false;
    let area = Rect::new(0, 0, 8, 2);
    let (buf, _) = paint("\tx\n", Index2::new(1, 0), area, &o, false, 4);
    assert_eq!(row_symbols(&buf, area, 0), ">   x   ");
}

#[test]
fn spaces_draw_ascii_dots() {
    let mut o = opts();
    o.indent_guides = false;
    let area = Rect::new(0, 0, 8, 2);
    let (buf, _) = paint("  a b\n", Index2::new(1, 0), area, &o, false, 2);
    assert_eq!(row_symbols(&buf, area, 0), "..a.b   ");
}

/// A tab keeps its arrow even where a guide column lands on it; with
/// whitespace glyphs off the guide takes the cell back, so tab-indented
/// files still show guides.
#[test]
fn tab_arrow_wins_over_a_guide_unless_glyphs_are_off() {
    let mut o = opts();
    o.tab_width = 4;
    let area = Rect::new(0, 0, 14, 3);
    let (buf, _) = paint("a\n\t\tb\n", Index2::new(0, 0), area, &o, false, 4);
    assert_eq!(row_symbols(&buf, area, 1), ">   >   b     ");

    o.whitespace = WhitespaceMode::None;
    let (buf, _) = paint("a\n\t\tb\n", Index2::new(0, 0), area, &o, false, 4);
    assert_eq!(row_symbols(&buf, area, 1), "\u{2502}   \u{2502}   b     ");
}

#[test]
fn indent_guides_at_multiples() {
    let mut o = opts();
    o.whitespace = WhitespaceMode::None;
    let area = Rect::new(0, 0, 10, 3);
    // Indent width 2 → guides at visual columns 0 and 2.
    let (buf, _) = paint("a\n    b\n", Index2::new(0, 0), area, &o, false, 2);
    assert_eq!(row_symbols(&buf, area, 1), "│ │ b     ");
}

#[test]
fn indent_guides_partial_indent_still_draws_every_multiple() {
    let mut o = opts();
    o.whitespace = WhitespaceMode::None;
    let area = Rect::new(0, 0, 10, 3);
    // Indent 3 with width 2 → guides at visual columns 0 and 2.
    let (buf, _) = paint("a\n   b\n", Index2::new(0, 0), area, &o, false, 2);
    assert_eq!(row_symbols(&buf, area, 1), "\u{2502} \u{2502}b      ");
}

#[test]
fn indent_guides_blank_line_inherits_deeper_neighbour() {
    let mut o = opts();
    o.whitespace = WhitespaceMode::None;
    let area = Rect::new(0, 0, 10, 4);
    // Line 1 is blank but sits between a 2-space and a 4-space line —
    // it carries the deeper neighbour's guides.
    let (buf, _) = paint("  a\n\n    b\n", Index2::new(0, 0), area, &o, false, 2);
    assert_eq!(row_symbols(&buf, area, 1), "│ │       ");
}

#[test]
fn indent_guides_active_block_is_brighter() {
    let mut o = opts();
    o.whitespace = WhitespaceMode::None;
    let area = Rect::new(0, 0, 10, 3);
    let (buf, _) = paint("a\n    b\n", Index2::new(1, 4), area, &o, true, 2);
    // Cursor line indent is 4 → its block's guide is the one at col 2.
    assert_eq!(buf[(0, 1)].fg, GLYPH_FG);
    assert_eq!(buf[(2, 1)].fg, ACTIVE_GUIDE_FG);
}

/// With dots on (the default `boundary`), a guide column keeps its dot -
/// every space is a dot, two for a two-space indent, as VS Code shows
/// them - and the guide is the shade under it: `GUIDE_BG`, the cursor's
/// block `ACTIVE_GUIDE_BG`, a dot off the guide none. The dot keeps the
/// glyph colour; the cursor band wins on its own row.
#[test]
fn a_guide_column_keeps_its_dot_on_the_guide_shade() {
    let mut o = opts();
    o.whitespace = WhitespaceMode::Boundary;
    let area = Rect::new(0, 0, 8, 4);
    // Cursor on `  x`: indent 2, so the active guide is the one at col 0.
    // Unfocused, so no cursor band covers the row.
    let (buf, _) = paint("a\n  x\n", Index2::new(1, 2), area, &o, false, 2);
    assert_eq!(row_symbols(&buf, area, 1), "..x     ");
    assert_eq!(buf[(0, 1)].fg, GLYPH_FG, "a dot keeps the glyph colour");
    assert_eq!(buf[(0, 1)].bg, ACTIVE_GUIDE_BG, "the active guide's shade");
    assert_eq!(buf[(1, 1)].fg, GLYPH_FG);
    assert_eq!(
        buf[(1, 1)].bg,
        Color::Reset,
        "a dot off the guide: no shade"
    );

    // A deeper line: both guide columns are dots; the inactive one has
    // the ordinary shade, the active one the brighter.
    let (buf, _) = paint("a\n    y\n", Index2::new(1, 4), area, &o, false, 2);
    assert_eq!(row_symbols(&buf, area, 1), "....y   ");
    assert_eq!(buf[(0, 1)].bg, GUIDE_BG);
    assert_eq!(buf[(2, 1)].bg, ACTIVE_GUIDE_BG);
    assert_eq!(buf[(0, 1)].fg, GLYPH_FG);
    assert_eq!(buf[(2, 1)].fg, GLYPH_FG);
    assert_eq!(buf[(1, 1)].bg, Color::Reset);
    assert_eq!(buf[(3, 1)].bg, Color::Reset);

    // Focused: the cursor band wins on the cursor's row, the shade stays
    // on the block's other rows.
    let (buf, _) = paint("a\n    y\n    z\n", Index2::new(1, 4), area, &o, true, 2);
    assert_eq!(buf[(0, 1)].bg, CURSOR_LINE_BG);
    assert_eq!(buf[(0, 2)].bg, GUIDE_BG);
    assert_eq!(buf[(2, 2)].bg, ACTIVE_GUIDE_BG);

    // The unicode dot likewise.
    o.unicode_glyphs = true;
    let (buf, _) = paint("a\n  x\n", Index2::new(1, 2), area, &o, false, 2);
    assert_eq!(buf[(0, 1)].symbol(), SPACE_GLYPH_UNICODE);
    assert_eq!(buf[(0, 1)].bg, ACTIVE_GUIDE_BG);
}

/// The guide bar stays wherever no whitespace glyph applies: glyphs off,
/// a `trailing` / `selection` mode outside its run, and a blank line's
/// guides past its end. The bar sits on the guide shade too.
#[test]
fn guides_still_draw_where_no_glyph_applies() {
    let mut o = opts();
    let area = Rect::new(0, 0, 8, 4);
    o.whitespace = WhitespaceMode::None;
    let (buf, _) = paint("a\n  x\n", Index2::new(0, 0), area, &o, false, 2);
    assert_eq!(row_symbols(&buf, area, 1), "\u{2502} x     ");
    assert_eq!(buf[(0, 1)].bg, GUIDE_BG);
    assert_eq!(buf[(1, 1)].bg, Color::Reset);

    o.whitespace = WhitespaceMode::Trailing;
    let (buf, _) = paint("a\n  x  \n", Index2::new(0, 0), area, &o, false, 2);
    assert_eq!(row_symbols(&buf, area, 1), "\u{2502} x..   ");
    assert_eq!(buf[(0, 1)].bg, GUIDE_BG);

    o.whitespace = WhitespaceMode::Selection;
    let (buf, _) = paint("a\n  x\n", Index2::new(0, 0), area, &o, false, 2);
    assert_eq!(row_symbols(&buf, area, 1), "\u{2502} x     ");
    assert_eq!(buf[(0, 1)].bg, GUIDE_BG);

    // A blank line between indented lines has no spaces to dot: bars,
    // shaded like the dotted columns around them.
    o.whitespace = WhitespaceMode::Boundary;
    let (buf, _) = paint("  a\n\n    b\n", Index2::new(0, 0), area, &o, false, 2);
    assert_eq!(row_symbols(&buf, area, 0), "..a     ");
    assert_eq!(row_symbols(&buf, area, 1), "\u{2502} \u{2502}     ");
    assert_eq!(row_symbols(&buf, area, 2), "....b   ");
    // The cursor's row `  a` sits at indent 2: col 0 is its block.
    assert_eq!(buf[(0, 1)].bg, ACTIVE_GUIDE_BG);
    assert_eq!(buf[(2, 1)].bg, GUIDE_BG);
    assert_eq!(buf[(1, 1)].bg, Color::Reset);
    assert_eq!(buf[(2, 2)].bg, GUIDE_BG);
}

#[test]
fn indent_width_auto_detect() {
    assert_eq!(detect_indent_width(&Lines::from("a\n  b\n"), 4), 2);
    assert_eq!(detect_indent_width(&Lines::from("a\n    b\n"), 4), 4);
    assert_eq!(detect_indent_width(&Lines::from("a\n\tb\n"), 8), 8);
    assert_eq!(detect_indent_width(&Lines::from("a\nb\n"), 4), 4);
}

#[test]
fn cursor_line_spans_full_row() {
    let mut o = opts();
    o.whitespace = WhitespaceMode::None;
    o.indent_guides = false;
    let area = Rect::new(0, 0, 12, 3);
    let (buf, _) = paint("aa\nbb\n", Index2::new(1, 0), area, &o, true, 2);
    for x in 0..area.width {
        // x == 0 is the cursor cell, which edtui already painted with the
        // cursor style — the band must not clobber it.
        if x > 0 {
            assert_eq!(buf[(x, 1)].bg, CURSOR_LINE_BG, "cell {x} of the cursor row");
        }
        assert_eq!(buf[(x, 0)].bg, Color::Reset, "cell {x} of a non-cursor row");
    }

    // Unfocused panes get no band.
    let (buf, _) = paint("aa\nbb\n", Index2::new(1, 0), area, &o, false, 2);
    for x in 1..area.width {
        assert_eq!(buf[(x, 1)].bg, Color::Reset);
    }
}

#[test]
fn rulers_tint_column() {
    let mut o = opts();
    o.whitespace = WhitespaceMode::None;
    o.indent_guides = false;
    o.cursor_line = false;
    o.rulers = vec![6];
    o.wrap = true;
    let area = Rect::new(0, 0, 12, 3);
    let (buf, _) = paint("aa\nbb\n", Index2::new(0, 0), area, &o, false, 2);
    for y in 0..area.height {
        assert_eq!(buf[(6, y)].bg, RULER_BG);
        assert_eq!(buf[(5, y)].bg, Color::Reset);
    }
}

#[test]
fn rulers_not_painted_when_scrolled_out() {
    let mut o = opts();
    o.whitespace = WhitespaceMode::None;
    o.indent_guides = false;
    o.cursor_line = false;
    o.rulers = vec![2];
    o.wrap = false;
    let area = Rect::new(0, 0, 10, 2);
    // Cursor past the right edge scrolls the pane; column 2 is off-screen.
    let text = "abcdefghijklmnopqrstuvwxyz\n";
    let (buf, st) = paint(text, Index2::new(0, 25), area, &o, false, 2);
    assert!(st.viewport_offset().0 > 2, "fixture must scroll right");
    let cursor = st.cursor_screen_position();
    for y in 0..area.height {
        for x in 0..area.width {
            if cursor == Some(Position::new(x, y)) {
                continue;
            }
            assert_eq!(buf[(x, y)].bg, Color::Reset, "cell ({x},{y})");
        }
    }
}

// -------------------------------------------------------------------
// Highlights — trailing whitespace
// -------------------------------------------------------------------

fn decor(st: &EditorState, o: &RenderOpts, ext: Option<&str>, focused: bool) -> Vec<Highlight> {
    let mut cache = BracketCache::new();
    let rows = 0..st.lines.len();
    decoration_highlights(st, o, focused, rows, ext, &mut cache, &[])
}

#[test]
fn trailing_highlight_covers_exactly_the_run() {
    let mut o = opts();
    o.bracket_pairs = false;
    let st = state("a  \nb\n  \n");
    let hl = decor(&st, &o, None, true);
    assert_eq!(hl.len(), 2);
    assert_eq!(hl[0].start, Index2::new(0, 1));
    assert_eq!(hl[0].end, Index2::new(0, 2));
    // A whitespace-only line is all trailing.
    assert_eq!(hl[1].start, Index2::new(2, 0));
    assert_eq!(hl[1].end, Index2::new(2, 1));
}

#[test]
fn trailing_highlight_skips_insert_mode_cursor_row() {
    let mut o = opts();
    o.bracket_pairs = false;
    let mut st = state("a  \nb  \n");
    st.mode = EditorMode::Insert;
    st.cursor = Index2::new(0, 3);
    let hl = decor(&st, &o, None, true);
    assert_eq!(hl.len(), 1);
    assert_eq!(hl[0].start.row, 1);

    // Back in normal mode both rows are flagged.
    st.mode = EditorMode::Normal;
    assert_eq!(decor(&st, &o, None, true).len(), 2);
}

#[test]
fn existing_highlights_keep_priority() {
    let mut o = opts();
    o.bracket_pairs = false;
    let st = state("a  \n");
    let diag = Highlight::new(
        Index2::new(0, 0),
        Index2::new(0, 2),
        Style::default().fg(Color::LightRed),
    );
    let mut cache = BracketCache::new();
    let hl = decoration_highlights(&st, &o, true, 0..1, None, &mut cache, &[diag]);
    assert!(hl.is_empty(), "a diagnostic already covers the run");
}

// -------------------------------------------------------------------
// Highlights — brackets
// -------------------------------------------------------------------

fn bracket_styles(
    text: &str,
    ext: Option<&str>,
    cursor: Index2,
    focused: bool,
) -> Vec<(usize, Style)> {
    let mut o = opts();
    o.trailing_whitespace = false;
    let mut st = state(text);
    st.cursor = cursor;
    decor(&st, &o, ext, focused)
        .into_iter()
        .map(|h| (h.start.col, h.style))
        .collect()
}

#[test]
fn brackets_cycle_by_depth() {
    let got = bracket_styles("((a)[b]{c})", None, Index2::new(9, 0), false);
    let cols: Vec<usize> = got.iter().map(|(c, _)| *c).collect();
    assert_eq!(cols, vec![0, 1, 3, 4, 6, 7, 9, 10]);
    let fg: Vec<Option<Color>> = got.iter().map(|(_, s)| s.fg).collect();
    assert_eq!(
        fg,
        vec![
            Some(BRACKET_COLORS[0]),
            Some(BRACKET_COLORS[1]),
            Some(BRACKET_COLORS[1]),
            Some(BRACKET_COLORS[1]),
            Some(BRACKET_COLORS[1]),
            Some(BRACKET_COLORS[1]),
            Some(BRACKET_COLORS[1]),
            Some(BRACKET_COLORS[0]),
        ]
    );
}

#[test]
fn brackets_unmatched_closer_is_red() {
    let got = bracket_styles("a)b", None, Index2::new(5, 0), false);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].1.fg, Some(UNMATCHED_BRACKET));
}

#[test]
fn brackets_skip_strings_and_comments() {
    // `(` inside the string and after `//` are not brackets.
    let got = bracket_styles(
        "let s = \"(a)\"; // (b)\nx(1)\n",
        Some("rs"),
        Index2::new(9, 0),
        false,
    );
    let rows: Vec<usize> = {
        let mut o = opts();
        o.trailing_whitespace = false;
        let st = state("let s = \"(a)\"; // (b)\nx(1)\n");
        decor(&st, &o, Some("rs"), false)
            .into_iter()
            .map(|h| h.start.row)
            .collect()
    };
    assert_eq!(got.len(), 2, "only the brackets on line 1 are real");
    assert!(rows.iter().all(|r| *r == 1));
}

#[test]
fn brackets_attribute_is_not_a_comment_in_rust() {
    let got = bracket_styles("#[derive(Debug)]\n", Some("rs"), Index2::new(9, 0), false);
    let cols: Vec<usize> = got.iter().map(|(c, _)| *c).collect();
    assert_eq!(cols, vec![1, 8, 14, 15]);
}

#[test]
fn brackets_hash_comment_in_python() {
    let got = bracket_styles("x = 1 # (a)\n", Some("py"), Index2::new(9, 0), false);
    assert!(got.is_empty());
}

#[test]
fn brackets_cursor_pair_is_bold_underlined() {
    let got = bracket_styles("foo(bar)\n", None, Index2::new(0, 3), true);
    let bold: Vec<usize> = got
        .iter()
        .filter(|(_, s)| {
            s.add_modifier
                .contains(Modifier::BOLD | Modifier::UNDERLINED)
        })
        .map(|(c, _)| *c)
        .collect();
    assert_eq!(bold, vec![3, 7]);
}

#[test]
fn brackets_cursor_pair_only_when_focused() {
    let got = bracket_styles("foo(bar)\n", None, Index2::new(0, 3), false);
    assert!(got.iter().all(|(_, s)| s.add_modifier.is_empty()));
}

#[test]
fn bracket_prefix_table_gives_the_right_depth_deep_in_a_file() {
    let mut text = String::from("fn a() {\n");
    for i in 0..500 {
        text.push_str(&format!("    let x{i} = 1;\n"));
    }
    text.push_str("    if b {\n        c();\n    }\n}\n");
    let lines = Lines::from(text.as_str());
    let mut cache = BracketCache::new();
    cache.ensure(&lines, Some("rs"));
    // Inside the fn body, one level deep.
    assert_eq!(cache.state_before(300).depth, 1);
    // Inside the `if` body, two levels deep.
    assert_eq!(cache.state_before(503).depth, 2);
}

#[test]
fn bracket_cache_does_not_rebuild_while_clean() {
    let lines = Lines::from("fn a() {}\n");
    let mut cache = BracketCache::new();
    cache.ensure(&lines, Some("rs"));
    assert_eq!(cache.rebuilds(), 1);
    cache.ensure(&lines, Some("rs"));
    cache.ensure(&lines, Some("rs"));
    assert_eq!(cache.rebuilds(), 1);
    cache.mark_dirty();
    cache.ensure(&lines, Some("rs"));
    assert_eq!(cache.rebuilds(), 2);
}

// -------------------------------------------------------------------
// Brackets — state carried across lines
// -------------------------------------------------------------------

/// Every bracket decoration as `(row, col, fg)`, unfocused so the
/// cursor-pair modifier stays out of the way.
fn bracket_hits(text: &str, ext: Option<&str>) -> Vec<(usize, usize, Option<Color>)> {
    let mut o = opts();
    o.trailing_whitespace = false;
    let st = state(text);
    decor(&st, &o, ext, false)
        .into_iter()
        .map(|h| (h.start.row, h.start.col, h.style.fg))
        .collect()
}

#[test]
fn brackets_skip_a_python_docstring_spanning_lines() {
    // Row 1's `(` lives inside a `"""` docstring. Counting it would
    // shift every colour below it and paint row 3's `)` red.
    let got = bracket_hits("\"\"\"see\nfoo(bar)\n\"\"\"\ndef f(): pass\n", Some("py"));
    assert_eq!(
        got,
        vec![
            (3, 5, Some(BRACKET_COLORS[0])),
            (3, 6, Some(BRACKET_COLORS[0])),
        ]
    );
}

#[test]
fn brackets_skip_a_rust_block_comment_spanning_lines() {
    let got = bracket_hits("/* (\n*/\nfn a() {}\n", Some("rs"));
    assert_eq!(
        got,
        vec![
            (2, 4, Some(BRACKET_COLORS[0])),
            (2, 5, Some(BRACKET_COLORS[0])),
            (2, 7, Some(BRACKET_COLORS[0])),
            (2, 8, Some(BRACKET_COLORS[0])),
        ]
    );
}

#[test]
fn brackets_skip_single_quoted_strings_where_the_language_has_them() {
    // Python: `'('` is a string, `(1)` is code at depth 0.
    let got = bracket_hits("x = '(' ; y = (1)\n", Some("py"));
    assert_eq!(
        got,
        vec![
            (0, 14, Some(BRACKET_COLORS[0])),
            (0, 16, Some(BRACKET_COLORS[0])),
        ]
    );
}

#[test]
fn python_plain_quote_ends_at_the_end_of_the_line() {
    // Half-typed `x = '(`: Python strings don't span lines, so the
    // quote closes at EOL and `(1)` below is ordinary code at depth 0.
    let got = bracket_hits("x = '(\n y = (1)\n", Some("py"));
    assert_eq!(
        got,
        vec![
            (1, 5, Some(BRACKET_COLORS[0])),
            (1, 7, Some(BRACKET_COLORS[0])),
        ]
    );
}

#[test]
fn rust_plain_quote_carries_across_lines() {
    // Rust string literals do span lines, so row 1's `)` is still
    // inside the string and only `(1)` on row 2 is code.
    let got = bracket_hits("let s = \"(\n)\";\nlet t = (1);\n", Some("rs"));
    assert_eq!(
        got,
        vec![
            (2, 8, Some(BRACKET_COLORS[0])),
            (2, 10, Some(BRACKET_COLORS[0])),
        ]
    );
}

#[test]
fn python_triple_quote_still_carries_across_lines() {
    // Only *plain* quotes end at EOL — a docstring keeps carrying.
    let got = bracket_hits("\"\"\"(\n(\n\"\"\"\nz = (2)\n", Some("py"));
    assert_eq!(
        got,
        vec![
            (3, 4, Some(BRACKET_COLORS[0])),
            (3, 6, Some(BRACKET_COLORS[0])),
        ]
    );
}

#[test]
fn rust_char_literals_are_skipped_but_lifetimes_are_not() {
    // `'('` is a char literal to step over, not a string that would
    // swallow the rest of the file.
    let got = bracket_hits("let c = '('; let d = (1);\n", Some("rs"));
    assert_eq!(
        got,
        vec![
            (0, 21, Some(BRACKET_COLORS[0])),
            (0, 23, Some(BRACKET_COLORS[0])),
        ]
    );

    // A lifetime is a lone `'` — it must not open a string, or the
    // parameter list's brackets would vanish.
    let got = bracket_hits("fn f<'a>(x: &'a str) {}\n", Some("rs"));
    let cols: Vec<usize> = got.iter().map(|(_, c, _)| *c).collect();
    assert_eq!(cols, vec![8, 19, 21, 22]);
    assert!(got.iter().all(|(_, _, fg)| *fg == Some(BRACKET_COLORS[0])));
}

#[test]
fn cursor_pair_looks_past_commented_out_closers() {
    // The `}` on rows 1..3 are all commented out; the partner is row 4.
    let text = "fn a() {\n    // }\n    /* }\n       } */\n}\n";
    let lines = Lines::from(text);
    let mut cache = BracketCache::new();
    cache.ensure(&lines, Some("rs"));
    let got = cursor_bracket_pair(&lines, Index2::new(0, 7), lang_for(Some("rs")), &cache);
    assert_eq!(got, Some((Index2::new(0, 7), Index2::new(4, 0))));
}

#[test]
fn cursor_pair_inside_a_block_comment_is_not_a_pair() {
    // Seeded from the cache, row 1's `(` is known to be inside the
    // comment, so it pairs with nothing.
    let text = "/*\n(\n*/\n";
    let lines = Lines::from(text);
    let mut cache = BracketCache::new();
    cache.ensure(&lines, Some("rs"));
    assert_eq!(
        cursor_bracket_pair(&lines, Index2::new(1, 0), lang_for(Some("rs")), &cache),
        None
    );
}

#[test]
fn lang_for_maps_the_extension_families() {
    let rs = lang_for(Some("rs"));
    assert_eq!(rs.line_comment, Some("//"));
    assert_eq!(rs.block_comment, Some(("/*", "*/")));
    assert!(!rs.single_quote_strings);
    assert!(!rs.triple_quotes);

    let py = lang_for(Some("py"));
    assert_eq!(py.line_comment, Some("#"));
    assert!(py.single_quote_strings && py.triple_quotes);

    let lua = lang_for(Some("lua"));
    assert_eq!(lua.block_comment, Some(("--[[", "]]")));
    assert_eq!(lua.line_comment, Some("--"));

    // A plain `"…"` / `'…'` carries to the next line only where the
    // language really allows it.
    for ext in ["rs", "rb", "sh", "sql", "hs"] {
        assert!(
            lang_for(Some(ext)).multiline_plain_strings,
            "{ext} plain strings span lines"
        );
    }
    for ext in [
        "py", "js", "ts", "go", "java", "kt", "swift", "c", "cpp", "h", "css", "lua", "toml",
        "yaml",
    ] {
        assert!(
            !lang_for(Some(ext)).multiline_plain_strings,
            "{ext} ends a plain quote at EOL"
        );
    }
    const { assert!(Lang::NONE.multiline_plain_strings) };

    // Unknown extensions skip nothing.
    assert_eq!(lang_for(Some("zzz")), Lang::NONE);
    assert_eq!(lang_for(None), Lang::NONE);
}

#[test]
fn lua_block_comment_wins_over_its_line_comment_leader() {
    // `--[[` starts with `--`, so the block check has to come first.
    let got = bracket_hits("--[[ (\n) ]]\nf()\n", Some("lua"));
    assert_eq!(
        got,
        vec![
            (2, 1, Some(BRACKET_COLORS[0])),
            (2, 2, Some(BRACKET_COLORS[0])),
        ]
    );
}

// -------------------------------------------------------------------
// Existing-highlight pre-filter
// -------------------------------------------------------------------

#[test]
fn overlapping_drops_highlights_outside_the_window() {
    let at = |row: usize| {
        Highlight::new(
            Index2::new(row, 0),
            Index2::new(row, 3),
            Style::default().fg(Color::LightRed),
        )
    };
    let hs = vec![at(0), at(10), at(50), at(100), at(400)];
    let got = overlapping(&hs, &(50..101));
    let rows: Vec<usize> = got.iter().map(|h| h.start.row).collect();
    assert_eq!(rows, vec![50, 100]);
    // Nothing is dropped when the window covers everything.
    assert_eq!(overlapping(&hs, &(0..1000)).len(), 5);
}

#[test]
fn a_far_away_diagnostic_does_not_suppress_a_decoration() {
    let mut o = opts();
    o.bracket_pairs = false;
    let st = state("a  \n");
    let far = Highlight::new(
        Index2::new(900, 0),
        Index2::new(900, 2),
        Style::default().fg(Color::LightRed),
    );
    let mut cache = BracketCache::new();
    let hl = decoration_highlights(&st, &o, true, 0..1, None, &mut cache, &[far]);
    assert_eq!(hl.len(), 1, "the trailing run is still flagged");
}

// -------------------------------------------------------------------
// Config-facing parsing
// -------------------------------------------------------------------

#[test]
fn whitespace_mode_parses() {
    assert_eq!(WhitespaceMode::parse("all"), Some(WhitespaceMode::All));
    assert_eq!(
        WhitespaceMode::parse("Boundary"),
        Some(WhitespaceMode::Boundary)
    );
    assert_eq!(WhitespaceMode::parse("bogus"), None);
    assert_eq!(
        WhitespaceMode::parse_or_default("bogus"),
        WhitespaceMode::Boundary
    );
}

#[test]
fn indent_width_parses() {
    assert_eq!(IndentWidth::parse("auto"), Some(IndentWidth::Auto));
    assert_eq!(IndentWidth::parse("4"), Some(IndentWidth::Fixed(4)));
    assert_eq!(IndentWidth::parse("0"), None);
    assert_eq!(IndentWidth::parse("wat"), None);
}

#[test]
fn default_render_opts_draw_nothing() {
    let o = RenderOpts::default();
    assert!(!o.glyph_pass_needed());
    assert!(!o.highlight_pass_needed());
    assert_eq!(o.tab_width, 2);
    assert!(o.wrap);
}

// -------------------------------------------------------------------
// Cost
// -------------------------------------------------------------------

/// Not an assertion — prints the microseconds one post-pass costs over a
/// 200x60 pane. Run with `--nocapture` (and `--release` for a real
/// number).
#[test]
fn bench_paint_glyphs() {
    let mut text = String::new();
    for i in 0..4000 {
        text.push_str(&format!("        let x{i} = foo(bar[i], {{ baz }});  \n"));
    }
    let area = Rect::new(0, 0, 200, 60);
    let mut o = opts();
    o.rulers = vec![100];
    let mut st = state(&text);
    st.cursor = Index2::new(10, 0);
    let mut buf = render_edtui(&mut st, area, o.wrap, o.tab_width);
    let map = ScreenMap::build(&st.lines, st.viewport_offset(), area, o.wrap, o.tab_width);

    let n = 200;
    let t0 = std::time::Instant::now();
    for _ in 0..n {
        paint_glyphs(&mut buf, area, &map, &st, &o, true, 4);
    }
    let per = t0.elapsed().as_secs_f64() * 1e6 / f64::from(n);
    println!("bench_paint_glyphs: {per:.1} us per 200x60 post-pass");
}

/// The whitespace glyphs are ASCII by default: `·` and `→` are
/// ambiguous-width, so a terminal that gives them two cells pushes the
/// pane's right border out on every indented row of a loaded file.
/// `[editor] unicode_whitespace_glyphs` opts back in.
#[test]
fn whitespace_glyphs_are_ascii_unless_opted_in() {
    let mut o = opts();
    o.indent_guides = false;
    o.tab_width = 4;
    let area = Rect::new(0, 0, 8, 2);

    let (buf, _) = paint("  a\n", Index2::new(1, 0), area, &o, false, 2);
    let row = row_symbols(&buf, area, 0);
    assert!(row.is_ascii(), "default row must be ASCII: {row:?}");

    o.unicode_glyphs = true;
    let (buf, _) = paint("  a\n", Index2::new(1, 0), area, &o, false, 2);
    assert_eq!(row_symbols(&buf, area, 0), "\u{b7}\u{b7}a     ");
    let (buf, _) = paint("\tx\n", Index2::new(1, 0), area, &o, false, 4);
    assert_eq!(row_symbols(&buf, area, 0), "\u{2192}   x   ");
}

#[test]
fn bracket_state_packs_losslessly() {
    let quotes = [
        None,
        Some(Quote::Double),
        Some(Quote::Single),
        Some(Quote::TripleDouble),
        Some(Quote::TripleSingle),
    ];
    for depth in [0, 1, 7, 1000, DEPTH_MAX] {
        for q in quotes {
            for c in [false, true] {
                let st = ScanState {
                    depth,
                    in_string: q,
                    in_block_comment: c,
                };
                assert_eq!(unpack_state(pack_state(st)), st);
            }
        }
    }
}

/// An edit mid-file rescans from the first changed row, lazily, and
/// ends up with exactly the table a full rebuild gives.
#[test]
fn bracket_table_resumes_from_the_first_changed_row() {
    let mut text = String::from("fn a() {\n");
    for i in 0..1000 {
        text.push_str(&format!("    let x{i} = (1 + [2]);\n"));
    }
    text.push_str("}\n");
    let lines = Lines::from(text.as_str());
    let mut cache = BracketCache::new();
    cache.ensure(&lines, Some("rs"));
    assert_eq!(cache.rebuilds(), 1);

    // Open a block comment at row 500: everything below changes state.
    let mut edited: Vec<String> = text.lines().map(str::to_string).collect();
    edited[500] = "    /* open {".into();
    let edited = Lines::from(edited.join("\n").as_str());
    cache.mark_dirty_from(500);
    cache.ensure_upto(&edited, Some("rs"), 600);
    assert_eq!(cache.rows(), 600, "only as far as asked");
    assert_eq!(cache.rebuilds(), 1, "not a rescan from the top");
    cache.ensure(&edited, Some("rs"));

    let mut fresh = BracketCache::new();
    fresh.ensure(&edited, Some("rs"));
    for row in 0..=edited.len() {
        assert_eq!(
            cache.state_before(row),
            fresh.state_before(row),
            "row {row}"
        );
    }
    assert!(cache.state_before(700).in_block_comment);
}

/// `BracketCache::edit_rows` under random edits (two composed between
/// scans too) leaves exactly the table a rescan from row 0 builds, in a
/// Rust and a Python file (block comments, strings, triple quotes).
#[test]
fn bracket_edit_rows_matches_a_rescan_under_random_edits() {
    use crate::rowedit::tests::{Rng, random_edit, rows_of};
    use crate::rowedit::{RowEdit, row_diff};
    let docs = [
        (
            "rs",
            "fn a() {\n    let s = \"(x\"; // [c\n    /* { b */ v[0]\n}\n".repeat(25),
        ),
        (
            "py",
            "def a(x):\n    \"\"\"(doc\n    more\"\"\"\n    return {'x': [1]}\n\n".repeat(25),
        ),
    ];
    let mut rng = Rng(0xdead_beef_cafe_f00d);
    for (ext, text) in docs {
        for _ in 0..15 {
            let mut rows = rows_of(&text);
            let mut cache = BracketCache::new();
            cache.ensure(&Lines::new(rows.clone()), Some(ext));
            let mut pending: Option<RowEdit> = None;
            for step in 0..60 {
                let before = rows.clone();
                random_edit(&mut rows, &mut rng);
                let lines = Lines::new(rows.clone());
                if let Some(e) = row_diff(&before, &lines) {
                    pending = Some(pending.map_or(e, |p| p.then(e)));
                }
                if step % 3 == 2 {
                    continue;
                }
                if let Some(e) = pending.take() {
                    cache.edit_rows(&lines, Some(ext), e);
                }
                let upto = rng.below(lines.len() + 1);
                cache.ensure_upto(&lines, Some(ext), upto);
                let mut fresh = BracketCache::new();
                fresh.ensure(&lines, Some(ext));
                let n = cache.rows().min(lines.len());
                assert!(cache.rows() >= upto.min(lines.len()));
                assert_eq!(
                    cache.state_after[..n],
                    fresh.state_after[..n],
                    "{ext} step {step}"
                );
            }
        }
    }
}
