//! The TUI in a real terminal: its size at 80x24 and wide, a resize
//! followed, the status bar at 40 columns, the help, and quitting while
//! apps run.

use crate::common::*;

/// What the last row says once a frame is up: the status bar ends in
/// `? keys` at every width (7.2.0).
const BAR_END: &str = "? keys";

#[track_caller]
fn wait_bar(t: &Term, rows: u16) {
    t.wait_until(&format!("the status bar on row {}", rows - 1), REACT, |s| {
        s.size().0 == rows && s.row(rows - 1).ends_with(BAR_END)
    });
}

/// At 80x24 every tab's digit is on the tab bar and the status bar is
/// the last row; at 160x50 too; and a resize either way is followed:
/// the frame is redrawn for the new size, nothing left past it.
#[test]
fn the_tui_fits_80x24_and_a_wide_terminal_and_follows_a_resize() {
    let h = Home::new("tui-sizes");
    let _acme = Acme::new(&h);
    let t = h.tui(24, 80);
    wait_ready(&t);
    wait_bar(&t, 24);
    let shot = t.shot();
    for d in 1..=7 {
        assert!(shot.row(0).contains(&d.to_string()), "{}", shot.dump());
    }
    assert_eq!(shot.painted_extent().0, 24, "{}", shot.dump());

    t.resize(50, 160);
    wait_bar(&t, 50);
    t.wait_until("the whole tab bar", REACT, |s| s.row(0).contains("7 logs"));
    let shot = t.shot();
    assert!(shot.painted_extent().1 > 120, "{}", shot.dump());

    t.resize(24, 80);
    wait_bar(&t, 24);
    t.wait_until("nothing past 80x24", REACT, |s| {
        s.painted_extent() <= (24, 80)
    });
    t.keys(&["q"]);
    let mut t = t;
    assert_eq!(t.wait_exit(REACT), Some(0), "{}", t.failure("quit"));
    drop(t);
    h.finish();
}

/// Reported in 7.2.0: the status bar wrapped or cut keys at a narrow
/// width. At 40 columns it is one row that pages - `... 1/N` then `F2
/// more` - and `F2` shows the next page.
#[test]
fn at_40_columns_the_status_bar_is_one_row_and_f2_pages_it() {
    let h = Home::new("tui-bar-40");
    let _acme = Acme::new(&h);
    let t = h.tui(24, 40);
    wait_ready(&t);
    t.keys(&["2"]);
    t.wait_until("the run tab's paged bar", REACT, |s| {
        s.row(23).contains("1/") && s.row(23).ends_with(BAR_END)
    });
    let first = t.shot().row(23);
    assert!(first.contains("F2"), "{first}");
    t.keys(&[F2]);
    t.wait_until("the second page", REACT, |s| {
        s.row(23).contains("2/") && s.row(23).ends_with(BAR_END)
    });
    // One row: the row above is not a second line of keys.
    let shot = t.shot();
    assert!(!shot.row(22).contains(BAR_END), "{}", shot.dump());
    t.keys(&["q"]);
    let mut t = t;
    assert_eq!(t.wait_exit(REACT), Some(0));
    drop(t);
    h.finish();
}

/// `?` opens on the place it was pressed in (7.2.0: `Here: run › apps`
/// first) and Esc closes it.
#[test]
fn help_opens_on_the_place_it_was_pressed_in() {
    let h = Home::new("tui-help");
    let _acme = Acme::new(&h);
    let t = h.tui(30, 100);
    wait_ready(&t);
    t.keys(&["2"]);
    t.wait_text("apps of acme", REACT);
    t.keys(&[TAB]);
    t.wait_text("Enter run", REACT);
    t.keys(&["?"]);
    t.wait_text("Here: run › apps", REACT);
    t.keys(&[ESC]);
    t.wait_until("the help closed", REACT, |s| !s.contains("Here: run"));
    t.keys(&["q"]);
    let mut t = t;
    assert_eq!(t.wait_exit(REACT), Some(0));
    drop(t);
    h.finish();
}

/// Quitting while apps run asks, then stops every app's process group,
/// puts the project's files back and hands the terminal back: main
/// screen, cooked, echoing.
#[test]
fn quitting_while_apps_run_stops_them_and_gives_the_terminal_back() {
    let h = Home::new("tui-quit-running");
    let acme = Acme::new(&h);
    let before = acme.files();
    let t = h.tui(30, 100);
    wait_ready(&t);
    t.keys(&["2"]);
    t.wait_text("apps of acme", REACT);
    t.keys(&[TAB]);
    t.wait_text("Enter run", REACT);
    t.keys(&[ENTER]);
    t.wait_text("api serving on", REACT);
    t.wait_text("all 1 app(s) up", REACT);
    assert!(acme.root.join("api/.env").exists());
    let issei = t.pid().unwrap();
    let groups: Vec<u32> = procs::children_of(issei)
        .into_iter()
        .filter(|p| procs::pgid_of(*p) == Some(*p))
        .collect();
    assert_eq!(groups.len(), 1, "one app group: {groups:?}");
    assert!(t.tty_modes().is_raw());

    t.keys(&["q"]);
    t.wait_text("Stop 1 running app(s), restore their .env", REACT);
    t.keys(&["y"]);
    let mut t = t;
    assert_eq!(t.wait_exit(REACT), Some(0), "{}", t.failure("quit"));
    let shot = t.shot();
    assert!(!shot.alternate_screen(), "{}", shot.dump());
    if let Some(m) = t.try_tty_modes() {
        assert!(m.echo && m.canonical, "{m:?}");
    }
    for g in &groups {
        assert!(procs::group_gone_within(*g, REACT), "group {g} still runs");
    }
    assert_eq!(acme.files(), before);
    drop(t);
    h.finish();
}
