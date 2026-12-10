// Cursor and wrap behaviour pinned to xterm's, and the prompt shapes a
// powerlevel10k zsh draws, replayed as synthesised byte streams.
//
// xterm keeps a "wrap pending" flag after a character lands in the last
// column (the cursor stays on that column; the next printable character
// wraps first). What it does with the flag, as these tests state it
// (xterm's charproc.c / cursor.c; also what VT100-family terminals do):
// - SGR, mode set/reset, reports (DSR, DA, DECRQM) and DECSC keep it;
//   DECRC brings back the one DECSC saved.
// - Every cursor move ends it (CUP, CUU/CUD/CUF/CUB, CHA, VPA, CR, LF,
//   IND, RI, NEL) and so do the edits at the cursor (EL, ECH, ED, ICH,
//   DCH), which act on the last column.
// - BS and CUB count from the last column: BS lands on cols-2, CUB n on
//   cols-1-n (reverse-wrap off, xterm's default).
// - DSR reports the last column, never one past it.
// - RIS resets the scroll region.
//
// The p10k streams are not captured from zsh: they are the shapes such a
// prompt is made of (left and right prompt, a ruler reaching the last
// column, a transient-prompt redraw, a per-key redraw with highlighting
// and an autosuggestion moved back over with CUB), each followed by the
// cursor and the prompt-character cell xterm would show.

use super::*;

fn text(t: &Term, r: u16) -> String {
    let (_, cols) = t.size();
    (0..cols)
        .filter_map(|c| t.cell(r, c))
        .filter(|c| !c.is_wide_continuation())
        .map(|c| {
            if c.ch.is_empty() {
                " ".to_string()
            } else {
                c.ch.clone()
            }
        })
        .collect::<String>()
        .trim_end()
        .to_string()
}

/// A 3x5 terminal with "abcde" printed: the cursor waits on the last
/// column for the wrap.
fn at_pending_wrap() -> Term {
    let mut t = Term::new(3, 5);
    t.feed(b"abcde");
    assert!(t.pending_wrap());
    assert_eq!(t.cursor(), (0, 4), "drawn on the last column");
    t
}

#[test]
fn sgr_keeps_the_pending_wrap() {
    let mut t = at_pending_wrap();
    t.feed(b"\x1b[31m");
    assert!(t.pending_wrap(), "SGR does not move the cursor");
    t.feed(b"f");
    assert_eq!(text(&t, 0), "abcde", "the last column is not overwritten");
    assert_eq!(text(&t, 1), "f", "the character wrapped");
    assert_eq!(t.cursor(), (1, 1));
}

#[test]
fn modes_and_reports_keep_the_pending_wrap() {
    let mut t = at_pending_wrap();
    t.feed(b"\x1b[?2004h\x1b[?25l\x1b[?25h\x1b[0m\x1b[c\x1b[?1$p\x1b[>1u\x1b[<u");
    assert!(t.pending_wrap());
    // DSR answers with the last column.
    t.feed(b"\x1b[6n");
    let replies = String::from_utf8(t.take_responses()).unwrap();
    assert!(replies.ends_with("\x1b[1;5R"), "{replies:?}");
    assert!(t.pending_wrap());
    t.feed(b"f");
    assert_eq!(text(&t, 1), "f");
}

#[test]
fn decsc_and_decrc_carry_the_pending_wrap() {
    let mut t = at_pending_wrap();
    t.feed(b"\x1b7\r\x1b8");
    assert!(t.pending_wrap(), "DECRC brings back the saved wrap flag");
    t.feed(b"f");
    assert_eq!(text(&t, 0), "abcde");
    assert_eq!(text(&t, 1), "f");
}

#[test]
fn backspace_from_the_pending_wrap_lands_on_cols_minus_two() {
    let mut t = at_pending_wrap();
    t.feed(b"\x08");
    assert_eq!(t.cursor(), (0, 3));
    assert!(!t.pending_wrap());
    t.feed(b"X");
    assert_eq!(text(&t, 0), "abcXe");
}

#[test]
fn cub_from_the_pending_wrap_counts_from_the_last_column() {
    let mut t = at_pending_wrap();
    t.feed(b"\x1b[2D");
    assert_eq!(t.cursor(), (0, 2), "cols-1-n");
    t.feed(b"X");
    assert_eq!(text(&t, 0), "abXde");
    let mut t = at_pending_wrap();
    t.feed(b"\x1b[D");
    assert_eq!(t.cursor(), (0, 3), "CUB with no count is CUB 1");
}

#[test]
fn cuf_and_cha_from_the_pending_wrap_end_it() {
    let mut t = at_pending_wrap();
    t.feed(b"\x1b[C");
    assert_eq!(t.cursor(), (0, 4));
    assert!(!t.pending_wrap());
    t.feed(b"Z");
    assert_eq!(text(&t, 0), "abcdZ", "overwrites the last column, no wrap");
    let mut t = at_pending_wrap();
    t.feed(b"\x1b[5G");
    assert!(!t.pending_wrap());
    assert_eq!(t.cursor(), (0, 4));
}

#[test]
fn el_at_the_pending_wrap_erases_the_last_column() {
    let mut t = at_pending_wrap();
    t.feed(b"\x1b[K");
    assert_eq!(text(&t, 0), "abcd");
    assert!(!t.pending_wrap(), "an edit ends the wrap");
    assert_eq!(t.cursor(), (0, 4));
    t.feed(b"f");
    assert_eq!(text(&t, 0), "abcdf", "printed in place, no wrap");
    assert_eq!(text(&t, 1), "");
}

#[test]
fn ech_at_the_pending_wrap_erases_the_last_column() {
    let mut t = at_pending_wrap();
    t.feed(b"\x1b[X");
    assert_eq!(text(&t, 0), "abcd");
    assert!(!t.pending_wrap());
    let mut t = at_pending_wrap();
    t.feed(b"\x1b[3X");
    assert_eq!(text(&t, 0), "abcd", "clipped at the margin");
}

#[test]
fn ed_ich_dch_at_the_pending_wrap_act_on_the_last_column() {
    let mut t = at_pending_wrap();
    t.feed(b"\x1b[J");
    assert_eq!(text(&t, 0), "abcd");
    let mut t = at_pending_wrap();
    t.feed(b"\x1b[P");
    assert_eq!(text(&t, 0), "abcd");
    let mut t = at_pending_wrap();
    t.feed(b"\x1b[@");
    assert_eq!(text(&t, 0), "abcd", "the inserted blank pushes e off");
}

#[test]
fn line_feed_from_the_pending_wrap_keeps_the_last_column() {
    let mut t = at_pending_wrap();
    t.feed(b"\n");
    assert_eq!(t.cursor(), (1, 4));
    assert!(!t.pending_wrap());
    t.feed(b"f");
    assert_eq!(text(&t, 1), "    f", "on the new row's last column");
    assert_eq!(text(&t, 2), "", "not a further row down");
}

#[test]
fn cursor_up_from_the_pending_wrap_ends_it() {
    let mut t = Term::new(3, 5);
    t.feed(b"\r\nabcde\x1b[A");
    assert_eq!(t.cursor(), (0, 4));
    assert!(!t.pending_wrap());
    t.feed(b"Z");
    assert_eq!(text(&t, 0), "    Z");
}

#[test]
fn ris_resets_the_scroll_region() {
    let mut t = Term::new(5, 10);
    t.feed(b"\x1b[2;4r");
    assert_eq!((t.state.scroll_top, t.state.scroll_bottom), (1, 3));
    t.feed(b"\x1bc");
    assert_eq!((t.state.scroll_top, t.state.scroll_bottom), (0, 4));
    // And a line feed on the bottom row scrolls the whole screen.
    t.feed(b"top\x1b[5;1Hbottom\n");
    assert_eq!(text(&t, 0), "");
    assert_eq!(t.scrollback_len(), 1);
}

/// A replica rebuilt from `dump_state` must land exactly where the
/// daemon's term is, or the next bytes go somewhere else in the window.
#[test]
fn dump_carries_the_pending_wrap() {
    let mut a = at_pending_wrap();
    a.feed(b"\x1b[32m");
    let mut b = Term::new(3, 5);
    b.feed(&a.dump_state());
    assert!(b.pending_wrap());
    assert_eq!(b.cursor(), a.cursor());
    a.feed(b"f");
    b.feed(b"f");
    assert_eq!(text(&b, 0), "abcde");
    assert_eq!(text(&b, 1), "f");
    assert_eq!(b.cell(1, 0).unwrap().fg(), Color::Named(NamedColor::Green));
}

#[test]
fn dump_carries_a_pending_wrap_after_a_wide_glyph() {
    let mut a = Term::new(2, 5);
    a.feed("abc界".as_bytes());
    assert!(a.pending_wrap());
    let mut b = Term::new(2, 5);
    b.feed(&a.dump_state());
    assert!(b.pending_wrap());
    assert_eq!(text(&b, 0), "abc界");
    b.feed(b"d");
    assert_eq!(text(&b, 1), "d");
}

#[test]
fn dump_carries_the_saved_cursor() {
    let mut a = Term::new(4, 10);
    a.feed(b"hello\x1b[1;31m\x1b7\x1b[0m\x1b[3;1Hthere");
    let mut b = Term::new(4, 10);
    b.feed(&a.dump_state());
    assert_eq!(b.cursor(), (2, 5));
    a.feed(b"\x1b8X");
    b.feed(b"\x1b8X");
    assert_eq!(text(&b, 0), "helloX");
    assert_eq!(b.cell(0, 5).unwrap().fg(), a.cell(0, 5).unwrap().fg());
    assert!(b.cell(0, 5).unwrap().bold());
}

#[test]
fn dump_carries_both_kitty_stacks_whole() {
    let mut a = Term::new(4, 10);
    a.feed(b"\x1b[>1u\x1b[>0u\x1b[>1u");
    a.feed(b"\x1b[?1049h\x1b[>1u\x1b[>1u");
    let mut b = Term::new(4, 10);
    b.feed(&a.dump_state());
    assert_eq!(b.state.kitty_kbd_main, a.state.kitty_kbd_main);
    assert_eq!(b.state.kitty_kbd_alt, a.state.kitty_kbd_alt);
    // A pop on each side leaves both at the same flags.
    for t in [&mut a, &mut b] {
        t.feed(b"\x1b[<u\x1b[?1049l\x1b[<u");
    }
    assert_eq!(b.kitty_keyboard_flags(), 0, "main stack is now [1, 0]");
    assert_eq!(a.kitty_keyboard_flags(), b.kitty_keyboard_flags());
    assert_eq!(b.state.kitty_kbd_main, vec![1, 0]);
}

#[test]
fn dump_carries_an_alt_screen_stack_left_behind() {
    let mut a = Term::new(4, 10);
    a.feed(b"main\x1b[?1049h\x1b[>1u\x1b[?1049l");
    let mut b = Term::new(4, 10);
    b.feed(&a.dump_state());
    assert_eq!(b.state.kitty_kbd_alt, vec![1]);
    assert!(b.state.kitty_kbd_main.is_empty());
    assert_eq!(text(&b, 0), "main");
    assert_eq!(b.cursor(), a.cursor());
}

#[test]
fn dump_carries_a_held_synchronized_update() {
    let mut a = Term::new(3, 10);
    a.feed(b"before\x1b[?2026hheld");
    let mut b = Term::new(3, 10);
    b.feed(&a.dump_state());
    assert!(b.synchronized(), "the replica holds too");
    assert_eq!(text(&b, 0), "before");
    a.feed(b"\x1b[?2026l");
    b.feed(b"\x1b[?2026l");
    assert_eq!(text(&b, 0), "beforeheld");
    assert_eq!(text(&a, 0), text(&b, 0));
}

#[test]
fn dump_state_stays_a_fixed_point_with_the_new_state() {
    let mut a = Term::new(4, 10);
    a.feed(b"x\x1b7\x1b[>1u\x1b[2;3Habcdefghij\x1b[1m");
    let d1 = a.dump_state();
    let mut b = Term::new(4, 10);
    b.feed(&d1);
    assert_eq!(b.dump_state(), d1);
}

#[test]
fn inspect_reads_without_changing_anything() {
    let mut t = Term::new(4, 20);
    t.feed(b"\x1b]133;A\x07\x1b[34m~\x1b[0m \x1b[32m\xe2\x9d\xaf\x1b[0m \x1b]133;B\x07ls");
    t.feed(b"\x1b[?2004h\x1b[?1004h\x1b[>1u\x1b[?2026hheld");
    let before = t.dump_state();
    let rev = t.revision();
    let lines = t.inspect();
    assert_eq!(t.dump_state(), before);
    assert_eq!(t.revision(), rev);
    let get = |k: &str| {
        lines
            .iter()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.clone())
            .unwrap_or_else(|| panic!("no {k} in {lines:?}"))
    };
    assert_eq!(get("cursor (1-based)"), "row 1, col 7");
    assert_eq!(get("bracketed paste (2004)"), "on");
    assert_eq!(get("focus reporting (1004)"), "on");
    assert_eq!(
        get("kitty keyboard stack, main screen"),
        "[1] (bottom to top)"
    );
    assert_eq!(get("synchronized update (2026)"), "holding 4 bytes");
    assert_eq!(get("prompt start (OSC 133 A)"), "row 1");
    assert_eq!(
        get("row 1 (cursor) cells"),
        "1:'~'/1 2:' '/1 3:U+276F/1 4:' '/1 5:'l'/1 6:'s'/1 7-20: blank"
    );
    assert!(lines.iter().any(|(k, _)| k.starts_with('~')));
}

#[test]
fn inspect_marks_a_width_the_base_character_does_not_have() {
    let mut t = Term::new(2, 10);
    t.feed("\u{2764}\u{FE0F}x".as_bytes());
    let lines = t.inspect();
    let row = &lines
        .iter()
        .find(|(k, _)| k == "row 1 (cursor) cells")
        .unwrap()
        .1;
    assert!(
        row.starts_with("1:U+2764+FE0F/2 (base 1) 2:cont 3:'x'/1"),
        "{row}"
    );
}

/// A p10k-style one-line prompt on a 30-column terminal: `~/src ❯ `
/// on the left, a five-column right prompt, the cursor put back after
/// the prompt character. `indent` is ZLE_RPROMPT_INDENT: with 0 the
/// right prompt's last cell is the last column.
fn p10k_prompt(indent: u16, back: &[u8]) -> Term {
    let mut t = Term::new(4, 30);
    t.feed(b"\x1b]133;A\x07\x1b[0m\x1b[34m~/src\x1b[0m \x1b[1;32m\xe2\x9d\xaf\x1b[0m ");
    assert_eq!(t.cursor(), (0, 8));
    let start = 30 - 5 - indent;
    t.feed(format!("\x1b[{}C\x1b[2m12:00\x1b[0m", start - 8).as_bytes());
    assert_eq!(t.pending_wrap(), indent == 0);
    t.feed(back);
    t
}

fn prompt_char_intact(t: &Term) {
    assert_eq!(t.cell(0, 6).unwrap().contents(), "\u{276F}", "❯ at col 7");
    assert_eq!(t.cell(0, 7).unwrap().contents(), " ", "the space after it");
}

#[test]
fn p10k_right_prompt_with_indent_1() {
    // Back to column 9 with CR + CUF, and with CUB from column 30.
    for back in [&b"\r\x1b[8C"[..], &b"\x1b[21D"[..]] {
        let mut t = p10k_prompt(1, back);
        assert_eq!(t.cursor(), (0, 8), "{back:?}");
        assert_eq!(
            text(&t, 0),
            format!("~/src \u{276F}{}12:00", " ".repeat(17))
        );
        t.feed(b"\x1b[32mr\x1b[0mm");
        prompt_char_intact(&t);
        assert_eq!(t.cursor(), (0, 10));
    }
}

#[test]
fn p10k_right_prompt_with_indent_0() {
    // The right prompt fills the last column and an SGR reset follows:
    // the wrap stays pending and the cursor sits on column 30. CR + CUF
    // ends it; CUB counts from column 30 (xterm), so CUB 21 is col 9.
    let t = p10k_prompt(0, b"");
    assert!(t.pending_wrap());
    assert_eq!(t.cursor(), (0, 29));
    assert_eq!(
        text(&t, 0),
        format!("~/src \u{276F}{}12:00", " ".repeat(18))
    );
    let mut t = p10k_prompt(0, b"\r\x1b[8C");
    assert_eq!(t.cursor(), (0, 8));
    t.feed(b"rm");
    prompt_char_intact(&t);
    let t = p10k_prompt(0, b"\x1b[21D");
    assert_eq!(t.cursor(), (0, 8));
    prompt_char_intact(&t);
    // BS from there goes to column 29, not 30.
    let t = p10k_prompt(0, b"\x08");
    assert_eq!(t.cursor(), (0, 28));
}

#[test]
fn p10k_two_line_prompt_with_a_ruler_to_the_last_column() {
    // Line one: a ruler that reaches the last column, then SGR resets.
    // Either CR LF or the wrap itself takes the second line to row 2.
    for (sep, wrapped) in [(&b"\r\n"[..], false), (&b""[..], true)] {
        let mut t = Term::new(5, 20);
        t.feed(b"\x1b]133;A\x07\x1b[38;5;240m");
        t.feed("\u{2500}".repeat(20).as_bytes());
        t.feed(b"\x1b[0m\x1b[39m\x1b[49m");
        assert!(t.pending_wrap());
        t.feed(sep);
        t.feed(b"\x1b[32m\xe2\x9d\xaf\x1b[0m ");
        assert_eq!(text(&t, 0), "\u{2500}".repeat(20), "ruler intact");
        assert_eq!(t.cell(1, 0).unwrap().contents(), "\u{276F}");
        assert_eq!(t.cursor(), (1, 2));
        assert_eq!(t.state.grid.wrapped(0), wrapped);
    }
}

#[test]
fn p10k_transient_prompt_redraw() {
    // Two-line prompt, a command typed, Enter: the transient prompt
    // goes up to the first line, erases both and prints a short one.
    let mut t = Term::new(5, 20);
    t.feed(b"\x1b]133;A\x07~/src  main\r\n\x1b[32m\xe2\x9d\xaf\x1b[0m rm -rf x");
    assert_eq!(t.cursor(), (1, 10));
    t.feed(b"\r\x1b[1A\x1b[J\x1b[32m\xe2\x9d\xaf\x1b[0m rm -rf x\r\n");
    assert_eq!(text(&t, 0), "\u{276F} rm -rf x");
    assert_eq!(text(&t, 1), "");
    assert_eq!(t.cursor(), (1, 0));
}

#[test]
fn p10k_keystroke_redraw_with_highlighting_and_autosuggestion() {
    let mut t = Term::new(3, 20);
    t.feed(b"\x1b[32m\xe2\x9d\xaf\x1b[0m ");
    // `r`: echoed red (no such command yet), the suggestion in grey,
    // then CUB back over it.
    t.feed(b"\x1b[31mr\x1b[0m\x1b[90mm -rf build\x1b[0m\x1b[11D");
    assert_eq!(t.cursor(), (0, 3));
    // `m`: zsh-syntax-highlighting repaints the word green from its
    // start, the suggestion shrinks.
    t.feed(b"\x1b[D\x1b[32mrm\x1b[0m\x1b[90m -rf build\x1b[0m\x1b[K\x1b[10D");
    assert_eq!(t.cursor(), (0, 4));
    assert_eq!(text(&t, 0), "\u{276F} rm -rf build");
    // Space, `-`, `r`, `f` typed over the suggestion.
    t.feed(b" -rf");
    assert_eq!(t.cursor(), (0, 8));
    assert_eq!(text(&t, 0), "\u{276F} rm -rf build");
    assert_eq!(t.cell(0, 0).unwrap().contents(), "\u{276F}");
}

#[test]
fn p10k_autosuggestion_to_the_last_column_then_cub() {
    // The suggestion fills the row to the last column: the wrap is
    // pending, and CUB counts from column 20.
    let mut t = Term::new(3, 20);
    t.feed(b"\x1b[32m\xe2\x9d\xaf\x1b[0m \x1b[31mr\x1b[0m");
    t.feed(b"\x1b[90m");
    t.feed("x".repeat(17).as_bytes());
    assert!(t.pending_wrap());
    t.feed(b"\x1b[0m\x1b[16D");
    assert_eq!(t.cursor(), (0, 3), "back right after the r");
    t.feed(b"m");
    assert_eq!(t.cell(0, 2).unwrap().contents(), "r");
    assert_eq!(t.cell(0, 3).unwrap().contents(), "m");
    assert_eq!(t.cell(0, 0).unwrap().contents(), "\u{276F}");
}

/// The width Ply gives the glyphs a p10k prompt uses, next to what macOS
/// `wcwidth(3)` returns for them in en_US.UTF-8 (measured 2026-12-09 on
/// macOS 27 with libc's wcwidth; zsh counts with it unless built with
/// its own tables). Every disagreement is listed here; none is fixed.
#[test]
fn p10k_glyph_widths_against_macos_wcwidth() {
    // (code points, macOS wcwidth sum, Ply's columns)
    let table: &[(&str, usize, usize)] = &[
        ("\u{276F}", 1, 1), // ❯ prompt_char
        ("\u{276E}", 1, 1), // ❮ vicmd prompt_char
        ("\u{E0B0}", 1, 1), // powerline separators
        ("\u{E0B1}", 1, 1),
        ("\u{E0B2}", 1, 1),
        ("\u{E0B3}", 1, 1),
        ("\u{E0A0}", 1, 1), // branch
        ("\u{F113}", 1, 1), // Nerd Font icons (private use)
        ("\u{F115}", 1, 1),
        ("\u{F126}", 1, 1),
        ("\u{F179}", 1, 1),
        ("\u{F07C}", 1, 1),
        ("\u{F015}", 1, 1),
        ("\u{F0001}", 1, 1), // supplementary private use (nf-md)
        ("\u{2714}", 1, 1),  // ✔ ok
        ("\u{2718}", 1, 1),  // ✘ error
        ("\u{21E1}", 1, 1),  // ⇡ ahead
        ("\u{21E3}", 1, 1),  // ⇣ behind
        ("\u{26A1}", 2, 2),  // ⚡ (emoji presentation by default)
        ("\u{231B}", 2, 2),  // ⌛
        // Followed by VS16: macOS counts the base and 0 for FE0F; Ply
        // promotes the base to two columns. These are the
        // disagreements.
        ("\u{2714}\u{FE0F}", 1, 2),
        ("\u{2718}\u{FE0F}", 1, 2),
        ("\u{2764}\u{FE0F}", 1, 2),
        ("\u{26A1}\u{FE0F}", 2, 2),
        ("\u{276F}\u{FE0F}", 1, 2),
        ("\u{E0B0}\u{FE0F}", 1, 2),
        ("\u{F113}\u{FE0F}", 1, 2),
        ("\u{21E1}\u{FE0F}", 1, 2),
    ];
    let mut disagree = Vec::new();
    for (s, mac, want_ply) in table {
        let mut t = Term::new(1, 10);
        t.feed(s.as_bytes());
        let cols = t.cursor().1 as usize;
        let cps: Vec<String> = s.chars().map(|c| format!("U+{:04X}", c as u32)).collect();
        assert_eq!(cols, *want_ply, "Ply's width for {}", cps.join(" "));
        if cols != *mac {
            disagree.push(format!("{} ply {cols} mac {mac}", cps.join("+")));
        }
    }
    println!("p10k glyph width disagreements: {disagree:#?}");
}
