//! The user's report (8.20.0): a pane that started at 80x24 and grew
//! when its window showed (a Ply pane) left Kludge drawing 80x24 in its
//! top-left corner for good. The terminal answers nothing, as such a pane
//! does before its window shows.

use crate::common::*;
use std::time::{Duration, Instant};

/// A client started at 80x24, the pane resized to 200x60 `after` the
/// start (each in `steps`), then once more to 150x45 when it is up.
fn resized_after(s: &Scratch, steps: &[(Duration, u16, u16)]) {
    let silent = TermOptions {
        rows: 24,
        cols: 80,
        answer_queries: false,
    };
    let t = s.client_with(&[], &s.path("home"), &silent);
    let t0 = Instant::now();
    for &(at, rows, cols) in steps {
        // The delay is what the scenario is about: the resize lands at
        // that moment of the start, whatever the client is doing.
        if let Some(left) = at.checked_sub(t0.elapsed()) {
            std::thread::sleep(left);
        }
        t.resize(rows, cols);
    }
    let &(_, rows, cols) = steps.last().unwrap();
    wait_fills(&t, rows, cols, START);
    t.resize(45, 150);
    wait_fills(&t, 45, 150, REACT);
}

#[test]
fn an_early_resize_is_followed_and_so_is_a_later_one() {
    let s = started("resize");
    for at in [ms(50), ms(200), secs(1)] {
        resized_after(&s, &[(at, 60, 200)]);
    }
    // Two quick ones: the last wins.
    resized_after(&s, &[(ms(50), 40, 120), (ms(300), 60, 200)]);
    s.finish();
}
