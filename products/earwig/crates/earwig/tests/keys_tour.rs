//! The window's keys, help, settings and `:` commands, driven headlessly
//! (egui_kittest; snapshots with wgpu): the gear and `?` at the right end
//! of the top strip and no menu bar, `⌘,` and `?`, the table keys, keys
//! never firing while a text box has the keyboard, Esc one thing per
//! press, `xx` and its setting, Settings changing one line of
//! `config.toml`, the hint row, and the command line.
//!
//! ```sh
//! cargo test -p earwig --test keys_tour -- --nocapture
//! ```
//!
//! Snapshots go to `$EARWIG_SHOTS_DIR`, else `target/keys-tour`. Each
//! test's `config.toml` is a file in its own scratch folder; nothing
//! reads or writes earwig's real folder.

mod support;

use std::path::{Path, PathBuf};

use earwig::app::tour::Shell;
use earwig_core::config;
use earwig_core::{Session, SessionExport};
use earwig_ui::keys::{Action, Outcome};
use earwig_ui::topbar::{HELP_TIP, SETTINGS_TIP};
use earwig_ui::{ListenerPicker, SessionView, Tab, keys};
use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, Theme, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

type H = Harness<'static, Shell>;

fn shots() -> PathBuf {
    let dir = std::env::var_os("EARWIG_SHOTS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/keys-tour"));
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

/// A scratch folder of this test's own.
fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("earwig-keys-tour-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn view(e: SessionExport) -> SessionView {
    SessionView::new(Session::open_export(e))
}

fn shell(sessions: Vec<SessionView>, cfg: Option<&Path>) -> Shell {
    let s = Shell::new(
        ListenerPicker::with_listeners(support::listeners()),
        support::full_caps(),
        sessions,
        0,
    );
    match cfg {
        Some(p) => s.with_config(p.to_path_buf()),
        None => s,
    }
}

fn harness(shell: Shell, size: Vec2, wgpu: bool) -> H {
    let b = Harness::builder()
        .with_size(size)
        .with_theme(Theme::Dark)
        .with_max_steps(16);
    let mut h = if wgpu {
        b.wgpu().build_eframe(move |_| shell)
    } else {
        b.build_eframe(move |_| shell)
    };
    h.run_ok();
    h
}

fn settle(h: &mut H) {
    h.run_ok();
    h.run_steps(2);
}

fn shot(h: &mut H, name: &str) -> PathBuf {
    settle(h);
    let img = h.render().expect("render with wgpu");
    let p = shots().join(format!("{name}.png"));
    img.save(&p).unwrap();
    println!("snapshot {}", p.display());
    p
}

/// Type `s` as the keyboard does (text events), a frame after each key.
fn typ(h: &mut H, s: &str) {
    for c in s.chars() {
        h.event(Event::Text(c.to_string()));
        h.run_steps(1);
    }
    settle(h);
}

fn press(h: &mut H, k: Key) {
    h.key_press(k);
    settle(h);
}

fn press_mod(h: &mut H, m: Modifiers, k: Key) {
    h.key_press_modifiers(m, k);
    settle(h);
}

fn has_label(h: &H, label: &str) -> bool {
    h.query_all_by_label(label).next().is_some()
}

fn has_label_containing(h: &H, part: &str) -> bool {
    h.query_all_by_label_contains(part).next().is_some()
}

fn traffic(h: &H) -> &earwig_ui::TableView<earwig_core::Flow> {
    h.state().sessions()[h.state().active()].traffic_table()
}

fn selected_id(h: &H) -> Option<u64> {
    traffic(h).selected_row().map(|f| f.id)
}

/// The Traffic rows' ids in display order.
fn shown_ids(h: &mut H) -> Vec<u64> {
    let a = h.state().active();
    h.state_mut().sessions_mut()[a]
        .traffic_table_mut()
        .visible()
        .iter()
        .map(|f| f.id)
        .collect()
}

fn tab(h: &H) -> Tab {
    h.state().sessions()[h.state().active()].tab
}

// ------------------------------------------------------------- the strip

#[test]
fn gear_and_help_at_the_right_end_and_no_menu_bar() {
    let mut h = harness(
        shell(vec![view(support::api_session())], None),
        Vec2::new(1400.0, 900.0),
        true,
    );
    let gear = h.get_by_label(SETTINGS_TIP);
    let help = h.get_by_label("?");
    let (g, q) = (gear.rect(), help.rect());
    // Both at the right end of the top strip, on one line, help last.
    assert!(
        q.right() > 1350.0 && g.right() > 1300.0,
        "gear {g:?} help {q:?}"
    );
    assert!(g.top() < 40.0 && q.top() < 40.0, "gear {g:?} help {q:?}");
    assert!(q.left() > g.left());
    // No menu bar of any kind.
    for role in [Role::MenuBar, Role::Menu, Role::MenuItem] {
        assert!(h.query_all_by_role(role).next().is_none(), "a {role:?}");
    }
    shot(&mut h, "keys-01-top-strip");

    // Each tooltip names its key.
    assert!(SETTINGS_TIP.contains(keys::SETTINGS_KEY) && HELP_TIP.contains("(?)"));
    h.get_by_label(SETTINGS_TIP).hover();
    h.run_steps(30);
    assert!(has_label(&h, SETTINGS_TIP), "the gear's tooltip");
    shot(&mut h, "keys-01b-gear-tooltip");
    h.get_by_label("?").hover();
    h.run_steps(30);
    assert!(has_label(&h, HELP_TIP), "the help button's tooltip");

    // They open Settings and Help.
    h.get_by_label(SETTINGS_TIP).click();
    settle(&mut h);
    assert!(h.state().settings_open());
    press(&mut h, Key::Escape);
    assert!(!h.state().settings_open(), "Esc closes Settings");
    h.get_by_label("?").click();
    settle(&mut h);
    assert!(h.state().help().is_some());
}

#[test]
fn cmd_comma_and_question_mark_open_settings_and_help() {
    let mut h = harness(
        shell(vec![view(support::api_session())], None),
        Vec2::new(1400.0, 900.0),
        false,
    );
    // egui's COMMAND is ⌘ on macOS and ctrl elsewhere (Linux sets both).
    press_mod(&mut h, Modifiers::COMMAND, Key::Comma);
    assert!(
        h.state().settings_open(),
        "⌘, (ctrl+, on Linux) opens Settings"
    );
    press(&mut h, Key::Escape);
    if cfg!(not(target_os = "macos")) {
        press_mod(&mut h, Modifiers::CTRL | Modifiers::COMMAND, Key::Comma);
        assert!(h.state().settings_open(), "ctrl+, opens Settings");
    } else {
        press_mod(&mut h, Modifiers::COMMAND, Key::Comma);
    }
    press(&mut h, Key::Escape);
    assert!(!h.state().settings_open());
    typ(&mut h, "?");
    let help = h.state().help().expect("? opens the help");
    // Where the keyboard is: the table's topic first; About earwig is a
    // topic of its own.
    assert_eq!(
        help.topic(),
        Some(format!("Here: {}", keys::TOPIC_TABLE)),
        "the help opens on where the keyboard is"
    );
    assert!(
        help.topic_titles()
            .iter()
            .any(|t| t.starts_with("About earwig"))
    );
    // The help reads its own keys: typing filters it.
    typ(&mut h, "curl");
    assert_eq!(h.state().help().unwrap().filter(), "curl");
    assert!(
        h.state()
            .help()
            .unwrap()
            .rows()
            .iter()
            .any(|r| r.contains("yy"))
    );
    // Esc clears its filter, then closes it.
    press(&mut h, Key::Escape);
    assert_eq!(h.state().help().unwrap().filter(), "");
    press(&mut h, Key::Escape);
    assert!(h.state().help().is_none());
}

#[test]
fn the_help_snapshot_and_about_topic() {
    let mut h = harness(
        shell(vec![view(support::api_session())], None),
        Vec2::new(1400.0, 900.0),
        true,
    );
    typ(&mut h, "?");
    shot(&mut h, "keys-02-help");
    // Left from the first topic is About earwig: the guide, what earwig
    // can see here, the version.
    press(&mut h, Key::ArrowLeft);
    let t = h.state().help().unwrap().topic();
    assert_eq!(t.as_deref(), Some("About earwig"));
    assert!(
        h.state().help().unwrap().rows().is_empty(),
        "About holds no key rows"
    );
    assert!(has_label_containing(&h, env!("CARGO_PKG_VERSION")));
    assert!(has_label_containing(&h, "user guide") || has_label_containing(&h, "User guide"));
    assert!(has_label_containing(&h, "earwig keys"));
    // Laid out top to bottom inside the window, the window on screen.
    let version = h.get_by_label_contains(env!("CARGO_PKG_VERSION")).rect();
    let see = h.get_by_label("What earwig can see here").rect();
    let topic = h.get_by_label("About earwig").rect();
    assert!(see.top() > version.bottom(), "{version:?} then {see:?}");
    assert!(
        topic.left() >= 0.0 && see.right() <= 1400.0,
        "{topic:?} {see:?}"
    );
    shot(&mut h, "keys-02b-help-about");
}

// --------------------------------------------------------------- keys

#[test]
fn table_keys_move_open_filter_and_esc_one_thing_at_a_time() {
    let mut h = harness(
        shell(vec![view(support::api_session())], None),
        Vec2::new(1400.0, 900.0),
        false,
    );
    assert_eq!(tab(&h), Tab::Traffic);
    let ids = shown_ids(&mut h);
    assert!(ids.len() > 20);
    assert_eq!(selected_id(&h), None);
    typ(&mut h, "j");
    assert_eq!(
        selected_id(&h),
        Some(ids[0]),
        "j from nothing: the first row"
    );
    assert!(!traffic(&h).details_open(), "j moves without opening");
    typ(&mut h, "jj");
    assert_eq!(selected_id(&h), Some(ids[2]));
    typ(&mut h, "k");
    assert_eq!(selected_id(&h), Some(ids[1]));
    typ(&mut h, "G");
    assert_eq!(selected_id(&h), ids.last().copied());
    typ(&mut h, "gg");
    assert_eq!(selected_id(&h), Some(ids[0]));
    press_mod(&mut h, Modifiers::CTRL, Key::D);
    let half = ids
        .iter()
        .position(|i| Some(*i) == selected_id(&h))
        .unwrap();
    assert!(half > 2, "ctrl+d moves half a page ({half})");
    press_mod(&mut h, Modifiers::CTRL, Key::U);
    assert_eq!(selected_id(&h), Some(ids[0]));
    press(&mut h, Key::Enter);
    assert!(traffic(&h).details_open(), "Enter opens the details");
    press(&mut h, Key::Escape);
    assert!(!traffic(&h).details_open(), "Esc closes them");
    assert_eq!(selected_id(&h), Some(ids[0]), "and keeps the row");
    typ(&mut h, "o");
    assert!(traffic(&h).details_open(), "o opens them too");

    // `/` gives the search box the keyboard: what is typed goes there,
    // and no key fires (j, G, x, ? are text now).
    typ(&mut h, "/");
    typ(&mut h, "orders jGx?");
    assert!(h.state().help().is_none() && !h.state().settings_open());
    assert_eq!(h.state().pending_key(), None);
    assert!(!h.state().config().hide_bars);
    assert!(
        traffic(&h).has_filter(),
        "the typing went to the search box"
    );
    // Enter keeps the filter and gives the keyboard back.
    press(&mut h, Key::Enter);
    assert!(traffic(&h).has_filter());
    // The filter is newer than the details: Esc clears it first, then
    // closes the details, then drops the selection.
    press(&mut h, Key::Escape);
    assert!(
        !traffic(&h).has_filter(),
        "Esc: the newest (the filter) first"
    );
    assert!(traffic(&h).details_open());
    press(&mut h, Key::Escape);
    assert!(!traffic(&h).details_open());
    assert!(selected_id(&h).is_some());
    press(&mut h, Key::Escape);
    assert_eq!(selected_id(&h), None);
}

#[test]
fn view_and_copy_keys() {
    let mut h = harness(
        shell(
            vec![view(support::api_session()), view(support::node_session())],
            None,
        ),
        Vec2::new(1400.0, 900.0),
        false,
    );
    let tabs: Vec<Tab> = h.state().sessions()[0]
        .tabs()
        .into_iter()
        .map(|t| t.0)
        .collect();
    typ(&mut h, "gt");
    assert_eq!(tab(&h), tabs[1]);
    typ(&mut h, "gT");
    assert_eq!(tab(&h), tabs[0]);
    typ(&mut h, "3");
    assert_eq!(tab(&h), tabs[2]);
    typ(&mut h, "1");
    assert_eq!(tab(&h), Tab::Traffic);
    typ(&mut h, "J");
    assert_eq!(h.state().active(), 1, "J: the next session");
    typ(&mut h, "K");
    assert_eq!(h.state().active(), 0);

    // yy with nothing selected says so; with an HTTP row, the curl line.
    typ(&mut h, "yy");
    assert_eq!(
        h.state().message(),
        Some("no row selected: j or a click selects one")
    );
    let http = h.state_mut().sessions_mut()[0]
        .traffic_table_mut()
        .visible()
        .iter()
        .position(|f| f.http.is_some())
        .unwrap();
    for _ in 0..=http {
        typ(&mut h, "j");
    }
    typ(&mut h, "yy");
    assert_eq!(h.state().message(), Some("copied the request as curl"));
    typ(&mut h, "yu");
    assert_eq!(h.state().message(), Some("copied the URL"));
    // What the keys put on the clipboard (the frame's copy command is
    // gone by the time the test looks; the same call gives the text).
    let s = &mut h.state_mut().sessions_mut()[0];
    let Outcome::Copy(curl, _) = s.table_key(Action::CopyRow) else {
        panic!("yy copies")
    };
    assert!(curl.starts_with("curl \\\n  'http"), "{curl}");
    assert!(curl.contains("\n  -H 'Accept: "), "{curl}");
    let Outcome::Copy(url, _) = s.table_key(Action::CopyUrl) else {
        panic!("yu copies")
    };
    assert!(url.starts_with("http://"), "{url}");
    assert!(curl.contains(&format!("'{url}'")), "{curl}");

    // An unbound key says so, and does nothing else.
    typ(&mut h, "Z");
    assert_eq!(h.state().message(), Some("Z is not a key (? lists them)"));
    // A prefix then Esc: cancelled, nothing done.
    typ(&mut h, "g");
    assert_eq!(h.state().pending_key(), Some('g'));
    press(&mut h, Key::Escape);
    assert_eq!(h.state().pending_key(), None);
    assert!(selected_id(&h).is_some(), "the Esc cancelled the g only");
}

// ----------------------------------------------------------- xx, config

/// Reported 2026-12-21: start the way `xx` shows the window, the title
/// bar and tab strips hidden, when the owner never chose. `xx` still
/// toggles and is remembered; the bottom row says where you are and how to
/// get the bars back.
#[test]
fn bars_start_hidden_with_no_saved_choice_and_xx_brings_them_back() {
    let dir = scratch("xx");
    let p = dir.join("config.toml");
    assert!(!p.exists(), "no saved choice");
    let mut h = harness(
        shell(vec![view(support::api_session())], Some(&p)),
        Vec2::new(1400.0, 900.0),
        true,
    );
    assert!(h.state().config().hide_bars);
    assert!(!has_label(&h, SETTINGS_TIP), "the top strip is hidden");
    assert!(
        !has_label_containing(&h, "Traffic ("),
        "the view tabs are hidden"
    );
    // A first-time user finds the way: the bottom row names the place,
    // x +window and ? keys.
    assert!(has_label_containing(&h, " · Traffic"));
    assert!(has_label_containing(&h, "x +window"));
    assert!(has_label_containing(&h, "? keys"));
    shot(&mut h, "keys-04-xx-applied");
    // Settings, the command line and help stay reachable by key.
    press_mod(&mut h, Modifiers::COMMAND, Key::Comma);
    assert!(h.state().settings_open());
    press(&mut h, Key::Escape);
    typ(&mut h, ":");
    assert_eq!(h.state().command_line(), Some(""));
    typ(&mut h, "help");
    press(&mut h, Key::Enter);
    assert!(h.state().help().is_some(), ":help with the bars hidden");
    press(&mut h, Key::Escape);
    // xx shows them, and that choice is remembered.
    typ(&mut h, "xx");
    assert!(!h.state().config().hide_bars);
    assert!(has_label(&h, SETTINGS_TIP));
    assert!(has_label_containing(&h, "Traffic ("));
    assert!(!config::load(&p).config.hide_bars, "remembered");
    assert!(
        std::fs::read_to_string(&p)
            .unwrap()
            .contains("\nhide_bars = false")
    );
    // xx again hides them.
    typ(&mut h, "xx");
    assert!(h.state().config().hide_bars);
    assert!(!has_label(&h, SETTINGS_TIP));
    assert!(config::load(&p).config.hide_bars);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A choice the owner saved (`hide_bars = false`, as `xx` writes it) is
/// kept: only the never-set default changed.
#[test]
fn a_saved_choice_to_show_the_bars_is_respected() {
    let dir = scratch("xx-saved");
    let p = dir.join("config.toml");
    std::fs::write(&p, "hide_bars = false\n").unwrap();
    let h = harness(
        shell(vec![view(support::api_session())], Some(&p)),
        Vec2::new(1400.0, 900.0),
        false,
    );
    assert!(!h.state().config().hide_bars);
    assert!(has_label(&h, SETTINGS_TIP));
    assert!(has_label_containing(&h, "Traffic ("));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn settings_change_rewrites_only_that_line() {
    let dir = scratch("settings");
    let p = dir.join("config.toml");
    // A file of the user's: their own comments, order and spacing.
    let mine = "# my earwig settings\n\ntheme   = \"dark\"   # I like it dark\n\
                # poll_interval_ms = 500\nprofile_seconds = 10\n";
    std::fs::write(&p, mine).unwrap();
    let mut h = harness(
        shell(vec![view(support::api_session())], Some(&p)),
        Vec2::new(1400.0, 900.0),
        true,
    );
    assert_eq!(h.state().config().profile_seconds, 10);
    assert_eq!(h.state().sessions()[0].profile().default_secs(), 10);
    press_mod(&mut h, Modifiers::COMMAND, Key::Comma);
    assert!(h.state().settings_open());
    assert!(
        has_label_containing(&h, &p.display().to_string()),
        "says where it is saved"
    );
    shot(&mut h, "keys-03-settings");
    h.get_by_label("Relative").click();
    settle(&mut h);
    let after = std::fs::read_to_string(&p).unwrap();
    // One line added (under nothing: the option had no line), the rest
    // byte for byte.
    assert_eq!(
        after,
        format!("{mine}time_format = \"relative\"\n"),
        "{after}"
    );
    assert_eq!(h.state().config().time_format, config::TimeFormat::Relative);
    // A value that has a line: that line changes, its comment stays.
    h.get_by_label("Light").click();
    settle(&mut h);
    let after = std::fs::read_to_string(&p).unwrap();
    assert_eq!(
        after,
        mine.replace("\"dark\"", "\"light\"") + "time_format = \"relative\"\n",
        "only the value changed: spacing and comment as the user wrote them"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_broken_line_is_ignored_with_one_message_and_hand_edits_are_read() {
    let dir = scratch("broken");
    let p = dir.join("config.toml");
    std::fs::write(&p, "theme = \"purple\"\nhide_bars = true\n").unwrap();
    let mut h = harness(
        shell(vec![view(support::api_session())], Some(&p)),
        Vec2::new(1400.0, 900.0),
        false,
    );
    let msg = "config.toml line 1 ignored (theme: \"purple\" is not system, dark, or light); \
               that option keeps its default.";
    assert_eq!(h.state().config_problem(), Some(msg));
    assert_eq!(
        h.state().message(),
        Some(msg),
        "the window says it once, on the hint row"
    );
    assert!(h.state().config().hide_bars, "the good line still counts");
    // Fixed by hand: read again within a few seconds.
    std::fs::write(&p, "hide_bars = false\n").unwrap();
    let t = std::time::Instant::now();
    while h.state().config().hide_bars && t.elapsed() < std::time::Duration::from_secs(8) {
        std::thread::sleep(std::time::Duration::from_millis(200));
        h.run_steps(1);
    }
    assert!(!h.state().config().hide_bars, "the hand edit was read");
    assert_eq!(h.state().config_problem(), None);
    std::fs::remove_dir_all(&dir).unwrap();
}

// ---------------------------------------------------------- the hint row

#[test]
fn the_hint_row_shows_the_pinned_rows_at_two_widths() {
    for (w, pages) in [(1400.0, 1), (560.0, 2)] {
        let mut h = harness(
            shell(vec![view(support::api_session())], None),
            Vec2::new(w, 600.0),
            false,
        );
        let row = h
            .query_all_by_label_contains("j/k move")
            .next()
            .map(|n| {
                let a = n.accesskit_node();
                a.value().or_else(|| a.label()).unwrap_or_default()
            })
            .expect("the hint row");
        assert!(
            row.starts_with("j/k move  Enter/o open  h/l pane  / filter"),
            "{row}"
        );
        if pages == 1 {
            assert!(
                row.contains(&format!(
                    "x +window  : command  {} settings",
                    keys::SETTINGS_KEY
                )),
                "{row}"
            );
        } else {
            assert!(row.contains("... 1/2"), "{w}: {row}");
            press(&mut h, Key::Tab);
            assert!(has_label_containing(&h, "... 2/2"), "Tab turns the page");
        }
        assert!(has_label(&h, "? keys"));
        typ(&mut h, "g");
        assert!(has_label_containing(
            &h,
            "g first row  o outbound  b back  t next view  T previous view"
        ));
        assert!(has_label_containing(&h, "Esc cancel"));
        press(&mut h, Key::Escape);
        typ(&mut h, "y");
        assert!(has_label_containing(
            &h,
            "y row (as curl)  u URL  r response body"
        ));
        press(&mut h, Key::Escape);
        typ(&mut h, "x");
        assert!(has_label_containing(&h, "x title+tab bars"));
        press(&mut h, Key::Escape);
    }
}

// --------------------------------------------------------- the command line

#[test]
fn the_command_line_completes_and_runs() {
    let mut h = harness(
        shell(vec![view(support::api_session())], None),
        Vec2::new(1400.0, 900.0),
        false,
    );
    typ(&mut h, ":");
    assert_eq!(h.state().command_line(), Some(""));
    // Keys do not fire in it.
    typ(&mut h, "se");
    press(&mut h, Key::Tab);
    assert_eq!(h.state().command_line(), Some("settings"));
    press(&mut h, Key::Enter);
    assert_eq!(h.state().command_line(), None);
    assert!(h.state().settings_open(), ":settings");
    press(&mut h, Key::Escape);
    // Esc leaves the command line, nothing run.
    typ(&mut h, ":");
    typ(&mut h, "help");
    press(&mut h, Key::Escape);
    assert_eq!(h.state().command_line(), None);
    assert!(h.state().help().is_none());
    // An unknown command says so.
    typ(&mut h, ":");
    typ(&mut h, "frobnicate");
    press(&mut h, Key::Enter);
    assert_eq!(
        h.state().message(),
        Some("frobnicate: not a command (Tab completes; :help lists them)")
    );
    // :restart on a recorded session: its refusal, no crash; :attach of
    // a name nothing in the list has.
    typ(&mut h, ":");
    typ(&mut h, "attach no-such-app-anywhere");
    press(&mut h, Key::Enter);
    assert_eq!(
        h.state().message(),
        Some("no app in the list matches \"no-such-app-anywhere\"")
    );
    // :export writes the session.
    let dir = scratch("export");
    let file = dir.join("s.json");
    let ctx = h.ctx.clone();
    h.state_mut()
        .run_command(&ctx, &format!("export {}", file.display()));
    assert!(file.exists(), "{:?}", h.state().message());
    std::fs::remove_dir_all(&dir).unwrap();
}

// ------------------------------------------------------------------ q

/// `q`: Settings, then an open row's details close first; from the table
/// it quits. In any text box (the filter, the `:` line, the help's
/// search) it is a q.
#[test]
fn q_closes_what_is_open_then_quits_and_is_a_q_in_text() {
    let mut h = harness(
        shell(vec![view(support::api_session())], None),
        Vec2::new(1400.0, 900.0),
        false,
    );
    // In the table's search box: typed, not a key.
    typ(&mut h, "/");
    typ(&mut h, "q");
    assert_eq!(traffic(&h).query().search, "q", "q went to the filter box");
    assert!(!h.state().quitting());
    press(&mut h, Key::Enter);
    press(&mut h, Key::Escape);
    assert!(!traffic(&h).has_filter());
    // In the command line: typed.
    typ(&mut h, ":");
    typ(&mut h, "q");
    assert_eq!(h.state().command_line(), Some("q"));
    assert!(!h.state().quitting());
    press(&mut h, Key::Escape);
    // In the help: its search.
    typ(&mut h, "?");
    typ(&mut h, "q");
    assert_eq!(h.state().help().unwrap().filter(), "q");
    assert!(!h.state().quitting());
    press(&mut h, Key::Escape);
    press(&mut h, Key::Escape);
    assert!(h.state().help().is_none());
    // An open row's details close first, the row stays selected.
    typ(&mut h, "j");
    press(&mut h, Key::Enter);
    assert!(traffic(&h).details_open());
    typ(&mut h, "q");
    assert!(!traffic(&h).details_open(), "q closed the details");
    assert!(selected_id(&h).is_some(), "and kept the row");
    assert!(!h.state().quitting());
    // Settings close first.
    press_mod(&mut h, Modifiers::COMMAND, Key::Comma);
    assert!(h.state().settings_open());
    typ(&mut h, "q");
    assert!(!h.state().settings_open(), "q closed Settings");
    assert!(!h.state().quitting());
    // From the table: quit (nothing started here runs: a recording).
    typ(&mut h, "q");
    assert!(h.state().quitting(), "q from the table quits");
}

/// With a program started here running (it stops with earwig), the first
/// `q` says so; another key in between starts over; a second `q` quits.
#[test]
fn q_asks_again_when_a_program_started_here_would_stop() {
    let opts = earwig_core::SessionOptions {
        capture: false,
        ..Default::default()
    };
    let s = Session::launch_with(&["/bin/sleep".to_string(), "60".to_string()], opts)
        .expect("launch sleep");
    let mut h = harness(
        shell(vec![SessionView::new(s)], None),
        Vec2::new(1400.0, 900.0),
        false,
    );
    typ(&mut h, "q");
    assert!(!h.state().quitting());
    let said = h.state().message().unwrap_or_default().to_string();
    assert!(said.starts_with("q again to quit: "), "{said}");
    assert!(said.contains("stops with earwig"), "{said}");
    typ(&mut h, "j");
    typ(&mut h, "q");
    assert!(!h.state().quitting(), "a key in between starts over");
    typ(&mut h, "q");
    assert!(h.state().quitting(), "q, q quits");
    h.state().sessions()[0].session().stop();
}
