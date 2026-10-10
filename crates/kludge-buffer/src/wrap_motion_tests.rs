//! Display-row `j` / `k` in a soft-wrapped buffer (`crate::wrapmotion`):
//! each test renders first, so the buffer knows its geometry.

use super::*;
use crate::registers::Registers;
use ratatui::{Terminal, backend::TestBackend};

const LONG: usize = 100;

fn letters(n: usize, from: u8) -> String {
    (0..n)
        .map(|i| (b'a' + ((from as usize + i) % 26) as u8) as char)
        .collect()
}

fn text_with(next: &str) -> String {
    format!("one\ntwo\n{}\n{next}\nend", letters(LONG, 0))
}

/// A host-persisted buffer (the Notes / Git body shape) over `text`,
/// the cursor on `(row, col)`, rendered once at `w` x 20.
fn buffer(text: &str, at: (usize, usize), w: u16, opts: &RenderOpts) -> Buffer {
    let mut b = Buffer::scratch_host_persisted("[t]".into(), text.to_string());
    b.set_registers(Registers::in_memory());
    b.editor.cursor = Index2::new(at.0, at.1);
    draw(&mut b, w, opts);
    b
}

fn draw(b: &mut Buffer, w: u16, opts: &RenderOpts) {
    let mut term = Terminal::new(TestBackend::new(w, 20)).unwrap();
    term.draw(|f| {
        let area = f.area();
        b.render_with_opts(f, area, true, opts);
    })
    .unwrap();
}

fn press(b: &mut Buffer, code: KeyCode) {
    b.handle_event(&Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
}

fn feed(b: &mut Buffer, keys: &str) {
    for c in keys.chars() {
        press(b, KeyCode::Char(c));
    }
}

fn pos(b: &Buffer) -> (usize, usize) {
    (b.editor.cursor.row, b.editor.cursor.col)
}

#[test]
fn j_moves_by_display_row_in_a_wrapped_line() {
    // 40 wide: 38 text cells inside the border.
    let opts = RenderOpts::default();
    let mut b = buffer(&text_with(&letters(60, 3)), (2, 5), 40, &opts);
    let x0 = b.editor.cursor_screen_position().map(|p| p.x);
    feed(&mut b, "j");
    assert_eq!(pos(&b), (2, 43));
    // edtui draws it in the same screen column, one row down.
    draw(&mut b, 40, &opts);
    assert_eq!(b.editor.cursor_screen_position().map(|p| p.x), x0);
    feed(&mut b, "j");
    assert_eq!(pos(&b), (2, 81));
    feed(&mut b, "j");
    assert_eq!(pos(&b), (3, 5));
    feed(&mut b, "k");
    assert_eq!(pos(&b), (2, 81));
    feed(&mut b, "kk");
    assert_eq!(pos(&b), (2, 5));
    feed(&mut b, "k");
    assert_eq!(pos(&b), (1, 2), "a short line clamps");

    // A short next line clamps, and the column comes back after it.
    let mut b = buffer(&text_with("abc"), (2, 5), 40, &opts);
    feed(&mut b, "jjj");
    assert_eq!(pos(&b), (3, 2));
    feed(&mut b, "k");
    assert_eq!(pos(&b), (2, 81), "the sticky column survives the short row");
    // Any other motion drops it.
    feed(&mut b, "jhk");
    assert_eq!(pos(&b), (2, 77));
}

#[test]
fn three_j_counts_display_rows() {
    let opts = RenderOpts::default();
    let mut b = buffer(&text_with(&letters(60, 3)), (2, 5), 40, &opts);
    feed(&mut b, "3j");
    assert_eq!(pos(&b), (3, 5));
    feed(&mut b, "2k");
    assert_eq!(pos(&b), (2, 43));
    // More rows than are left: stops on the last one.
    feed(&mut b, "99j");
    assert_eq!(pos(&b), (4, 2));
}

#[test]
fn down_and_up_in_insert_mode_step_rows() {
    let opts = RenderOpts::default();
    let mut b = buffer(&text_with(&letters(60, 3)), (2, 5), 40, &opts);
    feed(&mut b, "i");
    press(&mut b, KeyCode::Down);
    assert_eq!(pos(&b), (2, 43));
    press(&mut b, KeyCode::Up);
    assert_eq!(pos(&b), (2, 5));
    press(&mut b, KeyCode::Esc);
    // `A`: insert sits on `len`, after the last row's last char.
    feed(&mut b, "A");
    assert_eq!(pos(&b), (2, LONG));
    press(&mut b, KeyCode::Up);
    assert_eq!(pos(&b), (2, 38 + (LONG - 76)));
    press(&mut b, KeyCode::Down);
    assert_eq!(pos(&b), (2, LONG), "insert mode may sit on len");
    press(&mut b, KeyCode::Down);
    assert_eq!(pos(&b), (3, LONG - 76));
    // Typing lands where the cursor is: mid-line.
    feed(&mut b, "X");
    assert_eq!(
        b.text().lines().nth(3).unwrap().chars().nth(LONG - 76),
        Some('X')
    );
}

#[test]
fn dj_stays_logical_when_wrapped() {
    let opts = RenderOpts::default();
    let mut b = buffer(&text_with(&letters(60, 3)), (2, 5), 40, &opts);
    feed(&mut b, "dj");
    assert_eq!(b.text(), "one\ntwo\nend");
}

#[test]
fn gj_and_gk_are_display_motions_and_plain_j_k_without_wrap() {
    let text = text_with(&letters(60, 3));
    let wrapped = RenderOpts::default();
    let mut b = buffer(&text, (2, 5), 40, &wrapped);
    feed(&mut b, "gj");
    assert_eq!(pos(&b), (2, 43));
    feed(&mut b, "gk");
    assert_eq!(pos(&b), (2, 5));
    feed(&mut b, "2gj");
    assert_eq!(pos(&b), (2, 81));

    let nowrap = RenderOpts {
        wrap: false,
        ..RenderOpts::default()
    };
    let mut b = buffer(&text, (2, 5), 40, &nowrap);
    feed(&mut b, "j");
    assert_eq!(pos(&b), (3, 5));
    feed(&mut b, "gk");
    assert_eq!(pos(&b), (2, 5));
    feed(&mut b, "gj");
    assert_eq!(pos(&b), (3, 5));
}

#[test]
fn before_the_first_render_j_is_logical() {
    let mut b = Buffer::scratch_host_persisted("[t]".into(), text_with(&letters(60, 3)));
    b.editor.cursor = Index2::new(2, 5);
    feed(&mut b, "j");
    assert_eq!(pos(&b), (3, 5));
}

#[test]
fn v_j_y_over_a_wrapped_line_yanks_the_display_rows() {
    let opts = RenderOpts::default();
    let mut b = buffer(&text_with(&letters(60, 3)), (2, 5), 40, &opts);
    feed(&mut b, "vj");
    assert_eq!(pos(&b), (2, 43));
    feed(&mut b, "y");
    let line = letters(LONG, 0);
    assert_eq!(b.registers().get(None), line[5..=43]);
}

#[test]
fn a_read_only_viewer_gets_the_same_j() {
    let mut b = Buffer::readonly("[ro]".into(), &text_with(&letters(60, 3)), None);
    b.editor.cursor = Index2::new(2, 5);
    draw(&mut b, 40, &RenderOpts::default());
    feed(&mut b, "j");
    assert_eq!(pos(&b), (2, 43));
    feed(&mut b, "k");
    assert_eq!(pos(&b), (2, 5));
}

#[test]
fn break_indent_rows_keep_the_screen_column() {
    // Indented by 4: continuation rows are 34 cells, drawn from x = 4.
    let line = format!("    {}", letters(80, 0));
    let text = format!("{line}\nend");
    let opts = RenderOpts {
        break_indent: true,
        ..RenderOpts::default()
    };
    let mut b = buffer(&text, (0, 10), 40, &opts);
    let x0 = b.editor.cursor_screen_position().map(|p| p.x);
    feed(&mut b, "j");
    // First row holds cols 0..38; x = 10 on the shifted row is 4 + 6.
    assert_eq!(pos(&b), (0, 38 + 6));
    draw(&mut b, 40, &opts);
    assert_eq!(b.editor.cursor_screen_position().map(|p| p.x), x0);
    feed(&mut b, "k");
    assert_eq!(pos(&b), (0, 10));
}
