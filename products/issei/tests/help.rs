//! The `?` overlay in the one klugutils layout
//! (docs/plans/help-across-products.md): built from the shell's key table
//! and each tab's `hints()`, on the real seven tabs, filtered as you type.

use std::path::Path;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use issei::{
    config::Config,
    db::Db,
    detect,
    model::Story,
    tui::{
        App, EventBus, Theme, UiEvent, View, host,
        keys::{self, SHELL_KEYS, TYPED},
        msg::Msg,
        views::browse::BrowseView,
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

/// Every tab: what `?` shows comes out in `Section::ORDER`, Type first.
#[test]
fn help_sections_come_in_the_shared_order() {
    let (_d, mut app, _ws) = app();
    assert_eq!(app.view_count(), 7);
    for i in 0..app.view_count() {
        app.select(i);
        let h = app.help();
        assert_eq!(h.sections(), Section::ORDER.to_vec(), "tab {}", i + 1);
        assert_eq!(h.lines()[0], Line::Heading("Type".into()), "tab {}", i + 1);
        let rows = h.rows();
        assert!(
            rows.windows(2).all(|w| w[0].section <= w[1].section),
            "tab {}",
            i + 1
        );
        assert_eq!(h.title(Section::Shared), "Shared keys");
        assert_eq!(h.title(Section::Product), "Issei keys");
    }
}

/// Every tab: every key of the shell's table and every `hints()` entry of
/// the tab the help was opened from is in it, the hint under the tab's
/// group with its own text.
#[test]
fn help_covers_every_shell_key_and_every_hint_of_the_tab() {
    let (_d, mut app, ws) = app();
    let mut variants = 0;
    for focus in [true, false] {
        ws.borrow_mut().wside.focus = focus;
        for i in 0..app.view_count() {
            app.select(i);
            let h = app.help();
            for k in SHELL_KEYS {
                for key in expand_keys(k.keys) {
                    assert!(h.covers(&key), "tab {}: shell key {key}", i + 1);
                }
            }
            let view = app.view(i).unwrap();
            let group = keys::group(view.title());
            for (k, what) in view.hints() {
                for key in expand_keys(&keys::hint_keys(k)) {
                    assert!(h.covers(&key), "tab {}: hint key {key}", i + 1);
                }
                if k != "?" {
                    assert!(
                        h.rows().iter().any(|r| r.section == Section::Product
                            && r.group == group
                            && r.what == what),
                        "tab {}: {k} {what}",
                        i + 1
                    );
                }
                variants += 1;
            }
        }
    }
    assert!(variants > 40, "the tabs gave {variants} hints");
}

/// The Type section names only views that exist.
#[test]
fn typed_rows_belong_to_real_views() {
    let (_d, app, ws) = app();
    let bus: EventBus<Msg> = EventBus::new();
    let browse = BrowseView::new(ws.clone(), bus.sender());
    let mut titles: Vec<String> = (0..app.view_count())
        .map(|i| app.view(i).unwrap().title().to_string())
        .collect();
    titles.push(browse.title().to_string());
    for t in TYPED {
        for on in t.on {
            assert!(titles.iter().any(|x| x == on), "{on} in {titles:?}");
        }
    }
    // Each tab's Type section has its own rows besides the help's own.
    for i in 0..app.view_count() {
        let title = app.view(i).unwrap().title();
        let own = TYPED.iter().filter(|t| t.on.contains(&title)).count();
        if ["projects", "run", "env", "stories", "settings"].contains(&title) {
            assert!(own > 0, "{title}");
        }
    }
}

/// Typing into the open help narrows it: one word keeps its rows, a
/// second narrows further, nonsense leaves nothing; Esc clears, then
/// closes. Through the app's own key path and the box it draws.
#[test]
fn typing_filters_the_open_help() {
    let (_d, mut app, _ws) = app();
    app.select(1);
    press(&mut app, KeyCode::Char('?'));
    let all = help_box(&mut app, 110, 70);
    assert!(
        all.contains("go to tab 1-9") && all.contains("quit"),
        "{all}"
    );

    type_str(&mut app, "tab");
    let one = help_box(&mut app, 110, 70);
    assert!(one.contains("filter: tab_"), "{one}");
    assert!(one.contains("go to tab 1-9"), "{one}");
    assert!(one.contains("next / previous tab"), "{one}");
    assert!(!one.contains("quit"), "{one}");
    type_str(&mut app, " next");
    let two = help_box(&mut app, 110, 70);
    assert!(two.contains("next / previous tab"), "{two}");
    assert!(!two.contains("go to tab 1-9"), "{two}");

    press(&mut app, KeyCode::Esc);
    type_str(&mut app, "zzqx");
    let none = help_box(&mut app, 110, 70);
    assert!(none.contains("nothing matches `zzqx`"), "{none}");

    // The same filter, row by row, on the widget the app opens.
    let mut w = widgets::Help::with("keys: env", app.help());
    let rows = |w: &widgets::Help| w.shown().rows().len();
    let n_all = rows(&w);
    for c in "tab".chars() {
        View::<Msg>::on_key(&mut w, KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
    let n_one = rows(&w);
    for c in " next".chars() {
        View::<Msg>::on_key(&mut w, KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
    let n_two = rows(&w);
    assert!(
        n_all > n_one && n_one > n_two && n_two >= 1,
        "{n_all} {n_one} {n_two}"
    );

    // Esc clears, Esc closes; the tab keys work again.
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Char('3'));
    assert_eq!(app.active(), 2);
}

/// The plain-text picture of the help on the stories tab, as the app draws
/// it; with `KLUG_HELP_PICTURES` set it is written there for review, with
/// one filtered picture.
#[test]
fn help_picture() {
    let (_d, mut app, _ws) = app();
    app.select(3);
    press(&mut app, KeyCode::Char('?'));
    let full = help_box(&mut app, 110, 70);
    assert!(full.contains("Type"), "{full}");
    assert!(full.contains("Shared keys"), "{full}");
    assert!(full.contains("Issei keys"), "{full}");
    assert!(full.contains("  Stories"), "{full}");
    let t = full.find("Type").unwrap();
    let s = full.find("Shared keys").unwrap();
    let p = full.find("Issei keys").unwrap();
    assert!(t < s && s < p, "{full}");
    type_str(&mut app, "story");
    let filtered = help_box(&mut app, 110, 70);
    assert!(filtered.contains("filter: story_"), "{filtered}");
    assert!(!filtered.contains("Shared keys"), "{filtered}");
    if let Some(dir) = std::env::var_os("KLUG_HELP_PICTURES") {
        let dir = Path::new(&dir);
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("issei.txt"), format!("{full}\n")).unwrap();
        std::fs::write(dir.join("issei-filtered.txt"), format!("{filtered}\n")).unwrap();
    }
}
