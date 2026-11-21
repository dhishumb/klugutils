//! The HTTP tab's help comes from its key tables (`help.rs`): the
//! reference sections are the tables, the Here section is the focused
//! state's table, and the "most used" list is the first table's head.

use kludge_tab_api::Tab;

use crate::help::{self, HTTP_TABLES};
use crate::pass2_tests::{get, open, setup};
use crate::test_support::{keys, net_rt};
use crate::{BodyKind, Pane, REQUEST_TABS};

/// One source: the reference sections are the tables, every Here section
/// is one of them (same keys, same words), the "most used" list is the
/// first table's head, and no table repeats a key.
#[test]
fn the_help_is_derived_from_the_tables() {
    let rt = net_rt();
    let s = setup(&rt, "https://x.invalid", &[], |c| {
        c.requests.push(get("r", "{{base}}/r"))
    });
    let t = &s.t;
    let sections = t.help_sections();
    let titles: Vec<&str> = sections.iter().map(|s| s.title).collect();
    let want: Vec<&str> = HTTP_TABLES.iter().map(|t| t.title).collect();
    assert_eq!(titles, want);
    for tb in HTTP_TABLES {
        let sec = sections.iter().find(|s| s.title == tb.title).unwrap();
        assert_eq!(sec.bindings, tb.here_section().bindings, "{}", tb.title);
        assert!(tb.here.starts_with("Here: "), "{}", tb.here);
        assert!(tb.title.starts_with("HTTP - "), "{}", tb.title);
        let mut ks: Vec<&str> = tb.keys.iter().map(|(k, _, _)| *k).collect();
        ks.sort();
        let n = ks.len();
        ks.dedup();
        assert_eq!(ks.len(), n, "{} repeats a key", tb.title);
    }
    let hints = t.hints();
    assert!(!hints.is_empty() && hints.len() <= kludge_tab_api::MOST_USED);
    assert_eq!(hints, help::EVERY_AREA.hints()[..hints.len()].to_vec());
    // Titles are unique: each is a keys.md section.
    let mut ts = want.clone();
    ts.sort();
    ts.dedup();
    assert_eq!(ts.len(), want.len());
}

/// The Here section follows the focus: each area, sub-tab and overlay
/// answers its own table.
#[test]
fn here_follows_the_state() {
    let rt = net_rt();
    let mut s = setup(&rt, "https://x.invalid", &[], |c| {
        c.requests.push(get("r", "{{base}}/r"))
    });
    let t = &mut s.t;
    open(t, "r");
    let here = |t: &crate::HttpTab| t.help_here().title;

    t.focused = Pane::Sidebar;
    assert_eq!(here(t), "Here: Collections tree");
    keys(t, "C");
    assert_eq!(here(t), "Here: Cookies");
    keys(t, "\x1b");
    keys(t, "E");
    assert_eq!(here(t), "Here: Profiles list");
    keys(t, "l");
    assert_eq!(here(t), "Here: Profiles grid");
    keys(t, "\x1b\x1b");

    t.focused = Pane::Url;
    assert_eq!(here(t), "Here: URL bar");
    keys(t, "le");
    assert_eq!(here(t), "Here: editing a field");
    keys(t, "\x1b");

    t.focused = Pane::Request;
    let want = [
        ("Params", "Here: request Params / Headers"),
        ("Headers", "Here: request Params / Headers"),
        ("Body", "Here: request Body"),
        ("Auth", "Here: request Auth"),
        ("Settings", "Here: request Settings"),
        ("Scripts", "Here: request Scripts"),
        ("Assert", "Here: request Assert"),
        ("Vars", "Here: request Vars"),
        ("Docs", "Here: request Docs"),
    ];
    for (tab, title) in want {
        t.request_tab = REQUEST_TABS.iter().position(|n| *n == tab).unwrap();
        assert_eq!(here(t), title, "{tab}");
        // Every sub-tab's Here says how to leave it, save and send.
        let b = t.help_here().bindings;
        for k in ["S", "s / w / n"] {
            assert!(b.iter().any(|(key, _)| *key == k), "{tab}: no {k}");
        }
    }
    t.request_tab = REQUEST_TABS.iter().position(|n| *n == "Params").unwrap();
    keys(t, "a");
    assert_eq!(here(t), "Here: editing a cell");
    keys(t, "\x1b");
    t.request_tab = REQUEST_TABS.iter().position(|n| *n == "Body").unwrap();
    t.body_kind = BodyKind::Json;
    keys(t, "e");
    assert_eq!(here(t), "Here: body editor");
    keys(t, "\x1b");
    t.focused = Pane::Request;
    keys(t, "w");
    assert_eq!(here(t), "Here: send with auth");
    keys(t, "\x1b");
    keys(t, "yC");
    assert_eq!(here(t), "Here: copy as code");
    keys(t, "\x1b");
    keys(t, "n");
    assert_eq!(here(t), "Here: entries");
    keys(t, "\x1b");

    t.show_response(200, vec![], "{\"a\": 1}");
    t.focused = Pane::Response;
    assert_eq!(here(t), "Here: response");
    keys(t, "/");
    assert_eq!(here(t), "Here: response search");
    keys(t, "\x1b");
    keys(t, ".");
    assert_eq!(here(t), "Here: JSON filter");
    keys(t, "\x1b");
    keys(t, "s");
    assert_eq!(here(t), "Here: response form");
    keys(t, "\x1b");

    keys(t, "'");
    assert_eq!(here(t), "Here: history");
    keys(t, "/");
    assert_eq!(here(t), "Here: history search");
    keys(t, "\x1b");
    keys(t, "q");

    t.focused = Pane::Sidebar;
    keys(t, "A");
    assert_eq!(here(t), "Here: name prompt");
    keys(t, "\x1b");
    t.sidebar_cursor = 0;
    keys(t, "\n");
    assert_eq!(here(t), "Here: run?");
    keys(t, "\x1b");
    keys(t, "d");
    assert_eq!(here(t), "Here: confirm");
    keys(t, "\x1b");
    keys(t, "r");
    assert_eq!(here(t), "Here: tree form");
    keys(t, "\x1b");
    keys(t, "I");
    assert_eq!(here(t), "Here: import");
    keys(t, "\x1b");
    keys(t, "X");
    assert_eq!(here(t), "Here: export format");
    keys(t, "\x1b");
    keys(t, "v");
    assert_eq!(here(t), "Here: collection vars");
}

/// The tables say what the code does where the old help was wrong: the
/// response `h` / `l` are motions (`zh` / `zl` scroll), `D` opens a
/// picker, Scripts has three blocks, both pickers offer hurl, the tree's
/// delete is `d`, the Profiles list has no `p`.
#[test]
fn the_tables_match_the_handlers() {
    let row = |tb: &kludge_tab_api::HelpTable, key: &str| -> &'static str {
        tb.keys
            .iter()
            .find(|(k, _, _)| *k == key)
            .map(|(_, _, d)| *d)
            .unwrap_or_else(|| panic!("{}: no {key}", tb.title))
    };
    assert!(row(&help::RESPONSE, "zh / zl").contains("Scroll"));
    assert!(row(&help::RESPONSE, "h j k l  w b e  0 ^ $").contains("motions"));
    assert!(row(&help::RESPONSE, "D").contains("picker"));
    assert!(row(&help::DIFF, "D").contains("Swap"));
    assert!(row(&help::REQ_SCRIPTS, "j / k").contains("tests"));
    assert!(row(&help::CODE_PICKER, "1-6").contains("hurl"));
    assert!(row(&help::EXPORT_PICKER, "1-4").contains("hurl"));
    assert!(row(&help::TREE, "d").contains("y / n"));
    assert!(row(&help::TREE, "a").contains("working request"));
    assert!(row(&help::REQ_BODY, "t / T").contains("GraphQL"));
    assert!(row(&help::PROFILES_LIST, "s").contains("HTTP profile"));
    assert!(!help::PROFILES_LIST.keys.iter().any(|(k, _, _)| *k == "p"));
    for tb in HTTP_TABLES {
        for (k, _, d) in tb.keys {
            assert!(!d.contains("Alt"), "{}: {k}", tb.title);
            assert!(!d.contains("slot"), "{}: {k}", tb.title);
        }
    }
}
