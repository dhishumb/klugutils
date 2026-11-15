//! The store tab driven headlessly: keys in, frames out.

use std::path::Path;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use issei::{
    config::Config,
    db::Db,
    detect,
    model::EnvName,
    tui::{
        EventBus, KeyOutcome, Theme, View,
        msg::Msg,
        views::store::StoreView,
        workspace::{Shared, Workspace},
    },
};
use ratatui::{Terminal, backend::TestBackend};

fn fixture(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn key(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
}

fn code(c: KeyCode) -> KeyEvent {
    KeyEvent::new(c, KeyModifiers::NONE)
}

/// A workspace with node-single onboarded and selected.
fn workspace() -> (tempfile::TempDir, Shared) {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(dir.path()).unwrap();
    let draft = detect::scan(&fixture("node-single"), &Config::default()).unwrap();
    issei::onboard::onboard(&db, draft).unwrap();
    let ws = Workspace::with_db(db).unwrap().shared();
    (dir, ws)
}

fn frame(view: &mut dyn View<Msg>, w: u16, h: u16) -> String {
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(|f| view.render(f, f.area(), &Theme::default()))
        .unwrap();
    let buf = term.backend().buffer();
    (0..h)
        .map(|y| {
            (0..w)
                .map(|x| buf[(x, y)].symbol().to_string())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn consumed(out: KeyOutcome<Msg>) -> bool {
    matches!(out, KeyOutcome::Consumed)
}

fn passed(out: KeyOutcome<Msg>) -> bool {
    matches!(out, KeyOutcome::Pass)
}

/// Enter on the rows: the popup for the row under the cursor.
fn open(v: &mut StoreView) -> Box<dyn View<Msg>> {
    match v.on_key(code(KeyCode::Enter)) {
        KeyOutcome::Overlay(o) => o,
        _ => panic!("Enter on a row opens a popup"),
    }
}

#[test]
fn store_view_lists_tables_walks_rows_and_masks_secrets() {
    let (_d, ws) = workspace();
    let app_id = ws.borrow().app().unwrap().id.unwrap();
    // API_KEY is marked secret by onboarding (the secret-key rule).
    assert!(
        ws.borrow()
            .db
            .env_set_value(app_id, EnvName::Dev, "API_KEY", "sk-123")
            .unwrap()
    );
    let bus: EventBus<Msg> = EventBus::new();
    let mut v = StoreView::new(ws.clone(), bus.sender());
    assert_eq!(v.title(), "store");

    let text = frame(&mut v, 160, 24);
    for t in ["settings", "projects", "apps", "env_vars", "story_turns"] {
        assert!(text.contains(t), "{t} listed: {text}");
    }
    assert!(text.contains("settings —"), "first table shown: {text}");

    // Digits, brackets, ? and q belong to the shell, on either pane;
    // so do h / Left / Esc on the tables list.
    for c in ['1', '9', '[', ']', '?', 'q', 'h'] {
        assert!(passed(v.on_key(key(c))), "{c} passes on the tables");
    }
    assert!(passed(v.on_key(code(KeyCode::Left))));
    assert!(passed(v.on_key(code(KeyCode::Esc))));

    // j j j: env_vars, and its rows follow at once.
    for _ in 0..3 {
        assert!(consumed(v.on_key(key('j'))));
    }
    let text = frame(&mut v, 160, 24);
    assert!(text.contains("env_vars —"), "{text}");
    assert!(text.contains("API_KEY"), "{text}");
    assert!(text.contains("********"), "secret masked: {text}");
    assert!(!text.contains("sk-123"), "secret not shown: {text}");

    // l: the keyboard goes to the rows; j moves the row cursor.
    assert!(consumed(v.on_key(key('l'))));
    assert!(passed(v.on_key(key('3'))), "digits pass on the rows too");
    assert!(passed(v.on_key(key('q'))));
    let mut first = open(&mut v);
    assert!(frame(first.as_mut(), 160, 40).contains("env_vars row 1 of"));
    assert!(consumed(v.on_key(key('j'))));
    let mut second = open(&mut v);
    let pop = frame(second.as_mut(), 160, 40);
    assert!(pop.contains("env_vars row 2 of"), "{pop}");
    assert!(pop.contains("key: "), "column: value lines: {pop}");
    assert!(matches!(
        second.on_key(code(KeyCode::Esc)),
        KeyOutcome::Close
    ));
    assert!(matches!(second.on_key(key('h')), KeyOutcome::Close));

    // Every env_vars popup masks the secret too.
    v.on_key(key('g'));
    for _ in 0..20 {
        let mut o = open(&mut v);
        assert!(!frame(o.as_mut(), 160, 40).contains("sk-123"));
        v.on_key(key('j'));
    }

    // h: back to the tables, where j moves the table again.
    assert!(consumed(v.on_key(key('h'))));
    assert!(passed(v.on_key(key('h'))), "on the tables h is the shell's");
    v.on_key(key('j'));
    let text = frame(&mut v, 160, 24);
    assert!(text.contains("runs —"), "{text}");
}

#[test]
fn store_view_reload_sees_new_rows() {
    let (_d, ws) = workspace();
    let bus: EventBus<Msg> = EventBus::new();
    let mut v = StoreView::new(ws.clone(), bus.sender());
    let before = frame(&mut v, 160, 24);
    ws.borrow().db.settings_set("zz_marker", "\"x\"").unwrap();
    assert!(!before.contains("zz_marker"));
    assert!(consumed(v.on_key(key('r'))));
    let after = frame(&mut v, 160, 24);
    assert!(after.contains("zz_marker"), "{after}");
}
