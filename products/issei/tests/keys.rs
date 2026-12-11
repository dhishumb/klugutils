//! The key tables against the real seven tabs (7.2.0): every state's
//! status bar is one row at every width, pages every key with `F2` and
//! keeps `? keys`; every key a state's table lists is one its view
//! answers, and every key its view answers is in its table (or is the
//! nav vocabulary); the `?` overlay opens on the state it was asked
//! from. On the work-shaped fixture store (`tests/common`), never a
//! real one.

mod common;

use std::collections::BTreeSet;

use common::*;
use crossterm::event::KeyCode;
use issei::{
    tui::{KeyOutcome, UiEvent, keys, keys::Table},
    work::find::Found,
};

/// One step on the way to a state: a key by its table name, or a
/// change to the workspace a key cannot make in a test.
#[derive(Clone, Copy)]
enum Step {
    K(&'static str),
    /// Select this project (and wait for its launch configs).
    Select(&'static str),
    /// Jira answered the stories list's own search with one issue.
    Mine,
}

use Step::*;

/// Every state the tests reach: its `here` and the way there from a
/// fresh app.
const STATES: &[(&str, &[Step])] = &[
    ("projects › list", &[K("1")]),
    ("projects › filter", &[K("1"), K("/")]),
    ("projects › app", &[K("1"), K("l")]),
    ("projects › debug setup", &[K("1"), K("l"), K("Down")]),
    (
        "projects › gitops",
        &[K("1"), K("l"), K("Down"), K("Down"), K("Down")],
    ),
    (
        "projects › env",
        &[K("1"), K("l"), K("Down"), K("Down"), K("Down"), K("Down")],
    ),
    ("projects › app fields", &[K("1"), K("Enter"), K("e")]),
    ("run › profiles", &[K("2")]),
    ("run › profile env", &[K("2"), K("l")]),
    ("run › profile app", &[K("2"), K("l"), K("Down")]),
    ("run › apps", &[K("2"), K("Tab")]),
    ("run › running", &[K("2"), K("Tab"), K("Tab")]),
    ("run › log", &[K("2"), K("Tab"), K("Tab"), K("l")]),
    (
        "run › log filter",
        &[K("2"), K("Tab"), K("Tab"), K("l"), K("/")],
    ),
    ("env › projects", &[K("3")]),
    ("env › app row", &[K("3"), K("Right")]),
    ("env › store grid", &[K("3"), K("Enter")]),
    ("env › filter", &[K("3"), K("Enter"), K("/")]),
    ("env › editing", &[K("3"), K("Enter"), K("Enter")]),
    ("env › grid", &[Select("legacy-tool"), K("3"), K("Enter")]),
    ("env › master", &[K("3"), K("m")]),
    ("env › master values", &[K("3"), K("m"), K("Enter")]),
    ("env › master filter", &[K("3"), K("m"), K("/")]),
    ("env › lint", &[K("3"), K("!")]),
    ("stories › list", &[K("4")]),
    ("stories › your Jira", &[Mine, K("4"), K("Down")]),
    ("stories › story", &[K("4"), K("Enter")]),
    ("stories › story text", &[K("4"), K("Enter"), K("e")]),
    ("stories › agent", &[K("4"), K("Enter"), K("Tab")]),
    (
        "stories › agent typing",
        &[K("4"), K("Enter"), K("Tab"), K("i")],
    ),
    ("settings › list", &[K("5")]),
    ("store › tables", &[K("6")]),
    (
        "store › rows",
        &[K("6"), K("Down"), K("Down"), K("Down"), K("Enter")],
    ),
    (
        "store › row",
        &[
            K("6"),
            K("Down"),
            K("Down"),
            K("Down"),
            K("Enter"),
            K("Enter"),
        ],
    ),
    ("logs › log", &[K("7")]),
    ("logs › filter", &[K("7"), K("/")]),
    ("popup › help", &[K("1"), K("?")]),
    ("popup › confirm", &[K("1"), K("d")]),
    ("popup › prompt", &[K("4"), K("a")]),
    ("popup › pick some", &[K("4"), K("Enter"), K("p")]),
    ("popup › pick one", &[K("2"), K("Tab"), K("p")]),
    ("popup › browse", &[K("1"), K("a")]),
    ("popup › browse filter", &[K("1"), K("a"), K("/")]),
];

/// Keys no test here presses: they reach the user's clipboard (`y`,
/// `c`, `C`), their home folder (`~` in the folder picker) or add a
/// project from it (`s`, `.` there).
fn skipped(here: &str, key: &str) -> bool {
    ["y", "c", "C"].contains(&key)
        || here.starts_with("popup › browse") && ["~", "s", "."].contains(&key)
}

fn go(t: &Template, steps: &[Step]) -> Harness {
    let mut h = t.harness();
    for s in steps {
        match *s {
            K(name) => {
                h.app.handle(UiEvent::Key(keys::event(name).unwrap()));
                h.step();
            }
            Select(slug) => h.select(slug),
            Mine => h.ws.borrow_mut().got_mine(&Ok(vec![Found {
                key: "PAY-7".into(),
                summary: "Refund a captured payment".into(),
                url: "https://jira.example/browse/PAY-7".into(),
                ..Default::default()
            }])),
        }
    }
    h
}

/// The table of the view in front.
fn front(h: &mut Harness) -> &'static Table {
    h.app.front_mut().unwrap().keys()
}

fn reach(t: &Template, here: &str, steps: &[Step]) -> Harness {
    let mut h = go(t, steps);
    assert_eq!(h.app.here(), here, "the way to {here}");
    assert_eq!(front(&mut h).here, here);
    h
}

#[test]
fn every_state_is_reached_and_every_table_is_a_state_or_listed() {
    let t = Template::new();
    let reached: BTreeSet<&str> = STATES.iter().map(|(here, _)| *here).collect();
    for (here, steps) in STATES {
        reach(&t, here, steps);
    }
    // Tables no fixture state shows (a plan needs a pick-up with a
    // repo; the onboarding steps need a draft): their keys are checked
    // by the views' own tests, and they are in the registry.
    let elsewhere = [
        "stories › agent plan",
        "stories › plan text",
        "popup › pick a file",
    ];
    for table in keys::all() {
        assert!(
            reached.contains(table.here)
                || elsewhere.contains(&table.here)
                || table.here.starts_with("popup › onboard"),
            "{} is no state of the tests",
            table.here
        );
    }
}

/// The status bar's pieces at `width`, page after page (`F2`): each one
/// line no wider than `width`, `? keys` on every page, every piece a
/// whole entry of the state's table or the bar's own; every entry on
/// some page.
fn check_bar(h: &mut Harness, here: &str, width: u16, bad: &mut Vec<String>) {
    let table = front(h);
    let texts: Vec<String> = table.hints().iter().map(|e| e.text()).collect();
    let mut seen = BTreeSet::new();
    let mut lines = Vec::new();
    for _ in 0..40 {
        let line = h.app.status_line(width);
        if line.contains('\n') || line.chars().count() > width as usize {
            bad.push(format!("{here} at {width}: not one row: {line:?}"));
        }
        if !line.contains("? keys") {
            bad.push(format!("{here} at {width}: no `? keys`: {line:?}"));
        }
        for piece in line.split("  ").map(str::trim).filter(|p| !p.is_empty()) {
            let own = piece.starts_with("...") || piece == "F2 more" || piece == "? keys";
            if !own && !texts.iter().any(|t| t == piece) {
                bad.push(format!(
                    "{here} at {width}: `{piece}` is no whole entry: {line:?}"
                ));
            }
            seen.insert(piece.to_string());
        }
        lines.push(line);
        h.app
            .handle(UiEvent::Key(keys::event(keys::PAGE_KEY).unwrap()));
    }
    for t in &texts {
        if !seen.contains(t) {
            bad.push(format!("{here} at {width}: `{t}` on no page"));
        }
    }
}

#[test]
fn the_status_bar_is_one_row_with_every_key_on_some_page() {
    let t = Template::new();
    let mut bad = Vec::new();
    for (here, steps) in STATES {
        let mut h = reach(&t, here, steps);
        for w in [40, 60, 80, 120, 200] {
            check_bar(&mut h, here, w, &mut bad);
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// The text a state's status bar shows at 80 and 120 columns, first
/// page; with `ISSEI_RENDER_DIR` set it is written there as
/// `status-bars.txt` for review.
#[test]
fn status_bar_pictures() {
    let t = Template::new();
    let mut out = String::new();
    for (here, steps) in STATES {
        let h = reach(&t, here, steps);
        for w in [80u16, 120] {
            out.push_str(&format!("{here} @{w}\n{}\n", h.app.status_line(w)));
        }
    }
    if let Some(dir) = std::env::var_os("ISSEI_RENDER_DIR") {
        let dir = std::path::Path::new(&dir);
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("status-bars.txt"), out).unwrap();
    }
}

/// Every key a test may press in a state: the printable ASCII, the
/// named keys and the function keys, and the state's own table.
fn candidates(table: &Table) -> BTreeSet<String> {
    let mut out: BTreeSet<String> = (0x21u8..0x7f).map(|b| (b as char).to_string()).collect();
    for n in [
        "Space",
        "Enter",
        "Esc",
        "Tab",
        "S-Tab",
        "Backspace",
        "Delete",
        "Up",
        "Down",
        "Left",
        "Right",
        "Home",
        "End",
        "PgUp",
        "PgDn",
    ] {
        out.insert(n.to_string());
    }
    for n in 1..=12 {
        out.insert(format!("F{n}"));
    }
    out.extend(keys::expanded(table));
    out
}

/// The tables and the dispatch agree in every state whose `here`
/// starts with `tab`: a key the table lists is not passed on; a key the
/// view takes is in the table or is the nav vocabulary. A text field
/// and a popup take every key, so there only the first half holds.
/// Each key is pressed on a fresh app in that state (the view's own
/// `on_key`: no message is handled, no suspend job run); the answer is
/// one list of every disagreement.
fn agree(tab: &str) {
    let t = Template::new();
    let mut bad = Vec::new();
    let mut pressed = 0;
    for (here, steps) in STATES.iter().filter(|(here, _)| here.starts_with(tab)) {
        let mut h = reach(&t, here, steps);
        let table = front(&mut h);
        let forward_only = table.typing() || h.app.overlay_count() > 0;
        for name in candidates(table) {
            if skipped(here, &name) {
                continue;
            }
            let listed = keys::covers(table, &name);
            if forward_only && !listed {
                continue;
            }
            let ev = keys::event(&name).unwrap();
            let out = h.app.front_mut().unwrap().on_key(ev);
            pressed += 1;
            let passed = matches!(out, KeyOutcome::Pass);
            drop(out);
            // Back (`h` / Left) with nothing to the left is passed on
            // by rule, for the pane around it to take.
            let back = ["h", "Left"].contains(&name.as_str());
            if listed && passed && !back {
                bad.push(format!("{here}: `{name}` is listed but passed on"));
            }
            if !listed && !passed && !keys::NAV_KEYS.contains(&name.as_str()) {
                bad.push(format!("{here}: `{name}` is taken but not listed"));
            }
            if !passed {
                h = reach(&t, here, steps);
            }
        }
    }
    assert!(pressed > 20, "{tab}: {pressed} keys pressed");
    assert!(
        bad.is_empty(),
        "{} disagreements:\n{}",
        bad.len(),
        bad.join("\n")
    );
}

#[test]
fn projects_tables_and_dispatch_agree() {
    agree("projects ›");
}

#[test]
fn run_tables_and_dispatch_agree() {
    agree("run ›");
}

#[test]
fn env_tables_and_dispatch_agree() {
    agree("env ›");
}

#[test]
fn stories_tables_and_dispatch_agree() {
    agree("stories ›");
}

#[test]
fn settings_store_logs_tables_and_dispatch_agree() {
    agree("settings ›");
    agree("store ›");
    agree("logs ›");
}

#[test]
fn popup_tables_and_dispatch_agree() {
    agree("popup ›");
}

/// `?` from every state opens the overlay on that state's topic, named
/// "Here: <tab › state>", first in the list.
#[test]
fn the_overlay_opens_on_here_from_every_state() {
    let t = Template::new();
    let help = keys::help();
    for (here, steps) in STATES {
        if here.starts_with("popup ›") || keys::all().iter().any(|t| t.here == *here && t.typing())
        {
            continue;
        }
        let mut h = reach(&t, here, steps);
        if h.app.overlay_count() > 0 {
            // A popup (a store row) takes `?` like any key.
            continue;
        }
        h.app.handle(UiEvent::Key(keys::event("?").unwrap()));
        assert_eq!(h.app.here(), "popup › help", "{here}");
        let nav = klug_help::HelpNav::new(Some(here));
        let first = &nav.visible(&help).topics[0];
        assert!(
            first.here && first.title == format!("Here: {here}"),
            "{here}"
        );
        // The topics column is 30 wide: the start of the title.
        let s = h.screen(120, 40);
        let shown: String = format!("Here: {here}").chars().take(20).collect();
        assert!(s.contains(&shown), "{here}:\n{s}");
        h.code(KeyCode::Esc);
        assert_eq!(h.app.overlay_count(), 0, "Esc closes the help: {here}");
        // (The stories tab's first draw asks Jira for your issues again,
        // and the fixture has no Jira: the one Jira row is gone.)
        if *here != "stories › your Jira" {
            assert_eq!(h.app.here(), *here, "Esc closes back onto {here}");
        }
    }
}

/// The seven tabs and the overlay drawn at 80×24 and 120×40: the tab
/// bar, the body and the one-row status bar; with `ISSEI_RENDER_DIR`
/// set each picture is written there.
#[test]
fn tab_and_overlay_pictures() {
    let t = Template::new();
    let mut h = t.harness();
    for (w, ht) in [(80u16, 24u16), (120, 40)] {
        for tab in 1..=7 {
            h.key(char::from(b'0' + tab));
            let s = h.screen(w, ht);
            let bar = s.lines().last().unwrap();
            assert!(bar.trim_end().ends_with("? keys"), "tab {tab} at {w}:\n{s}");
            dump(&format!("tab{tab}-{w}x{ht}.txt"), &s);
        }
        h.key('3');
        h.key('?');
        let s = h.screen(w, ht);
        assert!(s.contains("Here: env › projects"), "{s}");
        dump(&format!("help-{w}x{ht}.txt"), &s);
        for c in "secret".chars() {
            h.key(c);
        }
        let s = h.screen(w, ht);
        assert!(s.contains("filter: secret_"), "{s}");
        dump(&format!("help-filtered-{w}x{ht}.txt"), &s);
        h.code(KeyCode::Esc);
        h.code(KeyCode::Esc);
        assert_eq!(h.app.here(), "env › projects");
    }
}

fn dump(name: &str, s: &str) {
    if let Some(dir) = std::env::var_os("ISSEI_RENDER_DIR") {
        let dir = std::path::Path::new(&dir);
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(name), format!("{s}\n")).unwrap();
    }
}
