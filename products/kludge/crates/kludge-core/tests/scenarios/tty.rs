//! The user's report (8.20.0): arrow keys printed `^[[B^[[A` over the
//! screen - a question to the terminal left its reader waiting on the
//! keyboard, which took the first key and put the tty back into cooked
//! mode with echo on.

use crate::common::*;

/// A plain session (`kl`, as the user starts it), then `:e` of a file of
/// five lines typed into it - the first keys the session gets; returns
/// the client once the file shows.
fn open_lines(s: &Scratch, answer_queries: bool) -> Term {
    s.write(
        "home/lines.txt",
        "line one\nline two\nline three\nline four\nline five\n",
    );
    let t = s.client_with(
        &[],
        &s.path("home"),
        &TermOptions {
            rows: 24,
            cols: 80,
            answer_queries,
        },
    );
    wait_ready(&t);
    t.type_text(":e lines.txt");
    t.keys(&[ENTER]);
    t.wait_text("line five", REACT);
    t
}

/// The modeline's `row:col` of the cursor, `1:1` style.
fn at_line(t: &Term, line: u32) {
    let want = format!("{line}:1");
    t.wait_until(
        &format!("the cursor on line {line} ({want} on the modeline)"),
        REACT,
        |s| s.contains(&format!(" {want} ")),
    );
}

fn keys_reach_kludge_and_never_echo(answer_queries: bool) {
    let s = started(if answer_queries {
        "tty-answers"
    } else {
        "tty-silent"
    });
    let t = open_lines(&s, answer_queries);
    t.watch("^[");
    assert!(
        t.tty_modes().is_raw(),
        "{}",
        t.failure("raw before any key")
    );
    at_line(&t, 1);
    // Each arrow is handled (the cursor moves), the first one too.
    t.keys(&[DOWN]);
    at_line(&t, 2);
    t.keys(&[DOWN]);
    at_line(&t, 3);
    t.keys(&[UP]);
    at_line(&t, 2);
    assert!(
        t.tty_modes().is_raw(),
        "{}",
        t.failure("raw after the keys")
    );
    assert!(
        !t.seen("^["),
        "{}",
        t.failure("a key was echoed as ^[ on some frame")
    );
    if answer_queries {
        assert!(t.answered() > 0, "the terminal answered no question");
    }
    drop(t);
    s.finish();
}

#[test]
fn keys_never_echo_and_the_tty_stays_raw_in_a_silent_terminal() {
    keys_reach_kludge_and_never_echo(false);
}

#[test]
fn keys_never_echo_and_the_tty_stays_raw_in_a_terminal_that_answers() {
    keys_reach_kludge_and_never_echo(true);
}
