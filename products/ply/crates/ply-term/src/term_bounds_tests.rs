// Everything a term keeps for convenience has a bound, and what has an
// age goes in the slow sweep (`Term::sweep`); the screen and the
// scrollback are never touched by either. A pane lives for weeks in plyd,
// so "until the pane closes" is not a bound. And since cells point into
// the hyperlink table by index, its collection is checked against the one
// thing that must never happen: a cell resolving to a target other than
// the one printed on it.

use super::*;
use crate::links::{LINK_URI_MAX, LINKS_MAX, LINKS_MAX_BYTES};
use std::time::{Duration, Instant};

/// A cell's text and the target it resolves to, for every cell of the
/// scrollback and the screen that has a link.
fn linked_cells(t: &Term) -> Vec<(String, String)> {
    let st = &t.state;
    let resolve = |c: &Cell| {
        c.link.map(|i| {
            let uri = st.links.get(i).unwrap_or_else(|| {
                panic!("a cell holds link {i}, the table has {}", st.links.len())
            });
            (c.ch.clone(), uri.to_string())
        })
    };
    let mut v: Vec<(String, String)> = st
        .history
        .iter()
        .flat_map(|r| r.cells.iter())
        .filter_map(resolve)
        .collect();
    let (rows, cols) = t.size();
    for r in 0..rows {
        for c in 0..cols {
            if let Some(x) = t.cell(r, c).and_then(resolve) {
                v.push(x);
            }
        }
    }
    v
}

/// Print one line linked to `https://x.test/<n>`, its text the letter
/// `n` names (`letter`), so every linked cell says which target it must
/// have.
fn print_linked(t: &mut Term, n: usize) {
    let l = letter(n);
    t.feed(format!("\x1b]8;;https://x.test/{n}\x1b\\{l}{l}{l}\x1b]8;;\x1b\\\r\n").as_bytes());
}

/// `n`'s letter: the cell text a target `https://x.test/<n>` must go
/// with, checked by `target_letter`.
fn letter(n: usize) -> char {
    (b'a' + (n % 26) as u8) as char
}

fn target_letter(uri: &str) -> char {
    let n: usize = uri.rsplit('/').next().unwrap().parse().unwrap();
    letter(n)
}

/// Every linked cell's text is its target's letter.
#[track_caller]
fn assert_links_true(t: &Term) {
    for (ch, uri) in linked_cells(t) {
        assert_eq!(
            ch,
            target_letter(&uri).to_string(),
            "a cell printed {ch:?} resolves to {uri}"
        );
    }
}

/// Many thousands of distinct links scrolling through a pane: the table
/// stays near what the cells still point at, and every cell, on screen or
/// in the scrollback, still resolves to the target printed on it after
/// every collection. Before, the table kept every target a pane ever
/// printed, for its life, and looked each new one up by a linear scan.
#[test]
fn the_link_table_is_collected_and_no_cell_ever_resolves_elsewhere() {
    let mut t = Term::new(4, 20);
    t.state.max_history = 50;
    for n in 0..30_000 {
        print_linked(&mut t, n);
        if n % 997 == 0 {
            assert_links_true(&t);
        }
    }
    assert_links_true(&t);
    let (held, _) = t.link_table();
    assert!(held <= 1024, "{held} targets held for 54 rows");
    // The newest line, one above the cursor, has the newest target.
    assert_eq!(t.link_at(2, 0), Some("https://x.test/29999"));
    // Targets still on screen or in the scrollback are found again, not
    // added twice.
    t.feed(b"\x1b]8;;https://x.test/29999\x1b\\z\x1b]8;;\x1b\\");
    assert_eq!(t.link_table().0, held);
}

/// The sweep lets go of targets whose rows have scrolled away, even when
/// no new link comes to trigger a collection; a term nothing was printed
/// to since is not walked again.
#[test]
fn the_sweep_drops_links_nothing_points_at() {
    let mut t = Term::new(4, 20);
    t.state.max_history = 10;
    for n in 0..100 {
        print_linked(&mut t, n);
    }
    let before = t.link_table().0;
    assert_eq!(before, 100, "no collection below the first threshold");
    t.sweep(Instant::now());
    let after = t.link_table().0;
    assert!(after <= 14, "{after} held for 14 rows");
    assert_links_true(&t);
    assert_eq!(t.state.swept_rev, t.revision());
}

/// RIS clears the screen, so the links only it held go; the scrollback
/// outlives a reset, and so do its links, still resolving as printed.
#[test]
fn ris_drops_the_links_only_the_screen_held() {
    let mut t = Term::new(3, 20);
    t.feed(b"\x1b]8;;https://x.test/0\x1b\\aaa\x1b]8;;\x1b\\");
    t.feed(b"\x1bc");
    assert_eq!(t.link_table(), (0, 0), "nothing points at it after RIS");

    print_linked(&mut t, 1);
    for _ in 0..5 {
        t.feed(b"\r\n");
    }
    print_linked(&mut t, 2);
    t.feed(b"\x1bc");
    assert_eq!(t.link_table().0, 1, "the scrollback's link stays");
    assert_links_true(&t);
    print_linked(&mut t, 3);
    assert_links_true(&t);
}

/// What can't be held exactly as printed is printed as plain text, and
/// ends the link before it: a target cut short, or joined to the next
/// link's text, would open something else than what was printed.
#[test]
fn a_target_that_cannot_be_kept_exactly_links_nothing() {
    let mut t = Term::new(1, 40);
    // `;` inside a target: the parser splits it, the term joins it back.
    t.feed(b"\x1b]8;id=1;https://x.test/a;b=1;c\x1b\\x\x1b]8;;\x1b\\");
    assert_eq!(t.link_at(0, 0), Some("https://x.test/a;b=1;c"));

    let mut t = Term::new(1, 40);
    t.feed(b"\x1b]8;;https://x.test/old\x1b\\o");
    // Past the parser's parameter limit the `;`s are lost: refused.
    let many = format!("\x1b]8;;https://x.test/{}\x1b\\m", ";".repeat(20));
    t.feed(many.as_bytes());
    // Not UTF-8: refused, never "repaired" into another target.
    t.feed(b"\x1b]8;;https://x.test/\xff\x1b\\u");
    // Too long to keep.
    let long = format!("\x1b]8;;https://x.test/{}\x1b\\l", "a".repeat(LINK_URI_MAX));
    t.feed(long.as_bytes());
    assert_eq!(t.link_at(0, 0), Some("https://x.test/old"));
    for col in 1..4 {
        assert_eq!(t.link_at(0, col), None, "col {col} kept the old link");
    }
}

/// A full table refuses a new target (plain text) instead of collecting
/// on every link, and tries again only after a run of refusals.
#[test]
fn a_full_link_table_refuses_and_retries_only_after_a_while() {
    let mut l = crate::links::Links::default();
    let mut n = 0;
    while l.push(&format!("u{n}")).is_some() {
        n += 1;
    }
    assert_eq!(l.len(), LINKS_MAX);
    // Everything still used: the collection keeps it all.
    let map = l.compact(&vec![true; LINKS_MAX]);
    assert!(map.iter().enumerate().all(|(i, m)| *m == Some(i as u32)));
    assert!(!l.wants_gc("new"), "would collect again at once");
    for i in 0..LINKS_MAX / 4 {
        assert_eq!(l.push(&format!("r{i}")), None);
    }
    assert!(l.wants_gc("new"), "never tries again");
    // Bytes are bounded too.
    let mut l = crate::links::Links::default();
    let big = "b".repeat(LINK_URI_MAX - 8);
    let mut k = 0;
    while l.push(&format!("{k}{big}")).is_some() {
        k += 1;
    }
    assert!(k > 200, "only {k} long targets taken");
    assert!(l.bytes() <= LINKS_MAX_BYTES, "{}", l.bytes());
}

/// A transfer whose last chunk never comes is dropped by the sweep once
/// untouched for `KITTY_PENDING_TTL`, not kept for the pane's life; one
/// still arriving is kept.
#[test]
fn an_unfinished_kitty_transfer_goes_after_its_ttl() {
    let mut t = Term::new(2, 10);
    t.feed(b"\x1b_Gi=7,m=1;AAAA\x1b\\");
    assert_eq!(t.state.kitty_pending.len(), 1);
    let now = Instant::now();
    t.sweep(now + Duration::from_secs(60));
    assert_eq!(t.state.kitty_pending.len(), 1, "a minute is not abandoned");
    t.sweep(now + KITTY_PENDING_TTL + Duration::from_secs(1));
    assert!(t.state.kitty_pending.is_empty(), "kept past its TTL");
    // A later transfer is unaffected.
    t.feed(b"\x1b_Gi=8,m=1;BB\x1b\\\x1b_Gi=8,m=0;CC\x1b\\");
    let imgs = t.drain_kitty_images();
    assert_eq!(imgs.len(), 1);
    assert_eq!(imgs[0].payload, b"BBCC");
}

/// A transfer past `KITTY_TRANSFER_MAX` is dropped whole, its later
/// chunks skipped up to its last, and never shown cut short; the next one
/// arrives as ever.
#[test]
fn an_oversized_kitty_transfer_is_dropped_whole() {
    let mut t = Term::new(2, 10);
    let chunk = vec![b'A'; 1024 * 1024];
    let mut apc = b"\x1b_Gi=9,m=1;".to_vec();
    apc.extend_from_slice(&chunk);
    apc.extend_from_slice(b"\x1b\\");
    for _ in 0..KITTY_TRANSFER_MAX / chunk.len() + 2 {
        t.feed(&apc);
        let held: usize = t
            .state
            .kitty_pending
            .values()
            .map(|p| p.payload.len())
            .sum();
        assert!(held <= KITTY_TRANSFER_MAX, "{held}");
    }
    t.feed(b"\x1b_Gi=9,m=0;END\x1b\\");
    assert!(t.drain_kitty_images().is_empty(), "half an image was shown");
    assert!(t.state.kitty_pending.is_empty() && t.state.kitty_dropped.is_empty());
    t.feed(b"\x1b_Gi=9,m=0;OK\x1b\\");
    assert_eq!(t.drain_kitty_images()[0].payload, b"OK");
}

/// One APC past `APC_MAX` is skipped from there to its end, and what was
/// collected is let go; the text around it prints as ever.
#[test]
fn an_apc_past_its_cap_is_skipped() {
    let mut t = Term::new(2, 20);
    let mut bytes = b"x\x1b_Gi=1;".to_vec();
    bytes.resize(bytes.len() + APC_MAX + 10, b'A');
    t.feed(&bytes);
    // Still inside it: nothing past the cap is held while it goes on.
    assert!(
        t.state.apc.buf.capacity() == 0,
        "{} bytes held of an APC past the cap",
        t.state.apc.buf.len()
    );
    t.feed(b"AAAA\x1b\\y");
    assert!(t.drain_kitty_images().is_empty());
    assert_eq!(t.state.apc.buf.capacity(), 0, "the oversized payload kept");
    assert_eq!(t.cell(0, 0).unwrap().ch, "x");
    assert_eq!(t.cell(0, 1).unwrap().ch, "y");
    t.feed(b"\x1b_Gi=2;ok\x1b\\");
    assert_eq!(t.drain_kitty_images()[0].payload, b"ok");
}

/// A term that never shows images (the daemon's) skips graphics as they
/// arrive: nothing is assembled, the text around them is unchanged.
#[test]
fn a_term_without_images_skips_graphics() {
    let mut t = Term::new(2, 20);
    t.keep_images(false);
    t.feed(b"a\x1b_Gi=1,m=1;AAAA\x1b\\b\x1b_Gi=1,m=0;BBBB\x1b\\c");
    assert!(t.state.kitty_pending.is_empty());
    assert!(t.drain_kitty_images().is_empty());
    assert_eq!(
        (0..3)
            .map(|c| t.cell(0, c).unwrap().ch.clone())
            .collect::<String>(),
        "abc"
    );
}

/// vte keeps `VTE_OSC_RAW` bytes of an OSC and drops the rest without a
/// word, so an OSC costs no more than that however long it runs (this
/// pins it: if it fails, vte changed and the OSC bounds need a look). A
/// link or a directory it cut short would name another target: it is
/// not taken. One that fits is, exactly.
#[test]
fn an_osc_the_parser_cut_short_is_never_taken_as_a_link_or_directory() {
    let mut t = Term::new(2, 40);
    let mut bytes = b"\x1b]2;".to_vec();
    bytes.resize(bytes.len() + 4 * 1024 * 1024, b'A');
    bytes.extend_from_slice(b"\x07\x1b[Hok");
    t.feed(&bytes);
    assert_eq!(t.title().len(), VTE_OSC_RAW - 1, "vte's OSC buffer changed");
    assert_eq!(t.cell(0, 0).unwrap().ch, "o");

    // The target fills vte's buffer exactly with `8` (`;`s aren't kept).
    let fits = format!("https://x.test/{}", "f".repeat(VTE_OSC_RAW - 1 - 15));
    t.feed(format!("\x1b[2;1H\x1b]8;;{fits}\x1b\\a").as_bytes());
    assert_eq!(t.link_at(1, 0), Some(fits.as_str()));
    let cut = format!("{fits}g");
    t.feed(format!("\x1b]8;;{cut}\x07b\x1b]8;;\x1b\\").as_bytes());
    assert_eq!(t.link_at(1, 1), None, "a link vte cut short was kept");

    t.feed(b"\x1b]7;file://h/home/me\x07");
    assert_eq!(t.cwd(), Some("/home/me"));
    let long = format!("\x1b]7;file://h/{}\x1b\\", "d".repeat(VTE_OSC_RAW));
    t.feed(long.as_bytes());
    assert_eq!(
        t.cwd(),
        Some("/home/me"),
        "a directory vte cut short was taken"
    );
}

/// Garbage, and garbage shaped like the sequences these bounds are about
/// (OSC 8, Kitty APCs, long OSCs, RIS), fed in random pieces with
/// resizes and sweeps in between: never a panic, every bound holds, and
/// no cell points past the link table.
#[test]
fn garbage_never_panics_and_every_bound_holds() {
    let mut rng = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = move || {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        rng
    };
    let pieces: &[&[u8]] = &[
        b"\x1b]8;;https://x.test/",
        b"\x1b]8;;\x1b\\",
        b"\x1b]8;id=",
        b"\x1b_Gi=",
        b",m=1;",
        b",m=0;",
        b"\x1b\\",
        b"\x07",
        b"\x1b]2;",
        b"\x1b]7;file://h/",
        b"\x1bc",
        b"\x1b[",
        b"\x1b",
        b";",
        b"\r\n",
        b"\x9c",
        b"\xe2\x94",
        b"\x18",
        b"abc",
        b"\x1b[?2026h",
        b"\x1b[?2026l",
        b"\x1b[?1049h",
        b"\x1b[?1049l",
    ];
    let now = Instant::now();
    for round in 0..300 {
        let mut t = Term::new(1 + (next() % 30) as u16, 1 + (next() % 120) as u16);
        t.state.max_history = 200;
        if round % 3 == 0 {
            t.keep_images(false);
        }
        let mut stream = Vec::new();
        for _ in 0..2000 {
            match next() % 4 {
                0 => stream.push(next() as u8),
                1 => stream.extend((0..next() % 8).map(|_| next() as u8)),
                _ => stream.extend_from_slice(pieces[(next() as usize) % pieces.len()]),
            }
            if next() % 50 == 0 {
                stream.extend(std::iter::repeat_n(b'q', (next() % 5000) as usize));
            }
        }
        let mut rest = &stream[..];
        while !rest.is_empty() {
            let n = (1 + next() % 700).min(rest.len() as u64) as usize;
            t.feed(&rest[..n]);
            rest = &rest[n..];
            match next() % 40 {
                0 => t.resize(1 + (next() % 30) as u16, 1 + (next() % 120) as u16),
                1 => t.sweep(now + Duration::from_secs(next() % 1000)),
                _ => {}
            }
            let _ = t.drain_kitty_images();
            let _ = t.take_responses();
        }
        let st = &t.state;
        assert!(st.links.len() <= LINKS_MAX && st.links.bytes() <= LINKS_MAX_BYTES);
        assert!(st.apc.buf.len() <= APC_MAX);
        assert!(st.title.len() <= VTE_OSC_RAW);
        let held: usize = st.kitty_pending.values().map(|p| p.payload.len()).sum();
        assert!(held <= KITTY_PENDING_MAX);
        assert!(st.kitty_dropped.len() <= KITTY_DROPPED_MAX);
        let _ = linked_cells(&t);
        let (rows, cols) = t.size();
        for r in 0..rows {
            for c in 0..cols {
                let _ = t.link_at(r, c);
            }
        }
    }
}

/// Found by the test above: a pane resized to one column with a wide
/// char (CJK, an emoji) on screen or in its scrollback. The reflow moved
/// the row break back before the wide char, which left no room at all,
/// and looped there adding empty rows until memory ran out (35 GB before
/// the machine killed it). In plyd that is every shell gone; a split
/// squeezed to a sliver is enough.
#[test]
fn a_wide_char_reflowed_into_one_column_does_not_loop() {
    let mut t = Term::new(3, 10);
    t.feed("a你好b\r\nx🙂y\r\n\r\n\r\nend".as_bytes());
    t.resize(3, 1);
    assert!(t.scrollback_len() < 100, "{}", t.scrollback_len());
    t.resize(3, 10);
    t.feed(b"!");
}
