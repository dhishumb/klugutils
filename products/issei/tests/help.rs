//! The `?` overlay in the one klugutils layout
//! (docs/plans/help-across-products.md): built from the key tables
//! (`tui::keys`), opened on the state it was asked from, on the real
//! seven tabs, by topic and filtered as you type.

use std::path::Path;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use issei::{
    config::Config,
    db::Db,
    detect,
    model::Story,
    tui::{
        App, EventBus, Theme, UiEvent, View, host,
        keys::{self, SHARED, TYPED},
        msg::Msg,
        widgets,
        workspace::Workspace,
    },
};
use klug_help::{Line, Section, expand_keys};
use ratatui::{Terminal, backend::TestBackend};

/// The app with its seven tabs over a store holding node-single and one
/// story.
fn app() -> (tempfile::TempDir, App<Msg>, issei::tui::workspace::Shared) {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(dir.path()).unwrap();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/node-single");
    let draft = detect::scan(&fixture, &Config::default()).unwrap();
    issei::onboard::onboard(&db, draft).unwrap();
    db.insert_story(&mut Story::new("PAY-1")).unwrap();
    let ws = Workspace::with_db(db).unwrap().shared();
    let bus: EventBus<Msg> = EventBus::new();
    let tx = bus.sender();
    let mut app = App::new(bus, Theme::default());
    host::push_tabs(&mut app, &ws, &tx);
    (dir, app, ws)
}

fn press(app: &mut App<Msg>, code: KeyCode) {
    app.handle(UiEvent::Key(KeyEvent::new(code, KeyModifiers::NONE)));
}

fn type_str(app: &mut App<Msg>, s: &str) {
    for c in s.chars() {
        press(app, KeyCode::Char(c));
    }
}

fn screen(app: &mut App<Msg>, w: u16, h: u16) -> Vec<Vec<String>> {
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(|f| app.render(f)).unwrap();
    let buf = term.backend().buffer();
    (0..h)
        .map(|y| (0..w).map(|x| buf[(x, y)].symbol().to_string()).collect())
        .collect()
}

/// The help box as drawn on the app's screen, cut out of it.
fn help_box(app: &mut App<Msg>, w: u16, h: u16) -> String {
    let cells = screen(app, w, h);
    let row = |y: usize, a: usize, b: usize| cells[y][a..b].concat();
    let (y0, x0) = (0..cells.len())
        .find_map(|y| {
            (0..cells[y].len().saturating_sub(6))
                .find(|&x| cells[y][x] == "┌" && row(y, x + 1, x + 7) == " keys:")
                .map(|x| (y, x))
        })
        .unwrap_or_else(|| {
            panic!(
                "no help box on screen:\n{}",
                cells
                    .iter()
                    .map(|r| r.concat())
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        });
    let x1 = (x0..cells[y0].len())
        .find(|&x| cells[y0][x] == "┐")
        .unwrap();
    let y1 = (y0 + 1..cells.len())
        .find(|&y| cells[y][x0] == "└")
        .unwrap();
    (y0..=y1)
        .map(|y| row(y, x0, x1 + 1).trim_end().to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

/// What `?` shows comes out in `Section::ORDER`, Type first.
#[test]
fn help_sections_come_in_the_shared_order() {
    let (_d, app, _ws) = app();
    assert_eq!(app.view_count(), 7);
    let h = app.help();
    assert_eq!(h.sections(), Section::ORDER.to_vec());
    assert_eq!(h.lines()[0], Line::Heading("Type".into()));
    let rows = h.rows();
    assert!(rows.windows(2).all(|w| w[0].section <= w[1].section));
    assert_eq!(h.title(Section::Shared), "Shared keys");
    assert_eq!(h.title(Section::Product), "Issei keys");
}

/// Every key of the shell's table and every row of every state's table
/// is in it, the row under its state's topic with its own text; and
/// each tab's view names a table of the registry.
#[test]
fn help_covers_every_shared_key_and_every_table_row() {
    let (_d, mut app, ws) = app();
    let h = app.help();
    for k in SHARED {
        for key in expand_keys(k.keys) {
            assert!(h.covers(&key), "shared key {key}");
        }
    }
    let mut rows = 0;
    for t in keys::all() {
        let topic = h.topic_rows(t.here);
        for r in t.rows() {
            assert!(
                topic
                    .iter()
                    .any(|x| x.section == Section::Product && x.keys == r.keys && x.what == r.full),
                "{}: {} {}",
                t.here,
                r.keys,
                r.full
            );
            rows += 1;
        }
    }
    assert!(rows > 150, "the tables hold {rows} rows");
    let here: Vec<&str> = keys::all().iter().map(|t| t.here).collect();
    for focus in [true, false] {
        ws.borrow_mut().wside.focus = focus;
        for i in 0..app.view_count() {
            app.select(i);
            let at = app.here();
            assert!(here.contains(&at), "tab {}: {at}", i + 1);
        }
    }
}

/// The Type section's rows name tabs that exist, and every tab with a
/// text field has some.
#[test]
fn typed_rows_belong_to_real_tabs() {
    let (_d, app, _ws) = app();
    let titles: Vec<String> = (0..app.view_count())
        .map(|i| app.view(i).unwrap().title().to_string())
        .collect();
    for t in TYPED {
        assert!(
            t.tab == "popup" || titles.iter().any(|x| x == t.tab),
            "{} in {titles:?}",
            t.tab
        );
    }
    for title in ["projects", "run", "env", "stories", "logs"] {
        assert!(TYPED.iter().any(|t| t.tab == title), "{title}");
    }
}

/// Typing into the open help filters every topic at once, each hit with
/// its topic; a second word narrows; nonsense leaves nothing; Esc
/// clears, then closes. Through the app's own key path and the box it
/// draws.
#[test]
fn typing_filters_the_open_help() {
    let (_d, mut app, _ws) = app();
    app.select(1);
    press(&mut app, KeyCode::Char('?'));
    let all = help_box(&mut app, 110, 50);
    assert!(all.contains("Here: run"), "{all}");
    assert!(all.contains("Shared"), "{all}");

    type_str(&mut app, "tab");
    let one = help_box(&mut app, 110, 50);
    assert!(one.contains("filter: tab_"), "{one}");
    assert!(one.contains("1-7") && one.contains("[, ]"), "{one}");
    assert!(one.contains("Shared"), "the hit's topic: {one}");
    assert!(!one.contains("ctrl+c"), "{one}");
    type_str(&mut app, " next");
    let two = help_box(&mut app, 110, 50);
    assert!(two.contains("filter: tab next_"), "{two}");
    assert!(two.contains("[, ]") && !two.contains("1-7"), "{two}");

    press(&mut app, KeyCode::Esc);
    type_str(&mut app, "zzqx");
    let none = help_box(&mut app, 110, 50);
    assert!(none.contains("nothing matches `zzqx`"), "{none}");

    // The same filter, row by row, on the widget the app opens.
    let mut w = widgets::Help::open("keys: run", "run › apps");
    let rows = |w: &widgets::Help| w.visible().rows.len();
    let n_topic = rows(&w);
    for c in "tab".chars() {
        View::<Msg>::on_key(&mut w, KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
    let n_one = rows(&w);
    for c in " next".chars() {
        View::<Msg>::on_key(&mut w, KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
    let n_two = rows(&w);
    assert!(
        n_one > n_two && n_two >= 1 && n_topic >= 1,
        "{n_topic} {n_one} {n_two}"
    );

    // Esc clears, Esc closes; the tab keys work again.
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.overlay_count(), 0);
    press(&mut app, KeyCode::Char('3'));
    assert_eq!(app.active(), 2);
}

/// Left / Right / Tab move by topic in the open help; the Here topic is
/// the first, the detail line under the rows is the selected row's full
/// text.
#[test]
fn the_help_moves_by_topic() {
    let (_d, mut app, _ws) = app();
    app.select(3);
    press(&mut app, KeyCode::Char('?'));
    let first = help_box(&mut app, 110, 50);
    assert!(first.contains("Here: stories › list"), "{first}");
    let topics = app.help().topics(Some("stories › list"));
    press(&mut app, KeyCode::Right);
    let second = help_box(&mut app, 110, 50);
    assert_ne!(first, second);
    press(&mut app, KeyCode::Left);
    assert_eq!(help_box(&mut app, 110, 50), first);
    press(&mut app, KeyCode::Tab);
    assert_eq!(help_box(&mut app, 110, 50), second);
    assert!(topics.len() > 30, "{} topics", topics.len());
    // The detail line: the first row's keys and full text.
    let row = &app.help().topic_rows("stories › list")[0].clone();
    press(&mut app, KeyCode::BackTab);
    let s = help_box(&mut app, 110, 50);
    let detail: String = format!("{}: {}", row.keys, row.what)
        .chars()
        .take(40)
        .collect();
    assert!(s.contains(&detail), "{detail}\n{s}");
}

/// The plain-text picture of the help on the stories tab, as the app draws
/// it; with `KLUG_HELP_PICTURES` set it is written there for review, with
/// one filtered picture.
#[test]
fn help_picture() {
    let (_d, mut app, _ws) = app();
    app.select(3);
    press(&mut app, KeyCode::Char('?'));
    let full = help_box(&mut app, 110, 50);
    assert!(full.contains("Here: stories › list"), "{full}");
    assert!(full.contains("Type"), "{full}");
    assert!(full.contains("Shared"), "{full}");
    type_str(&mut app, "story");
    let filtered = help_box(&mut app, 110, 50);
    assert!(filtered.contains("filter: story_"), "{filtered}");
    if let Some(dir) = std::env::var_os("KLUG_HELP_PICTURES") {
        let dir = Path::new(&dir);
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("issei.txt"), format!("{full}\n")).unwrap();
        std::fs::write(dir.join("issei-filtered.txt"), format!("{filtered}\n")).unwrap();
    }
}
