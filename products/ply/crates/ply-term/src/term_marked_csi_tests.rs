// CSI sequences that carry a private marker (`?` `>` `<` `=`) or an
// intermediate byte (` ` `!` `"` `#` `$` `'` …) are different controls
// from their bare final byte. These pin what each one does here, and
// that the ones ply doesn't implement are ignored instead of being run
// as their bare twin. Found from Homebrew's download progress: its
// `CSI ? 7 r` (XTRESTORE autowrap) was taken as DECSTBM, which set a
// scroll region from row 7 and homed the cursor, so everything printed
// after a download (sudo's `Password:` too) overwrote the top of the
// screen.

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

fn full_screen(t: &Term) -> bool {
    let (rows, _) = t.size();
    t.state.scroll_top == 0 && t.state.scroll_bottom == rows - 1
}

fn autowrap(t: &Term) -> bool {
    t.state.mode.contains(TermMode::AUTOWRAP)
}

/// Where `ESC 8` puts the cursor: the DECSC slot, read without changing
/// the term under test.
fn saved_cursor_of(t: &Term) -> (u16, u16) {
    let (rows, cols) = t.size();
    let mut probe = Term::new(rows, cols);
    probe.feed(&t.dump_state());
    probe.feed(b"\x1b8");
    probe.cursor()
}

/// What Homebrew 7's `Tty.hide_cursor` + `Tty.disable_line_wrap` send
/// before the first progress frame, and `restore_line_wrap` +
/// `show_cursor` after the last (`Library/Homebrew/utils/tty.rb`).
const BREW_START: &[u8] = b"\x1b[?25l\x1b[?7s\x1b[?7l";
const BREW_END: &[u8] = b"\x1b[?7h\x1b[?7r\x1b[?25h";

fn brew_around_text(autowrap_before: bool) {
    let mut t = Term::new(12, 40);
    if !autowrap_before {
        t.feed(b"\x1b[?7l");
    }
    t.feed(b"line one\r\nline two\r\n");
    // A DECSC slot somewhere else, which XTSAVE must not overwrite.
    t.feed(b"\x1b[2;5H\x1b7\x1b[3;1H");
    t.feed(b"before ");
    assert_eq!(t.cursor(), (2, 7));
    t.feed(BREW_START);
    assert_eq!(t.cursor(), (2, 7), "the start sequence moves nothing");
    assert!(!autowrap(&t), "autowrap off for the frames");
    assert!(!t.cursor_visible());
    t.feed(b"during ");
    t.feed(BREW_END);
    assert_eq!(t.cursor(), (2, 14), "the end sequence moves nothing");
    assert!(full_screen(&t), "no scroll region appears");
    assert_eq!(
        autowrap(&t),
        autowrap_before,
        "autowrap is back to its value before the save"
    );
    assert!(t.cursor_visible());
    t.feed(b"after");
    assert_eq!(text(&t, 0), "line one");
    assert_eq!(text(&t, 1), "line two");
    assert_eq!(text(&t, 2), "before during after");
    assert_eq!(saved_cursor_of(&t), (1, 4), "the DECSC slot is untouched");
}

#[test]
fn brew_line_wrap_bracket_keeps_cursor_region_and_decsc_with_autowrap_on() {
    brew_around_text(true);
}

#[test]
fn brew_line_wrap_bracket_restores_autowrap_off() {
    brew_around_text(false);
}

#[test]
fn xtrestore_of_a_mode_never_saved_changes_nothing() {
    let mut t = Term::new(6, 20);
    t.feed(b"abc\x1b[4;6r\x1b[2;3H\x1b[?7l\x1b[?1000h");
    let before = t.dump_state();
    t.feed(b"\x1b[?7r\x1b[?1000;2004;25r");
    assert_eq!(
        String::from_utf8_lossy(&t.dump_state()),
        String::from_utf8_lossy(&before)
    );
    assert!(!autowrap(&t));
    assert_eq!(t.mouse_mode(), MouseMode::Click);
    assert_eq!(t.cursor(), (1, 2));
}

#[test]
fn xtsave_and_xtrestore_without_parameters_do_nothing() {
    let mut t = Term::new(6, 20);
    t.feed(b"abc\x1b[2;3H\x1b7\x1b[4;5H");
    let before = t.dump_state();
    t.feed(b"\x1b[?s\x1b[?r");
    assert_eq!(
        String::from_utf8_lossy(&t.dump_state()),
        String::from_utf8_lossy(&before)
    );
}

#[test]
fn several_modes_save_and_restore_in_one_sequence() {
    let mut t = Term::new(6, 20);
    // DECCKM on, autowrap on, cursor hidden, bracketed paste on, no
    // mouse. 31337 is no mode at all: skipped, not an error.
    t.feed(b"\x1b[?1h\x1b[?25l\x1b[?2004h");
    t.feed(b"\x1b[?1;7;25;2004;1000;31337s");
    t.feed(b"\x1b[?1l\x1b[?7l\x1b[?25h\x1b[?2004l\x1b[?1000h");
    // Only the listed modes come back; the rest keep their new value.
    t.feed(b"\x1b[?7;2004r");
    assert!(autowrap(&t));
    assert!(t.state.mode.contains(TermMode::BRACKETED_PASTE));
    assert!(!t.state.mode.contains(TermMode::APPLICATION_CURSOR));
    assert!(t.cursor_visible());
    assert_eq!(t.mouse_mode(), MouseMode::Click);
    // The rest, in one go. A restore keeps the slot (xterm does too).
    t.feed(b"\x1b[?1;25;1000;31337;7r");
    assert!(t.state.mode.contains(TermMode::APPLICATION_CURSOR));
    assert!(!t.cursor_visible());
    assert_eq!(t.mouse_mode(), MouseMode::Off);
    assert!(autowrap(&t));
    assert!(full_screen(&t));
    assert_eq!(t.cursor(), (0, 0));
}

#[test]
fn xtrestore_goes_through_the_same_path_as_decset() {
    // Restoring the alt screen leaves it exactly as `CSI ? 1049 l`
    // does: primary screen back, cursor where 1049 saved it.
    let mut t = Term::new(6, 20);
    t.feed(b"shell$ \x1b[?1049s\x1b[?1049h\x1b[3;3Hfull-screen");
    assert!(t.state.mode.contains(TermMode::ALT_SCREEN));
    t.feed(b"\x1b[?1049r");
    assert!(!t.state.mode.contains(TermMode::ALT_SCREEN));
    assert_eq!(text(&t, 0), "shell$");
    assert_eq!(text(&t, 2), "");
    assert_eq!(t.cursor(), (0, 7));
    // Mouse levels are exclusive under XTRESTORE as under DECSET.
    t.feed(b"\x1b[?1002h\x1b[?1002s\x1b[?1003h");
    assert_eq!(t.mouse_mode(), MouseMode::AnyMotion);
    t.feed(b"\x1b[?1002r");
    assert_eq!(t.mouse_mode(), MouseMode::ButtonMotion);
}

#[test]
fn ris_forgets_saved_modes() {
    let mut t = Term::new(6, 20);
    t.feed(b"\x1b[?7l\x1b[?7s\x1bc\x1b[?7r");
    assert!(autowrap(&t), "RIS's autowrap stays: the slot went with RIS");
}

/// A whole `brew upgrade` download display, frame by frame as
/// `DownloadQueue#fetch` writes it (each frame inside a synchronized
/// update, `\r` + text + `EL` per line, `CPL` back to the first line,
/// `CHA 0` for one line), then the end sequence, a `Password:` prompt
/// and more output. Each write is fed separately, as the PTY reads
/// would arrive, with the tty's ONLCR applied (`\n` reaches the
/// terminal as `\r\n`).
#[test]
fn brew_download_frames_then_password_render_exactly() {
    let mut t = Term::new(12, 40);
    t.feed(b"$ brew upgrade --a-flag-to-overwrite\r\n");
    t.feed(b"==> Fetching downloads for: foo and bar\r\n");
    let writes: &[&[u8]] = &[
        BREW_START,
        // Frame 1: both pending.
        b"\x1b[?2026h",
        "\r\u{280b} Bottle foo  10%\x1b[K\n".as_bytes(),
        "\r\u{280b} Bottle bar   5%\x1b[K".as_bytes(),
        b"\x1b[1F",
        b"\x1b[?2026l",
        // Frame 2: bar's line is wider than the screen; autowrap is off,
        // so it stops at the last column instead of wrapping.
        b"\x1b[?2026h",
        "\r\u{2819} Bottle foo  60%\x1b[K\n".as_bytes(),
        "\r\u{2819} Bottle bar  20% ##############################\x1b[K".as_bytes(),
        b"\x1b[1F",
        b"\x1b[?2026l",
        // Frame 3: foo finished, bar the one pending line.
        b"\x1b[?2026h",
        "\r\u{2714} Bottle foo\x1b[K\n".as_bytes(),
        b"\x1b[K",
        "\r\u{2839} Bottle bar  70%\x1b[K".as_bytes(),
        b"\x1b[0G",
        b"\x1b[?2026l",
        // Frame 4: bar finished, nothing pending.
        b"\x1b[?2026h",
        "\r\u{2714} Bottle bar\x1b[K\n".as_bytes(),
        b"\x1b[K",
        b"\x1b[?2026l",
        // The `ensure`: ESU again, then the end sequence.
        b"\x1b[?2026l",
        BREW_END,
        b"==> Pouring foo\r\n",
        b"Password:",
        // The typed password is not echoed; Enter is.
        b"\r\n",
        b"==> Pouring bar\r\n",
    ];
    for w in writes {
        let mut out = Vec::new();
        for &b in *w {
            if b == b'\n' {
                out.push(b'\r');
            }
            out.push(b);
        }
        t.feed(&out);
    }
    let want = [
        "$ brew upgrade --a-flag-to-overwrite",
        "==> Fetching downloads for: foo and bar",
        "\u{2714} Bottle foo",
        "\u{2714} Bottle bar",
        "==> Pouring foo",
        "Password:",
        "==> Pouring bar",
        "",
        "",
        "",
        "",
        "",
    ];
    let got: Vec<String> = (0..12).map(|r| text(&t, r)).collect();
    assert_eq!(got, want);
    assert_eq!(t.cursor(), (7, 0));
    assert!(full_screen(&t));
    assert!(autowrap(&t));
    assert!(t.cursor_visible());
    assert!(!t.synchronized());
}

/// A term with something in every piece of state a stray sequence
/// could disturb: text, a scroll region, a DECSC slot, a pen, modes.
fn busy_term() -> Term {
    let mut t = Term::new(6, 20);
    t.feed(b"row zero\r\nrow one\r\nrow two\r\nrow three\r\nrow four\r\nrow five");
    t.feed(b"\x1b[2;5r\x1b[2;2H\x1b7\x1b[1;31m\x1b[4;6H");
    t
}

/// `seq` must leave every bit of `busy_term`'s state alone and answer
/// nothing.
fn assert_ignored(seqs: &[&[u8]]) {
    for seq in seqs {
        let mut t = busy_term();
        let before = t.dump_state();
        t.feed(seq);
        assert_eq!(
            String::from_utf8_lossy(&t.dump_state()),
            String::from_utf8_lossy(&before),
            "{:?} changed the terminal",
            String::from_utf8_lossy(seq)
        );
        assert!(
            t.take_responses().is_empty(),
            "{:?} answered",
            String::from_utf8_lossy(seq)
        );
    }
}

#[test]
fn xtqmodkeys_is_not_sgr() {
    // `CSI ? Pp m` queries a modifier-key resource; as SGR, `? 4 m`
    // underlined and `? 1 m` emboldened everything after it.
    assert_ignored(&[b"\x1b[?4m", b"\x1b[?1m", b"\x1b[?0m"]);
}

#[test]
fn xtsmgraphics_is_not_a_scroll() {
    // `CSI ? Pi ; Pa ; Pv S` asks about sixel / ReGIS limits; as SU it
    // scrolled the region up.
    assert_ignored(&[b"\x1b[?1;1;0S", b"\x1b[?2;1S"]);
}

#[test]
fn marked_c_is_not_da1() {
    // Only `CSI c` is DA1 and `CSI > c` DA2. `CSI ? c` and `CSI < c`
    // got a DA1 reply a program wasn't waiting for.
    assert_ignored(&[b"\x1b[?c", b"\x1b[?1c", b"\x1b[<c"]);
}

#[test]
fn da3_answers_with_a_unit_id() {
    let mut t = busy_term();
    let before = t.dump_state();
    t.feed(b"\x1b[=c");
    assert_eq!(t.take_responses(), b"\x1bP!|00000000\x1b\\");
    t.feed(b"\x1b[=0c");
    assert_eq!(t.take_responses(), b"\x1bP!|00000000\x1b\\");
    assert_eq!(t.dump_state(), before);
    t.feed(b"\x1b[>c");
    assert_eq!(t.take_responses(), b"\x1b[>0;276;0c");
    t.feed(b"\x1b[c");
    assert_eq!(t.take_responses(), b"\x1b[?62;4;6;22c");
}

#[test]
fn rectangle_ops_are_not_decstbm_or_anything_else() {
    // DECCARA (`$ r`) used to run DECSTBM: the region reset and the
    // cursor homed. The rest have no bare twin here and are pinned.
    assert_ignored(&[
        b"\x1b[1;1;3;10;7$r",       // DECCARA
        b"\x1b[1;1;3;10;7$t",       // DECRARA
        b"\x1b[1;1;3;10;1;4;1;1$v", // DECCRA
        b"\x1b[88;1;1;3;10$x",      // DECFRA
        b"\x1b[1;1;3;10$z",         // DECERA
        b"\x1b[1;1;3;10${",         // DECSERA
        b"\x1b[1$w",                // DECRQPSR
        b"\x1b[80$|",               // DECSCPP
        b"\x1b[2*x",                // DECSACE
        b"\x1b[1;1;1;1;3;10*y",     // DECRQCRA
    ]);
}

#[test]
fn space_intermediate_ops_other_than_decscusr_are_ignored() {
    // `SP @` (SL) ran ICH, `SP A` (SR) ran CUU, `SP u` (DECSMBV) ran
    // DECRC.
    assert_ignored(&[b"\x1b[2 @", b"\x1b[2 A", b"\x1b[4 u", b"\x1b[4 t"]);
    let mut t = busy_term();
    t.feed(b"\x1b[5 q");
    assert_eq!(t.cursor_style().shape, CursorShape::Bar);
}

#[test]
fn hash_intermediate_ops_are_ignored() {
    // XTPUSHCOLORS (`# P`) ran DCH; the SGR stack and color reports
    // aren't implemented.
    assert_ignored(&[
        b"\x1b[#P", b"\x1b[#Q", b"\x1b[#R", b"\x1b[#p", b"\x1b[#q", b"\x1b[#{",
    ]);
}

#[test]
fn other_intermediate_ops_are_ignored() {
    assert_ignored(&[
        b"\x1b[1\"q",    // DECSCA: no cell is ever protected
        b"\x1b[62;1\"p", // DECSCL
        b"\x1b[2'}",     // DECIC
        b"\x1b[2'~",     // DECDC
        b"\x1b[1;2,~",   // DECPS
        b"\x1b[?2t",     // no such control
        b"\x1b[?5W",     // DECST8C
        b"\x1b[=1q",     // no such control
        b"\x1b[<q",      // no such control
    ]);
}

#[test]
fn decsed_and_decsel_erase_like_ed_and_el() {
    // Selective erase spares protected cells, and nothing here sets
    // DECSCA (`CSI 1 " q` is ignored), so they erase what ED/EL would.
    let mut a = busy_term();
    let mut b = busy_term();
    a.feed(b"\x1b[1\"q\x1b[?K");
    b.feed(b"\x1b[K");
    assert_eq!(a.dump_state(), b.dump_state());
    assert_eq!(text(&a, 3), "row t", "erased from the cursor on");
    let mut a = busy_term();
    let mut b = busy_term();
    a.feed(b"\x1b[?1J");
    b.feed(b"\x1b[1J");
    assert_eq!(a.dump_state(), b.dump_state());
    assert_eq!(text(&a, 0), "");
}

#[test]
fn decstr_soft_resets_modes_region_pen_and_decsc() {
    let mut t = Term::new(6, 20);
    t.feed(b"keep me\r\n");
    t.feed(b"\x1b[2;5r\x1b[?25l\x1b[?1h\x1b[?7l\x1b(0\x1b[3;4H\x1b7");
    t.feed(b"\x1b[?1000h\x1b[?2004h\x1b[4;6H\x1b[1;31m");
    t.feed(b"\x1b[!p");
    assert!(full_screen(&t));
    assert!(t.cursor_visible());
    assert!(!t.state.mode.contains(TermMode::APPLICATION_CURSOR));
    assert!(autowrap(&t));
    assert_eq!(t.state.g0_charset, Charset::Ascii);
    assert_eq!(t.cursor(), (3, 5), "the cursor stays put");
    assert_eq!(saved_cursor_of(&t), (0, 0), "DECSC slot back to home");
    // Not a full reset: the screen, mouse and paste modes stay.
    assert_eq!(text(&t, 0), "keep me");
    assert_eq!(t.mouse_mode(), MouseMode::Click);
    assert!(t.state.mode.contains(TermMode::BRACKETED_PASTE));
    t.feed(b"q");
    let c = t.cell(3, 5).unwrap();
    assert_eq!(c.ch, "q", "ASCII, not DEC graphics");
    assert!(!c.bold(), "SGR off");
}

/// A program that saved a mode before an attach restores it after: the
/// window's replica, rebuilt from `dump_state`, must restore the same
/// value, and dump the same bytes.
#[test]
fn dump_state_carries_saved_modes() {
    let mut a = Term::new(6, 20);
    a.feed(b"prompt$ ");
    a.feed(b"\x1b[?7l\x1b[?7s\x1b[?7h"); // saved: autowrap off
    a.feed(b"\x1b[?1000h\x1b[?1000s\x1b[?1000l"); // saved: click mouse
    a.feed(b"\x1b[?25s\x1b[?25l"); // saved: cursor shown
    a.feed(b"\x1b[?1049s\x1b[?1049h\x1b[2;1Halt"); // saved: main screen
    let first = a.dump_state();
    let mut b = Term::new(6, 20);
    b.feed(&first);
    assert_eq!(
        String::from_utf8_lossy(&b.dump_state()),
        String::from_utf8_lossy(&first),
        "the rebuilt terminal must dump identically"
    );
    assert_eq!(a.inspect(), b.inspect());
    assert_eq!(
        text(&b, 1),
        "alt",
        "the save dance left the alt screen alone"
    );
    for t in [&mut a, &mut b] {
        t.feed(b"\x1b[?7;1000;25;1049r");
        assert!(!autowrap(t));
        assert_eq!(t.mouse_mode(), MouseMode::Click);
        assert!(t.cursor_visible());
        assert!(!t.state.mode.contains(TermMode::ALT_SCREEN));
        assert_eq!(text(t, 0), "prompt$");
        assert_eq!(t.cursor(), (0, 8));
    }
}

#[test]
fn inspect_lists_saved_modes() {
    let mut t = Term::new(6, 20);
    let line = |t: &Term| {
        t.inspect()
            .into_iter()
            .find(|(k, _)| k == "saved DEC modes (XTSAVE)")
            .map(|(_, v)| v)
    };
    assert_eq!(line(&t).as_deref(), Some("none"));
    t.feed(b"\x1b[?7l\x1b[?2004;7s");
    assert_eq!(line(&t).as_deref(), Some("7 off, 2004 off"));
}
