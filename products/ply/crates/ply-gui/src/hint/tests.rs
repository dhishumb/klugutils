use super::*;
use crate::help::{BUILTIN_MODES, COPY_MODE};

const WIDTHS: [usize; 6] = [50, 80, 100, 120, 160, 200];

fn c(s: &str) -> KeyChord {
    KeyChord::parse(s).expect("chord")
}

/// Every level the keys can reach, by name: the ⌘ level (held and
/// pinned), each key mode, each built-in mode with its real title.
fn levels(km: &Keymap) -> Vec<(String, Level)> {
    let mut out = vec![
        ("⌘ held".to_string(), keymap_level(km, None, false)),
        ("⌘ pinned".to_string(), keymap_level(km, None, true)),
    ];
    for m in km.mode_names() {
        out.push((m.clone(), keymap_level(km, Some(m), false)));
    }
    out.push((
        "copy".into(),
        builtin_level(&COPY_MODE, "copy mode".into(), None, "q leave", true),
    ));
    out.push((
        "search".into(),
        builtin_level(
            &crate::help::SEARCH_MODE,
            "search: a long query someone typed  (12/345)".into(),
            Some("search (12/345)".into()),
            "Esc close",
            false,
        ),
    ));
    out.push((
        "confirm clear".into(),
        builtin_level(
            &crate::help::CONFIRM_CLEAR,
            "clear ALL sessions on the server? this kills every shell.".into(),
            Some("clear ALL sessions?".into()),
            "Esc cancel",
            false,
        ),
    ));
    out.push((
        "confirm clipboard".into(),
        builtin_level(
            &crate::help::CONFIRM_CLIPBOARD,
            "pane 3 (vim) wants to read your clipboard. allow for this session?".into(),
            Some("clipboard read?".into()),
            "Esc deny",
            false,
        ),
    ));
    out
}

/// The point of the whole module: at every width, every level and every
/// page of it is one row no wider than the window, no entry is cut, and
/// every entry of the level is on one of its pages.
#[test]
fn every_level_is_one_row_at_every_width_and_drops_nothing() {
    for preset in ["ply", "zellij"] {
        let km = Keymap::preset(preset);
        for (name, level) in levels(&km) {
            for w in WIDTHS {
                let pages = pages(&level, w);
                assert!(!pages.is_empty(), "{preset} {name} {w}");
                for p in &pages {
                    let t = p.text();
                    assert!(!t.contains('\n'), "{preset} {name} {w}: {t}");
                    assert!(
                        p.width() <= w,
                        "{preset} {name} at {w}: {} cells: {t}",
                        p.width()
                    );
                    for e in &p.shown {
                        assert!(
                            t.contains(&e.text()),
                            "{preset} {name} {w}: cut {e:?} in {t}"
                        );
                    }
                }
                for e in level.entries() {
                    assert!(
                        pages.iter().any(|p| p.shown.contains(e)),
                        "{preset} {name} {w}: {} on no page",
                        e.text()
                    );
                }
                // A paged level names its topics: on the index when all
                // of it fits there, else at the start of each topic's run.
                if pages.len() > 1 && level.topics.len() > 1 {
                    let index = pages[0].text();
                    for t in &level.topics {
                        let named = index.contains(&format!("  {}", t.name))
                            || pages
                                .iter()
                                .any(|p| p.text().contains(&format!("{}: ", t.name)));
                        assert!(named, "{preset} {name} {w}: {} unnamed", t.name);
                    }
                }
            }
        }
    }
}

/// Every binding of every level is behind some entry of that level's
/// hint (and, by `help::tests::every_binding_is_in_the_help`, in `?`).
#[test]
fn every_binding_is_reachable_in_its_levels_hint() {
    for preset in ["ply", "zellij"] {
        let km = Keymap::preset(preset);
        let alias = crate::help::aliases(&km);
        let check = |mode: Option<&str>| {
            let level = keymap_level(&km, mode, false);
            let covered: Vec<String> = level.entries().flat_map(|e| e.covers.clone()).collect();
            for (chord, acts) in km.bindings(mode) {
                if alias.contains(&chord) || crate::help::doing(acts, mode).is_empty() {
                    continue;
                }
                assert!(
                    covered.contains(&chord.name()),
                    "{preset} {mode:?}: {} not in the hint",
                    chord.name()
                );
            }
        };
        check(None);
        for m in km.mode_names() {
            check(Some(m));
        }
    }
    for b in BUILTIN_MODES {
        let level = builtin_level(b, b.name.into(), None, "", true);
        let covered: Vec<String> = level.entries().flat_map(|e| e.covers.clone()).collect();
        for (keys, short, _) in b.keys() {
            assert!(
                cells(short) <= 12,
                "{}: `{short}` is not a word or two",
                b.name
            );
            for k in klug_help::expand_keys(keys) {
                assert!(covered.contains(&k), "{}: {k}", b.name);
            }
        }
    }
}

/// The user's report: `⌘g` then `[` drew copy mode's keys as seven
/// rows of sentences cut mid-word. It is one row at every width, its
/// first page names the topics, and every copy-mode key is on a page.
#[test]
fn cmd_g_bracket_is_copy_mode_on_one_row() {
    let km = Keymap::preset("ply");
    assert_eq!(walk(&km, &[c("cmd+g")]), Ok(Walk::Mode("go".into())));
    let at = walk(&km, &[c("cmd+g"), c("[")]).unwrap();
    assert_eq!(at, Walk::Copy);
    let level = walk_level(&km, &at, false).unwrap();
    for w in [80, 120] {
        let pages = pages(&level, w);
        assert!(pages.iter().all(|p| p.width() <= w));
        let first = pages[0].text();
        assert!(first.starts_with("copy mode  "), "{first}");
        assert!(first.contains("move  jump  select  leave  file"), "{first}");
        assert!(first.contains("… Tab more (1/"), "{first}");
        assert!(first.ends_with("? all keys"), "{first}");
        assert!(
            pages[1].text().contains("move: h/j/k/l,←/↓/↑/→,J/K move"),
            "{}",
            pages[1].text()
        );
        let all: Vec<String> = pages
            .iter()
            .flat_map(|p| p.shown.iter().flat_map(|e| e.covers.clone()))
            .collect();
        for (keys, _, _) in COPY_MODE.keys() {
            for k in klug_help::expand_keys(keys) {
                assert!(all.contains(&k), "{w}: {k}");
            }
        }
    }
}

/// ⌘ held: the first page is the index — the four groups, spelled as
/// Kludge spells a prefix, and the topics `.` (⌘.) pages to.
#[test]
fn the_cmd_level_starts_with_its_groups_and_topics() {
    let km = Keymap::preset("ply");
    let level = keymap_level(&km, None, false);
    let names: Vec<&str> = level.topics.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(
        names,
        ["pane", "move", "tab", "find", "ai", "window", "help"]
    );
    for w in [80, 120, 200] {
        let p = pages(&level, w);
        let first = p[0].text();
        assert!(
            first.starts_with("⌘  p +panes  t +tabs  s +sessions  g +go"),
            "{first}"
        );
        // From 100 cells the topic names fit on the index too.
        assert_eq!(
            first.contains("+go  pane  move  tab  find  ai  window  help"),
            w >= 100,
            "{first}"
        );
        assert!(
            first.contains("⌘. 1/") || first.contains("⌘. more (1/"),
            "{first}"
        );
        assert!(first.contains("⌘? "), "{first}");
        assert!(
            p[1].text().starts_with("⌘  pane: d/P split →/↓"),
            "{}",
            p[1].text()
        );
    }
    // The long words where there is room: 200 cells.
    assert!(
        pages(&level, 200)[0]
            .text()
            .ends_with("… ⌘. more (1/3)  ⌘? all keys")
    );
    // Pinned (⌘. then ⌘ let go): plain Tab pages, Esc closes.
    let pinned = keymap_level(&km, None, true);
    assert_eq!(pinned.more.as_deref(), Some("Tab"));
    assert_eq!(pinned.footer, "Esc close");
}

/// A group that fits says everything on the row, the way out included.
#[test]
fn a_level_that_fits_is_flat_with_its_footer() {
    let km = Keymap::preset("ply");
    let p = pages(&keymap_level(&km, Some("sessions"), false), 120);
    assert_eq!(p.len(), 1);
    let t = p[0].text();
    assert!(t.starts_with("⌘s sessions  m move to…  ! clear all"), "{t}");
    assert!(t.ends_with("? all keys  Esc back"), "{t}");
    assert_eq!(cells(&t), 120, "the end is pushed to the right edge");
}

/// A level that takes Tab itself pages with ⇧Tab; a passthrough mode
/// leaves every key to the terminal.
#[test]
fn paging_keys_dodge_the_levels_own_bindings() {
    let km = Keymap::preset("ply");
    assert_eq!(
        mode_paging(&km, "go"),
        (Some(c("tab")), Some(c("shift+tab")))
    );
    assert_eq!(mode_paging(&km, "move"), (Some(c("shift+tab")), None));
    assert_eq!(
        keymap_level(&km, Some("move"), false).more.as_deref(),
        Some("⇧Tab")
    );
    assert!(mode_help_key(&km, "go").is_some());
    let km = Keymap::preset("zellij");
    assert_eq!(mode_paging(&km, "locked"), (None, None));
    assert!(mode_help_key(&km, "locked").is_none());
}

/// Bindings from the config land in the topic of what they do, an
/// action with no topic under `other`, and a key that shadows a default
/// shows what the user made it.
#[test]
fn user_bindings_land_in_their_topic() {
    let keys = ply_config::Keys {
        preset: "ply".into(),
        direct: vec![
            ("cmd+d".into(), vec!["split down".into()]),
            ("cmd+y".into(), vec!["diff".into()]),
            ("cmd+shift+r".into(), vec!["rename tab".into()]),
        ],
        modes: vec![(
            "go".into(),
            vec![("v".into(), vec!["theme nord".into(), "normal".into()])],
        )],
        which_key_delay_ms: 300,
        option_space_escape: false,
    };
    let km = Keymap::from_config(&keys);
    let top = keymap_level(&km, None, false);
    let topic = |name: &str| {
        top.topics
            .iter()
            .find(|t| t.name == name)
            .unwrap_or_else(|| panic!("no {name} topic"))
            .entries
            .clone()
    };
    assert!(topic("other").iter().any(|e| e.text() == "y diff"));
    assert!(topic("tab").iter().any(|e| e.text() == "R rename tab"));
    // ⌘d is the user's split down now, beside ⌘⇧p's.
    assert!(
        topic("pane").iter().any(|e| e.text() == "d,P split ↓"),
        "{:?}",
        topic("pane")
    );
    // ⌘d no longer splits right (its ⌃⇧D twin from the preset still does).
    assert!(
        !top.entries()
            .any(|e| e.word.contains("split →") && e.covers.contains(&"cmd+d".to_string()))
    );
    assert!(top.entries().any(|e| e.text() == "⌃D split →"));
    let go = keymap_level(&km, Some("go"), false);
    assert!(go.entries().any(|e| e.text() == "v theme"));
}

/// The fitter on its own: pages break between entries, a topic too
/// long for one page carries on under its name, and a narrow window
/// trades the long tail for the short one before it cuts anything.
#[test]
fn the_fitter_breaks_between_entries() {
    let e = |k: &str, w: &str| Entry {
        keys: k.into(),
        word: w.into(),
        prefix: false,
        covers: vec![k.into()],
    };
    let level = Level {
        title: "T".into(),
        short_title: None,
        groups: vec![],
        topics: vec![
            Topic {
                name: "one".into(),
                entries: (0..12).map(|i| e(&format!("k{i}"), "word")).collect(),
            },
            Topic {
                name: "two".into(),
                entries: vec![e("z", "last")],
            },
        ],
        more: Some("Tab".into()),
        help: Some("?".into()),
        footer: "Esc back".into(),
    };
    let p = pages(&level, 60);
    assert!(p.len() >= 3);
    assert_eq!(
        p[0].text().split_whitespace().take(3).collect::<Vec<_>>(),
        ["T", "one", "two"]
    );
    for pg in &p[1..] {
        let t = pg.text();
        assert!(t.len() <= 60 * 4 && pg.width() <= 60, "{t}");
        assert!(t.contains("one:") || t.contains("two:"), "{t}");
    }
    let n = p.len();
    assert!(
        p.last()
            .unwrap()
            .text()
            .ends_with(&format!("Tab {n}/{n}  ? keys"))
    );
    // The index page has room for the long words.
    assert!(
        p[0].text()
            .ends_with(&format!("… Tab more (1/{n})  ? all keys"))
    );
    // Narrow: the short words everywhere, still nothing cut.
    let narrow = pages(&level, 40);
    assert!(narrow.iter().all(|pg| pg.width() <= 40));
    assert!(narrow[0].text().ends_with("? keys"), "{}", narrow[0].text());
}

#[test]
fn chords_are_shown_short() {
    assert_eq!(short(&c("cmd+shift+p"), true), "P");
    assert_eq!(short(&c("cmd+shift+left"), true), "⇧←");
    assert_eq!(short(&c("ctrl+cmd+f"), true), "⌃f");
    assert_eq!(short(&c("cmd+g"), false), "⌘g");
    assert_eq!(short(&c("ctrl+p"), false), "⌃p");
    assert_eq!(
        short_spelling("ctrl+b/f, pageup, pagedown"),
        "⌃b/f,PgUp,PgDn"
    );
    assert_eq!(short_spelling("shift+enter, up"), "⇧⏎,↑");
    assert_eq!(short_spelling("h/j/k/l"), "h/j/k/l");
}

#[test]
fn walks_follow_the_keymap() {
    let km = Keymap::preset("ply");
    assert_eq!(walk(&km, &[]), Ok(Walk::Top));
    assert_eq!(
        walk(&km, &[c("cmd+p"), c("r")]),
        Ok(Walk::Mode("resize".into()))
    );
    // A sticky mode's key acts and stays.
    assert_eq!(
        walk(&km, &[c("cmd+p"), c("r"), c("h")]),
        Ok(Walk::Mode("resize".into()))
    );
    assert_eq!(walk(&km, &[c("cmd+g"), c("/")]), Ok(Walk::Search));
    assert_eq!(
        walk(&km, &[c("cmd+d")]),
        Ok(Walk::Runs(vec![Action::SplitRight]))
    );
    assert!(walk(&km, &[c("cmd+g"), c("q")]).is_err());
}
