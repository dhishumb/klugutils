//! Run, Test and Debug tabs in Ply (3.49.0 to 3.54.0), against the real
//! scratch plyd with stand-in windows (`window.rs`) and a stand-in
//! `kludge`: the user's "the user expects a new tab in the Ply window
//! they were working in" (3.54.0), "debug with kludge should be one tab"
//! (3.53.0), and every tab finding its way back when it closes.

use super::common::*;
use super::window::Window;
use std::time::Duration;

/// A stand-in Kludge: `--version` says `kludge.version` (8.20.1 when
/// that file is missing); `debug … --stop` stops the `debug` that runs
/// (exit 0) or says nothing runs (exit 1, Kludge's words); any other
/// `debug` writes its pid and stays, as Kludge's TUI does.
fn kludge(sc: &Sc, version: &str) {
    let d = sc.dir.display();
    // What runs in Kludge's pane: `sleep` by a name that is no shell,
    // as Ply names a pane's process (a shell there is an idle pane, and
    // Pluck takes the one tab as exited at once).
    std::os::unix::fs::symlink("/bin/sleep", sc.path("bin/kludge-tui"))
        .expect("link the stand-in Kludge's program");
    sc.write("kludge.version", &format!("kludge {version}\n"));
    sc.stand_in(
        "kludge",
        &format!(
            r#"case "$1" in
--version) cat '{d}/kludge.version'; exit 0;;
debug)
  for a in "$@"; do [ "$a" = --stop ] && stop=1; done
  if [ -n "$stop" ]; then
    if [ -s '{d}/kludge.pid' ] && kill "$(cat '{d}/kludge.pid')" 2>/dev/null; then
      rm -f '{d}/kludge.pid'
      echo "debug project shop (env local): stopped - every app down, .env files restored"
      exit 0
    fi
    echo "kludge: nothing is running for project shop" >&2
    exit 1
  fi
  echo $$ > '{d}/kludge.pid'
  echo "kludge debug stand-in"
  exec '{d}/bin/kludge-tui' 100000;;
esac
exit 0"#
        ),
    );
}

/// Projects › Run, the panel shown again first (a handed-off tab hides
/// it), and the project's row selected.
#[track_caller]
fn run_row(p: &mut Panel) {
    p.send(crate::Event::ShowIssei);
    p.wait_text("All projects");
    if !p.screen().has("2 apps") && !p.screen().has("1 app") {
        p.select("Run");
        p.key(Key::Enter);
    }
    p.wait_text("shop");
    p.select("shop");
}

/// `Shift+Enter` on the selected Run row, again while the footer says
/// Pluck is still reading Issei's, Kludge's and Ply's versions ("press
/// Shift+Enter again"), as the user would.
#[track_caller]
fn debug_key(p: &mut Panel) {
    for _ in 0..40 {
        let n = p.said().len();
        p.shift(Key::Enter);
        p.pump(Duration::from_millis(250));
        if !p.said()[n..].iter().any(|s| s.starts_with("checking")) {
            return;
        }
    }
    panic!("the versions were never read\n{}", p.screen().dump());
}

/// Wait for the one live pane titled `title`.
#[track_caller]
fn pane_titled(sc: &Sc, p: &mut Panel, title: &str) -> PaneInfo {
    let mut found = None;
    wait_for(&format!("a `{title}` pane in Ply"), REACT, || {
        p.frame();
        found = panes(&sc.ls()).into_iter().find(|x| x.name == title);
        found.is_some()
    });
    found.unwrap()
}

/// Wait for pane `p`'s tab to be named `name` (`ply run --tab-title`:
/// plyd may list the new tab a moment before it takes the name).
#[track_caller]
fn tab_named(sc: &Sc, p: &PaneInfo, name: &str) {
    let named = |sc: &Sc| {
        panes(&sc.ls())
            .iter()
            .any(|x| x.id == p.id && x.tab_name == name)
    };
    if !poll_until(REACT, || named(sc)) {
        panic!("pane {}'s tab is not named {name:?}: {}", p.id, sc.ls());
    }
}

/// The live panes titled `title`.
fn titled(sc: &Sc, title: &str) -> Vec<PaneInfo> {
    panes(&sc.ls())
        .into_iter()
        .filter(|x| x.name == title)
        .collect()
}

/// A session's panes.
fn of_session(sc: &Sc, session: &str) -> Vec<PaneInfo> {
    panes(&sc.ls())
        .into_iter()
        .filter(|x| x.session == session)
        .collect()
}

/// A session's layout, for "nothing of it moved": each pane's tab, the
/// tab in front, the pane, its name and folder (not its process, which
/// changes as its shell starts what it runs).
fn layout(sc: &Sc, session: &str) -> Vec<(u64, bool, u64, String, String)> {
    of_session(sc, session)
        .into_iter()
        .map(|x| (x.tab, x.tab_active, x.id, x.name, x.cwd))
        .collect()
}

/// `work` with two tabs, the first one in front; `notes` beside it; the
/// window on `work` focused last. Returns the windows (kept open) and
/// `work`'s first pane.
fn two_windows(sc: &Sc) -> (Window, Window, u64) {
    let notes = Window::open(sc, "notes");
    let work = Window::open(sc, "work");
    let first = of_session(sc, "work")[0].id;
    let cwd = sc.path("home");
    let linger = sc.linger();
    sc.ply_run("work", &cwd, &["--tab"], &[&linger]);
    sc.ply(&["focus-pane", &first.to_string(), "--no-window"]);
    work.focus(true);
    (notes, work, first)
}

scenario! {
    /// 3.54.0: Enter on a Run row opens `run - shop` as a new tab of the
    /// session whose window had the keyboard last (`work`), named and in
    /// front; the other session (`notes`) is not touched. 3.49.0: `Ctrl+k`
    /// on the row closes it, and Ply takes `work` back to the tab the user
    /// was on (the first), not the one beside it.
    fn a_run_tab_lands_in_the_window_focused_last_and_closing_it_goes_back(sc) {
        sc.start_ply();
        sc.shop("test:\n\t@echo ok\n");
        let (_notes, _work, first) = two_windows(sc);
        let notes_before = layout(sc, "notes");
        let mut p = sc.panel();
        run_row(&mut p);
        p.key(Key::Enter);
        let run = pane_titled(sc, &mut p, "run - shop");
        assert_eq!(run.session, "work", "{}", sc.ls());
        tab_named(sc, &run, "run - shop");
        assert!(run.tab_active, "the run's tab is not in front: {}", sc.ls());
        assert_eq!(run.tab, 2, "not a new tab at the end: {}", sc.ls());
        assert_eq!(layout(sc, "notes"), notes_before, "notes moved");
        // Ctrl+k on its row: the tab closes, work goes back to its first.
        run_row(&mut p);
        p.ctrl(Key::K);
        wait_for("the run's pane to close", REACT, || {
            p.frame();
            titled(sc, "run - shop").is_empty()
        });
        let front: Vec<_> = of_session(sc, "work").into_iter().filter(|x| x.tab_active).collect();
        assert!(
            front.iter().any(|x| x.id == first),
            "work did not go back to the tab the user was on: {}",
            sc.ls()
        );
        assert_eq!(layout(sc, "notes"), notes_before, "notes moved");
    }
}

scenario! {
    /// 3.49.0 / 3.54.0: `Ctrl+t` on a Run row tests it in its own tab,
    /// `test - shop`, in the window focused last (here `notes`, focused
    /// after `work`); `work` is not touched.
    fn a_test_tab_lands_in_the_window_focused_last(sc) {
        sc.start_ply();
        sc.shop("test:\n\t@echo ok\n");
        let (notes, _work, _) = two_windows(sc);
        notes.focus(true);
        let work_before = layout(sc, "work");
        let mut p = sc.panel();
        run_row(&mut p);
        p.ctrl(Key::T);
        let test = pane_titled(sc, &mut p, "test - shop");
        assert_eq!(test.session, "notes", "{}", sc.ls());
        tab_named(sc, &test, "test - shop");
        assert_eq!(layout(sc, "work"), work_before, "work moved");
    }
}

scenario! {
    /// 3.53.0 (the user: "debug with kludge should be one tab"): with
    /// Kludge 8.19.1 or later, `Shift+Enter` opens ONE tab, `debug -
    /// shop`, Kludge alone in it (`kludge debug --project shop`), in the
    /// window focused last (3.54.0); a launch left running is asked to
    /// stop first (`--stop`). No Issei pane of its own.
    fn debug_with_a_new_kludge_is_one_tab_in_the_window_focused_last(sc) {
        sc.start_ply();
        sc.shop("test:\n\t@echo ok\n");
        kludge(sc, "8.20.1");
        let (_notes, _work, _) = two_windows(sc);
        let mut p = sc.panel();
        run_row(&mut p);
        debug_key(&mut p);
        let debug = pane_titled(sc, &mut p, "debug - shop");
        assert_eq!(debug.session, "work", "{}", sc.ls());
        tab_named(sc, &debug, "debug - shop");
        wait_for("Kludge's pane to start", REACT, || !sc.read("kludge.pid").is_empty());
        let in_tab: Vec<_> = of_session(sc, "work")
            .into_iter()
            .filter(|x| x.tab == debug.tab)
            .collect();
        assert_eq!(in_tab.len(), 1, "more than Kludge in the debug tab: {}", sc.ls());
        let calls = sc.calls("kludge");
        let debugs: Vec<_> = calls.iter().filter(|c| c.first().map(String::as_str) == Some("debug")).collect();
        assert!(
            debugs.first().is_some_and(|c| c.last().map(String::as_str) == Some("--stop")),
            "no `kludge debug … --stop` first: {calls:?}"
        );
        assert!(
            debugs.iter().any(|c| c.get(1..3) == Some(&["--project".to_string(), "shop".to_string()][..])
                && !c.contains(&"--stop".to_string())),
            "no `kludge debug --project shop`: {calls:?}"
        );
    }
}

scenario! {
    /// 3.53.0: `Ctrl+k` on a one-tab Debug's row stops it through
    /// `kludge debug --project shop … --stop`, says so, and its tab goes;
    /// `Shift+Enter` while it runs goes to that tab and opens no second.
    fn a_one_tab_debug_is_found_again_and_stopped_through_kludge(sc) {
        sc.start_ply();
        sc.shop("test:\n\t@echo ok\n");
        kludge(sc, "8.20.1");
        let _w = Window::open(sc, "work");
        let mut p = sc.panel();
        run_row(&mut p);
        debug_key(&mut p);
        pane_titled(sc, &mut p, "debug - shop");
        p.wait("the panel to hand off to Ply", |s| !s.visible);
        wait_for("Kludge's pane to start", REACT, || !sc.read("kludge.pid").is_empty());
        // Debug again, from the user's first tab: its tab, no second one.
        let first = of_session(sc, "work")[0].id;
        sc.ply(&["focus-pane", &first.to_string(), "--no-window"]);
        assert!(!titled(sc, "debug - shop")[0].tab_active, "{}", sc.ls());
        run_row(&mut p);
        p.wait_text("in Kludge");
        debug_key(&mut p);
        // Handed to Ply (the panel hides): its tab in front, no second.
        p.wait("the panel to hand off to Ply", |s| !s.visible);
        let debug = titled(sc, "debug - shop");
        assert_eq!(debug.len(), 1, "a second debug tab: {}", sc.ls());
        assert!(debug[0].tab_active, "not taken to its tab: {}", sc.ls());
        // Ctrl+k: through Kludge.
        let stops = |sc: &Sc| sc.calls("kludge").iter().filter(|c| c.contains(&"--stop".to_string())).count();
        let before = stops(sc);
        run_row(&mut p);
        p.ctrl(Key::K);
        p.wait_said("stopped - every app down");
        assert_eq!(stops(sc), before + 1, "{:?}", sc.calls("kludge"));
        wait_for("Kludge's tab to go", REACT, || {
            p.frame();
            titled(sc, "debug - shop").is_empty()
        });
    }
}

scenario! {
    /// 3.53.0: Kludge older than 8.19.1 has no one tab: the Debug goes
    /// the two-pane way and the footer says why, naming both versions;
    /// Kludge is never asked `debug --project`.
    fn an_older_kludge_falls_back_and_the_footer_says_why(sc) {
        sc.start_ply();
        sc.shop("test:\n\t@echo ok\n");
        kludge(sc, "8.18.0");
        let mut p = sc.panel();
        run_row(&mut p);
        debug_key(&mut p);
        p.wait_said("Kludge 8.19.1 debugs in one tab (this is 8.18.0)");
        let calls = sc.calls("kludge");
        assert!(
            !calls.iter().any(|c| c.contains(&"--project".to_string())),
            "an older Kludge was asked debug --project: {calls:?}"
        );
    }
}

scenario! {
    /// 3.54.0: with no Ply window open, a Debug's one tab goes to the
    /// session `issei`.
    fn with_no_window_open_the_debug_tab_goes_to_session_issei(sc) {
        sc.start_ply();
        sc.shop("test:\n\t@echo ok\n");
        kludge(sc, "8.20.1");
        let mut p = sc.panel();
        run_row(&mut p);
        debug_key(&mut p);
        let debug = pane_titled(sc, &mut p, "debug - shop");
        assert_eq!(debug.session, "issei", "{}", sc.ls());
        tab_named(sc, &debug, "debug - shop");
    }
}
