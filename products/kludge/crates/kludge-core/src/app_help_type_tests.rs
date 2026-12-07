//! The `?` modal's **Type** category (docs/plans/help-across-products.md):
//! what you can type into - the palette, the chat and its `!` commands,
//! the workspace search, `/` in the help - right after Here and before
//! every key table, its rows taken from the shell's own tables
//! (`global_help::TYPE_ROWS`). Also the plain-text picture of the modal
//! (`KLUG_HELP_PICTURES`).
use super::test_support::*;
use super::*;
use crate::global_help as g;

fn app_with_help(name: &str) -> (App, std::path::PathBuf) {
    let dir = crate::search::test_dir(name);
    let mut app = test_app(test_services(), dir.clone());
    app.open_help();
    (app, dir)
}

/// The key of `table`'s row whose short form is `short`.
fn key_of(table: &kludge_tab_api::HelpTable, short: &str) -> &'static str {
    table
        .keys
        .iter()
        .find(|(_, s, _)| *s == short)
        .map(|(k, ..)| *k)
        .unwrap_or_else(|| panic!("{}: no row `{short}`", table.title))
}

fn type_keys(app: &mut App) -> Vec<String> {
    let help = app.help.as_mut().unwrap();
    assert!(help.select_category(g::TYPE_TITLE));
    help.shown().into_iter().map(|(_, k, _)| k).collect()
}

fn type_text(app: &mut App, text: &str) {
    for c in text.chars() {
        press(app, KeyCode::Char(c), KeyModifiers::NONE);
    }
}

/// Opening `?` selects Here; Type is the next category, ahead of the
/// tab's most used keys and every global and tab table.
#[test]
fn type_comes_right_after_here_and_before_every_key_table() {
    let (app, dir) = app_with_help("help-type-order");
    let help = app.help.as_ref().unwrap();
    assert!(
        help.categories[0].starts_with("Here"),
        "{:?}",
        help.categories
    );
    assert_eq!(help.category, 0, "Here is selected on open");
    assert_eq!(help.categories[1], g::TYPE_TITLE);
    let type_at = 1;
    for t in g::tables() {
        let at = help.categories.iter().position(|c| c == t.title);
        assert!(at.is_some_and(|i| i > type_at), "{} after Type", t.title);
    }
    let tab = app.tabs[app.active].name();
    let most = help
        .categories
        .iter()
        .position(|c| *c == format!("{tab} - most used"));
    assert!(most.is_some_and(|i| i > type_at), "{:?}", help.categories);
    for s in app.tabs[app.active].help_sections() {
        let at = help.categories.iter().position(|c| c == s.title);
        assert!(at.is_some_and(|i| i > type_at), "{} after Type", s.title);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Every Type row is a row of its table (none dropped by a renamed key);
/// they hold the palette's chord, the chat input's, the workspace
/// search's and the help's own `/`, and `!help` - while every `!`
/// command is in the help's chat-commands category.
#[test]
fn type_rows_cover_the_palette_chat_and_search_chords() {
    let (mut app, dir) = app_with_help("help-type-rows");
    assert_eq!(g::type_section().bindings.len(), g::TYPE_ROWS.len());
    let keys = type_keys(&mut app);
    for want in [
        key_of(&g::GLOBAL, "palette"),
        key_of(&g::GLOBAL, "focus chat"),
        key_of(&g::GLOBAL, "search text"),
        key_of(&g::SEARCH, "open: Files"),
        key_of(&g::SEARCH, "open: Text"),
        key_of(&g::HELP_MODAL, "search"),
        "!help",
    ] {
        assert!(
            keys.iter().any(|k| k == want),
            "{want} not in Type: {keys:?}"
        );
    }
    let help = app.help.as_mut().unwrap();
    assert!(help.select_category(crate::chat::CHAT_COMMANDS.title));
    let listed: Vec<String> = help.shown().into_iter().map(|(_, k, _)| k).collect();
    for (k, ..) in crate::chat::CHAT_COMMANDS.keys {
        assert!(listed.iter().any(|l| l == k), "{k} not in the help");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The global keys name the leader once (`Space ... the leader`).
#[test]
fn the_global_keys_name_the_leader_once() {
    let leader: Vec<_> = g::GLOBAL
        .keys
        .iter()
        .filter(|(_, s, _)| *s == "leader")
        .collect();
    assert_eq!(leader.len(), 1, "{leader:?}");
    assert_eq!(leader[0].0, "Space");
}

/// `/` then a word, through the modal's own key handling: "palette" and
/// "command" find Type rows, a second word narrows, nonsense leaves
/// nothing.
#[test]
fn the_filter_finds_the_type_rows() {
    let (mut app, dir) = app_with_help("help-type-filter");
    press(&mut app, KeyCode::Char('/'), KeyModifiers::NONE);
    type_text(&mut app, "palette");
    let hits = app.help.as_mut().unwrap().shown();
    assert!(
        hits.iter().any(|(c, k, _)| c == g::TYPE_TITLE && k == "F4"),
        "{hits:?}"
    );
    let palette = hits.len();

    // A second word narrows further.
    type_text(&mut app, " cross");
    let narrowed = app.help.as_mut().unwrap().shown();
    assert!(
        !narrowed.is_empty() && narrowed.len() < palette,
        "{narrowed:?}"
    );
    assert!(
        narrowed
            .iter()
            .any(|(c, k, _)| c == g::TYPE_TITLE && k == "F4")
    );

    // Esc clears the query (and stays open); then "command".
    press(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    assert!(app.help.is_some());
    press(&mut app, KeyCode::Char('/'), KeyModifiers::NONE);
    type_text(&mut app, "command");
    let hits = app.help.as_mut().unwrap().shown();
    let type_hits: Vec<&String> = hits
        .iter()
        .filter(|(c, ..)| c == g::TYPE_TITLE)
        .map(|(_, k, _)| k)
        .collect();
    assert!(type_hits.iter().any(|k| *k == "F4"), "{hits:?}");
    assert!(type_hits.iter().any(|k| *k == "!help"), "{hits:?}");

    press(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    press(&mut app, KeyCode::Char('/'), KeyModifiers::NONE);
    type_text(&mut app, "zqxjvw");
    assert!(app.help.as_mut().unwrap().shown().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

fn screen(app: &mut App) -> String {
    let buf = snapshot(app, 120, 40);
    (0..buf.area.height)
        .map(|y| {
            let row: String = (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect();
            row.trim_end().to_string() + "\n"
        })
        .collect()
}

/// The modal as drawn (120x40): as opened (Here selected, Type next in
/// the sidebar), then on the Type category, then filtered by "palette".
/// Written to `$KLUG_HELP_PICTURES/kludge.txt` and `kludge-filtered.txt`
/// when that is set.
#[test]
fn help_picture() {
    let (mut app, dir) = app_with_help("help-type-picture");
    let opened = screen(&mut app);
    press(&mut app, KeyCode::Char('l'), KeyModifiers::NONE);
    assert_eq!(
        app.help.as_ref().map(|h| h.categories[h.category].clone()),
        Some(g::TYPE_TITLE.to_string())
    );
    let on_type = screen(&mut app);
    assert!(on_type.contains("!help"), "{on_type}");
    assert!(on_type.contains("F4"), "{on_type}");
    press(&mut app, KeyCode::Char('/'), KeyModifiers::NONE);
    type_text(&mut app, "palette");
    let filtered = screen(&mut app);
    assert!(filtered.contains("palette"), "{filtered}");
    if let Some(out) = std::env::var_os("KLUG_HELP_PICTURES") {
        let out = std::path::PathBuf::from(out);
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(
            out.join("kludge.txt"),
            format!("# ? as opened\n{opened}\n# l: the Type category\n{on_type}"),
        )
        .unwrap();
        std::fs::write(
            out.join("kludge-filtered.txt"),
            format!("# / palette\n{filtered}"),
        )
        .unwrap();
    }
    let _ = std::fs::remove_dir_all(&dir);
}
