use super::*;
use crate::help::{BUILTIN_MODES, COPY_MODE};

const WIDTHS: [usize; 8] = [50, 60, 80, 100, 120, 160, 200, 240];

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
        builtin_level(&COPY_MODE, "copy mode".into(), None, COPY_FOOTER, true),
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
                // A paged level names its topics, each before its keys.
                if pages.len() > 1 && level.topics.len() > 1 {
                    for t in &level.topics {
                        let named = pages
                            .iter()
                            .any(|p| p.text().contains(&format!("{}: ", t.name)));
                        assert!(named, "{preset} {name} {w}: {} unnamed", t.name);
                    }
                }
            }
        }
    }
}

/// The user's report: after `⌘g [` the first page was `move  jump
/// select  leave  file`, and holding ⌘ at 120 columns `pane  move  tab
/// …`: words with nothing to press. No page of any level says a topic's
/// name except as the label of the keys right after it.
#[test]
fn no_page_has_a_topic_word_without_its_keys() {
    for preset in ["ply", "zellij"] {
        let km = Keymap::preset(preset);
        for (name, level) in levels(&km) {
            let topics: Vec<&str> = level.topics.iter().map(|t| t.name.as_str()).collect();
            for w in [60, 80, 120, 200] {
                for p in pages(&level, w) {
                    let t = p.text();
                    for e in &p.shown {
                        assert!(!e.keys.is_empty(), "{preset} {name} {w}: {t}");
                    }
                    for (i, (s, style)) in p.segs.iter().enumerate() {
                        // A word is drawn only right after its keys.
                        if matches!(style, Style::Word | Style::Prefix) {
                            assert!(
                                i >= 2 && p.segs[i - 2].1 == Style::Key,
                                "{preset} {name} {w}: `{s}` has no key: {t}"
                            );
                        }
                        // A topic's name is a label: `name:` and then keys.
                        if *style == Style::Topic {
                            let bare = s.strip_suffix(':');
                            assert!(
                                bare.is_some_and(|n| topics.contains(&n)),
                                "{preset} {name} {w}: topic `{s}`: {t}"
                            );
                            assert_eq!(
                                p.segs.get(i + 2).map(|s| s.1),
                                Some(Style::Key),
                                "{preset} {name} {w}: `{s}` has no keys after it: {t}"
                            );
                        }
                    }
                    // And as text: no topic name stands alone between gaps.
                    for n in topics.iter().filter(|n| !n.is_empty()) {
                        assert!(
                            !t.contains(&format!("  {n}  ")) && !t.ends_with(&format!("  {n}")),
                            "{preset} {name} {w}: bare `{n}`: {t}"
                        );
                    }
                }
            }
        }
    }
}

/// A wide window pages as a 120-column one: the same entries on the
/// same pages, the tail pushed to the right edge.
#[test]
fn wide_windows_page_like_120_columns() {
    for preset in ["ply", "zellij"] {
        let km = Keymap::preset(preset);
        for (name, level) in levels(&km) {
            let at = |w: usize| -> Vec<Vec<Entry>> {
                pages(&level, w).into_iter().map(|p| p.shown).collect()
            };
            let base = at(120);
            let base_w: Vec<usize> = pages(&level, 120).iter().map(Page::width).collect();
            for w in [160, 200, 240] {
                assert_eq!(at(w), base, "{preset} {name} at {w}");
                // A row with a tail reaches the edge; one without (a
                // passthrough mode's) is as long as at 120.
                for (p, bw) in pages(&level, w).iter().zip(&base_w) {
                    let want = if *bw == 120 { w } else { *bw };
                    assert_eq!(p.width(), want, "{preset} {name} at {w}: {}", p.text());
                }
            }
        }
    }
}

/// Every key the row leaves out is still in the help (`?`) and in
/// `ply keys --json`, which Pluck searches.
#[test]
fn assumed_keys_are_in_the_help_and_ply_keys() {
    for preset in ["ply", "zellij"] {
        let km = Keymap::preset(preset);
        let help = crate::help::build(&km);
        let json = crate::keys::render(
            &help,
            &crate::keys::Ask {
                format: crate::keys::Format::Json,
                query: String::new(),
            },
        );
        let v: serde_json::Value = serde_json::from_str(&json).expect("json");
        // (topic, every key the row names)
        let exported: Vec<(String, Vec<String>)> = v["keys"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                (
                    r["topic"].as_str().unwrap().to_string(),
                    klug_help::expand_keys(r["keys"].as_str().unwrap()),
                )
            })
            .collect();
        let mut assumed = 0;
        for (name, level) in levels(&km) {
            // Where the level's rows are: a key mode's and a built-in's
            // under its own name, the ⌘ level's anywhere.
            let topic = match name.as_str() {
                "⌘ held" | "⌘ pinned" => "",
                "copy" => "copy mode",
                m => m,
            };
            for e in &level.assumed {
                assert!(!e.covers.is_empty(), "{preset} {name}: {e:?}");
                for k in &e.covers {
                    assumed += 1;
                    if topic.is_empty() || !km.mode_names().iter().any(|m| m == topic) {
                        assert!(help.covers(k), "{preset} {name}: {k} not in the help");
                    }
                    let found = exported
                        .iter()
                        .any(|(t, keys)| t.starts_with(topic) && keys.contains(k));
                    assert!(found, "{preset} {name}: {k} not in ply keys --json");
                }
            }
        }
        assert!(assumed > 20, "{preset}: only {assumed} keys left out");
    }
}

/// Every binding of every level is behind some entry of that level's
/// hint, on the row or left to `?` (and, by
/// `help::tests::every_binding_is_in_the_help`, in `?`).
#[test]
fn every_binding_is_reachable_in_its_levels_hint() {
    let covered = |level: &Level| -> Vec<String> {
        level
            .entries()
            .chain(&level.assumed)
            .flat_map(|e| e.covers.clone())
            .collect()
    };
    for preset in ["ply", "zellij"] {
        let km = Keymap::preset(preset);
        let alias = crate::help::aliases(&km);
        let check = |mode: Option<&str>| {
            let covered = covered(&keymap_level(&km, mode, false));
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
        let shown: Vec<String> = level.entries().flat_map(|e| e.covers.clone()).collect();
        let covered = covered(&level);
        for k in b.keys() {
            assert!(
                cells(k.short) <= 12,
                "{}: `{}` is not a word or two",
                b.name,
                k.short
            );
            for c in klug_help::expand_keys(k.keys) {
                assert!(covered.contains(&c), "{}: {c}", b.name);
                // On the row exactly when the table says so.
                assert_eq!(
                    shown.contains(&c),
                    k.hint == InHint::Shown,
                    "{}: {c}",
                    b.name
                );
            }
        }
    }
}

/// The user's report: `⌘g` then `[` drew copy mode's keys as nine pages,
/// most of them vim motions, the first only topic names. The row now
/// assumes vim: one page at 80 columns, Ply's own keys first, no cursor
/// motion; every copy-mode key is on the row or left to `?`.
#[test]
fn cmd_g_bracket_is_copy_mode_on_one_row() {
    let km = Keymap::preset("ply");
    assert_eq!(walk(&km, &[c("cmd+g")]), Ok(Walk::Mode("go".into())));
    let at = walk(&km, &[c("cmd+g"), c("[")]).unwrap();
    assert_eq!(at, Walk::Copy);
    let level = walk_level(&km, &at, false).unwrap();
    let at80 = pages(&level, 80);
    assert_eq!(
        at80.len(),
        1,
        "{:?}",
        at80.iter().map(Page::text).collect::<Vec<_>>()
    );
    let row = at80[0].text();
    assert!(
        row.starts_with("copy mode  d diff  c undiff  t trash   y,⏎ yank  q leave"),
        "{row}"
    );
    assert!(row.contains("v,V,⌃v select"), "{row}");
    assert!(row.ends_with("? keys"), "{row}");
    for w in [60, 80, 120, 200] {
        let pages = pages(&level, w);
        for p in &pages {
            let t = p.text();
            assert!(p.width() <= w, "{t}");
            for motion in ["h/j/k/l", "w/b/e", "PgUp", "⌃u/d", "H/M/L", "swap ends"] {
                assert!(!t.contains(motion), "{w}: {motion} in {t}");
            }
        }
        let shown: Vec<String> = pages
            .iter()
            .flat_map(|p| p.shown.iter().flat_map(|e| e.covers.clone()))
            .collect();
        let left: Vec<String> = level
            .assumed
            .iter()
            .flat_map(|e| e.covers.clone())
            .collect();
        for k in COPY_MODE.keys() {
            for c in klug_help::expand_keys(k.keys) {
                assert!(shown.contains(&c) || left.contains(&c), "{w}: {c}");
            }
        }
    }
    // Wide: the topics' names come back, and the way out.
    let wide = pages(&level, 120);
    assert_eq!(wide.len(), 1);
    assert!(
        wide[0]
            .text()
            .starts_with("copy mode  file: d diff  c undiff  t trash   leave: y,⏎ yank"),
        "{}",
        wide[0].text()
    );
    assert!(wide[0].text().ends_with("? all keys  Esc back"));
}

/// ⌘ held: the first page starts with the four groups, spelled as Kludge
/// spells a prefix; then the topics' keys under their names, which `.`
/// (⌘.) pages through. What a Mac or vim user assumes is left to ⌘?.
#[test]
fn the_cmd_level_starts_with_its_groups() {
    let km = Keymap::preset("ply");
    let level = keymap_level(&km, None, false);
    let names: Vec<&str> = level.topics.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["pane", "move", "tab", "find", "ai", "window"]);
    for w in [80, 120, 200] {
        let p = pages(&level, w);
        let first = p[0].text();
        assert!(
            first.starts_with("⌘  p +panes  t +tabs  s +sessions  g +go"),
            "{first}"
        );
        assert!(
            first.contains("⌘. 1/") || first.contains("⌘. more (1/"),
            "{first}"
        );
        assert!(first.contains("⌘? "), "{first}");
        assert!(
            p.iter()
                .any(|p| p.text().contains("pane: d/P split →/↓  w close")),
            "{w}"
        );
    }
    // Eight pages at 80 before; the bare-word index and the assumed keys
    // gone, six. Three at 120 and wider.
    assert_eq!(pages(&level, 80).len(), 6);
    assert_eq!(pages(&level, 120).len(), 3);
    // Short forms: the letters say focus, the arrows are assumed; `?`
    // and `:` without their unshifted twins (in the tail, or left out).
    let text: Vec<String> = level.entries().map(Entry::text).collect();
    assert!(text.contains(&"h/j/k/l focus".to_string()), "{text:?}");
    assert!(text.contains(&"←/↓/↑/→ resize".to_string()), "{text:?}");
    assert!(text.contains(&": palette".to_string()), "{text:?}");
    let left: Vec<String> = level.assumed.iter().map(Entry::text).collect();
    for e in [
        "⇧←/↓/↑/→ focus",
        "; palette",
        "?,/ help",
        ". keys",
        "⌃f fullscreen",
    ] {
        assert!(left.contains(&e.to_string()), "{e} not assumed: {left:?}");
    }
    // Pinned (⌘. then ⌘ let go): plain Tab pages, Esc closes.
    let pinned = keymap_level(&km, None, true);
    assert_eq!(pinned.more.as_deref(), Some("Tab"));
    assert_eq!(pinned.footer, "Esc close");
}

/// In a key mode the arrows of a direction the letters say are assumed
/// too, but `=` and `+` are two presses there (no ⌘ held), so both show.
#[test]
fn key_modes_drop_arrow_twins_but_keep_shifted_keys() {
    let km = Keymap::preset("ply");
    let resize = keymap_level(&km, Some("resize"), false);
    let text: Vec<String> = resize.entries().map(Entry::text).collect();
    assert!(text.contains(&"h/j/k/l resize".to_string()), "{text:?}");
    assert!(
        resize.assumed.iter().any(|e| e.text() == "←/↓/↑/→ resize"),
        "{:?}",
        resize.assumed
    );
    assert!(text.contains(&"+,= grow".to_string()), "{text:?}");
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
        assumed: vec![],
        more: Some("Tab".into()),
        help: Some("?".into()),
        footer: "Esc back".into(),
    };
    let p = pages(&level, 60);
    assert!(p.len() >= 3);
    assert!(
        p[0].text().starts_with("T  one: k0 word  k1 word"),
        "{}",
        p[0].text()
    );
    for pg in &p {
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
    // The first page is keys too, so it has no room for the long words.
    assert!(p[0].text().ends_with(&format!("Tab 1/{n}  ? keys")));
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

/// Peek shipped on the last page of `⌘g`, behind Tab: the hint was
/// opened, showed neither `p` nor `P`, and the feature looked missing.
/// The group is laid out in runs (find, another pane, this pane's
/// commands, the AI, recall, looks); a key added to it is placed in its
/// run and this row is read again.
#[test]
fn go_reads_in_runs_with_peek_on_its_first_page() {
    let km = Keymap::preset("ply");
    let go = keymap_level(&km, Some("go"), false);
    let rows: Vec<String> = pages(&go, 80)
        .iter()
        .map(|p| p.text().trim_end().to_string())
        .collect();
    assert_eq!(
        rows,
        [
            "⌘g go  f files  g ripgrep  / search  [ copy mode  p/P peek       Tab 1/3  ? keys",
            "⌘g go  n last notice  k/j prompt ↑/↓  y copy output  a/i AI →/↓  Tab 2/3  ? keys",
            "⌘g go  x fix last  r history  d dirs  t themes                   Tab 3/3  ? keys",
        ]
    );
    for width in [100, 120, 200] {
        let first = pages(&go, width).remove(0).text();
        assert!(first.contains("p/P peek"), "width {width}: {first}");
    }
}
