use super::*;
use klug_help::{Section, expand_keys};
use tatami_config::Config;

fn keymap() -> Keymap<Action> {
    Config::default().keymap().0
}

fn help() -> Help {
    build(&keymap(), "alt")
}

/// Every key a row stands for: its keys, and those it names after
/// "(also ...)".
fn keys_of(r: &Row) -> Vec<String> {
    let mut v = expand_keys(&r.keys);
    if let Some(also) = r
        .what
        .split_once(" (also ")
        .and_then(|(_, a)| a.strip_suffix(')'))
    {
        v.extend(expand_keys(also));
    }
    v
}

fn topic_names(h: &Help) -> Vec<String> {
    h.topics(None).into_iter().map(|t| t.name).collect()
}

#[test]
fn the_topic_tree() {
    let km = keymap();
    let h = build(&km, "alt");
    assert_eq!(
        topic_names(&h),
        [
            "Type",
            "windows",
            "layout",
            "workspaces",
            "more",
            "modes",
            "alt+m  move",
            "alt+r  resize",
            "alt+s  service",
            "alt+w  workspaces",
            "alt+o  overview",
            "chooser",
            "own workspace",
            "rules",
            "in a terminal",
        ]
    );
    // Here is the place the help was opened from.
    assert_eq!(here(&km, Place::Normal), "windows");
    assert_eq!(here(&km, Place::Mode("move")), "alt+m  move");
    assert_eq!(here(&km, Place::Overview), "alt+o  overview");
    assert_eq!(here(&km, Place::Chooser), "chooser");
    for p in [
        Place::Normal,
        Place::Mode("resize"),
        Place::Overview,
        Place::Chooser,
    ] {
        let t = h.topics(Some(&here(&km, p)));
        assert!(t[0].here, "{p:?}: {:?}", t[0]);
        assert!(t[0].count > 0);
    }
    // The modes topic: each mode one line, with its count, and the keys
    // that leave.
    let modes: Vec<(String, String)> = h
        .topic_rows(topic::MODES)
        .iter()
        .map(|r| (r.keys.clone(), r.what.clone()))
        .collect();
    assert_eq!(
        modes,
        [
            ("alt+m".into(), "move: 9 keys".into()),
            ("alt+r".into(), "resize: 7 keys".into()),
            ("alt+s".into(), "service: 7 keys".into()),
            ("alt+w".into(), "workspaces: 13 keys".into()),
            ("esc, enter".into(), "leave a mode, back to normal".into()),
        ]
    );
}

#[test]
fn every_binding_of_the_keymap_is_in_the_help_once() {
    let km = keymap();
    let h = build(&km, "alt");
    let mut n = 0;
    for (chord, _) in km.direct().iter() {
        let k = chord.to_string();
        let rows: Vec<&Row> = h
            .rows()
            .into_iter()
            // The own-workspace topic and the overview's last row repeat
            // keys where they belong to their story; listed once
            // elsewhere.
            .filter(|r| {
                r.section == Section::Product
                    && r.group != topic::OWN_WORKSPACE
                    && r.group != overview_topic(&km)
                    && keys_of(r).contains(&k)
            })
            .collect();
        assert_eq!(rows.len(), 1, "{k}: {rows:?}");
        n += 1;
    }
    for m in km.modes() {
        let group = mode_topic(&km, m);
        for (chord, actions) in km.mode(m).into_iter().flat_map(|mm| mm.iter()) {
            let k = mode_key(chord);
            let chrome = actions.iter().all(|a| matches!(a, Action::Normal));
            let found = h
                .rows()
                .iter()
                .filter(|r| {
                    (if chrome {
                        r.what.starts_with("leave a mode")
                    } else {
                        r.group == group
                    }) && keys_of(r).contains(&k)
                })
                .count();
            assert_eq!(found, 1, "{m}: {k}");
            n += 1;
        }
    }
    assert!(n > 60, "the default keymap has {n} bindings");
}

#[test]
fn a_user_rebinding_and_a_user_binding_are_in_their_topics() {
    let mut km = keymap();
    for (k, a) in [("alt+f", "close"), ("alt+g", "flatten-workspace-tree")] {
        km.bind(
            None,
            KeyChord::parse(k).unwrap(),
            Action::parse_chain(a).unwrap(),
        );
    }
    let h = build(&km, "alt");
    let close: Vec<&Row> = h
        .topic_rows(topic::WINDOWS)
        .into_iter()
        .filter(|r| r.what == "close")
        .collect();
    assert_eq!(close.len(), 1);
    assert_eq!(close[0].keys, "alt+f");
    assert!(
        !h.rows()
            .iter()
            .any(|r| r.what.starts_with("fill the screen")),
        "alt+f no longer fills the screen"
    );
    assert!(
        h.topic_rows(topic::LAYOUT)
            .iter()
            .any(|r| r.keys == "alt+g" && r.what.starts_with("flatten"))
    );
}

#[test]
fn a_mode_no_chord_reaches_still_has_its_line() {
    let mut km = keymap();
    km.bind(
        Some("extra"),
        KeyChord::parse("x").unwrap(),
        Action::parse_chain("flatten-workspace-tree").unwrap(),
    );
    let h = build(&km, "alt");
    assert!(
        h.topic_rows(topic::MODES)
            .iter()
            .any(|r| r.keys == "tatami mode extra" && r.what == "extra: 1 key")
    );
    let f = h.filter("extra");
    assert!(f.covers("x"), "{f:?}");
    assert!(
        h.topic_rows("extra (tatami mode extra)")
            .iter()
            .any(|r| r.keys == "x")
    );
}

#[test]
fn an_unbound_key_has_no_row() {
    let mut km = keymap();
    for k in ["alt+t", "alt+b", "alt+v"] {
        km.bind(None, KeyChord::parse(k).unwrap(), Vec::new());
    }
    let h = build(&km, "alt");
    assert!(!h.rows().iter().any(|r| r.what.starts_with("float")));
    assert!(!h.rows().iter().any(|r| r.what.starts_with("split:")));
    assert!(h.rows().iter().any(|r| r.what.starts_with("flip")));
}

#[test]
fn numbered_workspace_keys_fold_into_one_row() {
    // Workspaces are named (1.11.0): the default keymap has none; a
    // keymap that binds some shows them on one row.
    assert!(!help().covers("alt+1"));
    let mut km = keymap();
    for d in 1..=3 {
        km.bind(
            None,
            KeyChord::parse(&format!("alt+{d}")).unwrap(),
            Action::parse_chain(&format!("workspace {d}")).unwrap(),
        );
    }
    let k = keys(&km, "alt");
    let row = k
        .help
        .rows()
        .into_iter()
        .find(|r| r.keys == "alt+1-3")
        .unwrap();
    assert_eq!(row.what, "workspace 1-3");
    assert_eq!(k.word(row), "workspace 1-3");
}

#[test]
fn one_action_per_row_in_plain_words() {
    let k = keys(&keymap(), "alt");
    let h = &k.help;
    let row = |key: &str| {
        let v: Vec<&Row> = h.rows().into_iter().filter(|r| r.keys == key).collect();
        assert_eq!(v.len(), 1, "{key}");
        (v[0].what.clone(), k.word(v[0]))
    };
    assert_eq!(
        row("alt+b"),
        (
            "split: next window beside this one".into(),
            "split beside".into()
        )
    );
    assert_eq!(
        row("alt+v"),
        (
            "split: next window below this one".into(),
            "split below".into()
        )
    );
    assert_eq!(
        row("alt+n/p"),
        ("next / previous window".into(), "next/previous".into())
    );
    assert_eq!(
        row("alt+h/j/k/l"),
        ("focus left / down / up / right".into(), "focus".into())
    );
    assert_eq!(
        row("alt+shift+h/j/k/l").0,
        "move left / down / up / right (also alt+shift+left/down/up/right)"
    );
    // Plain words, not the command a key runs.
    for r in h.rows() {
        for cmd in ["move-node", "workspace-new", "dfs-", "balance-sizes", "-50"] {
            assert!(!r.what.contains(cmd) || r.group == topic::TERMINAL, "{r:?}");
        }
    }
    // Every row's word is short: a word or two.
    for r in h.rows() {
        let w = k.word(r);
        assert!(w.split_whitespace().count() <= 3, "{r:?}: {w}");
    }
}

#[test]
fn own_workspace_sits_beside_the_window_moves_not_at_the_end() {
    let h = help();
    let rows: Vec<(String, String)> = h
        .topic_rows(topic::WINDOWS)
        .iter()
        .map(|r| (r.keys.clone(), r.what.clone()))
        .collect();
    let at = |k: &str| rows.iter().position(|r| r.0 == k).unwrap_or(usize::MAX);
    assert_eq!(
        rows[at("alt+shift+w")].1,
        "move alone to a workspace of its app's name"
    );
    assert_eq!(
        at("alt+shift+w"),
        at("alt+shift+m") + 1,
        "right after move to a workspace: {rows:?}"
    );
    // The overview lists ctrl+o beside ⇧Enter.
    let ov = tables::overview_rows();
    let o = ov.iter().position(|r| r.0 == "ctrl+o").expect("listed");
    assert_eq!(ov[o - 1].0, "⇧Enter", "{ov:?}");
}

#[test]
fn typing_own_lists_how_each_program_gets_its_own_workspace() {
    let h = help();
    let rows: Vec<(String, String)> = h
        .topic_rows(topic::OWN_WORKSPACE)
        .iter()
        .map(|r| (r.keys.clone(), r.what.clone()))
        .collect();
    let keys: Vec<&str> = rows.iter().map(|r| r.0.as_str()).collect();
    assert_eq!(
        keys,
        [
            "new_window",
            "ask",
            "later windows",
            "empty",
            "new_window = \"own-workspace\"",
            "new_window = \"tile\"",
            "tatami rule add <app>",
            "alt+shift+m",
            "alt+shift+w",
            "alt+w then arrows",
        ],
        "{rows:?}"
    );
    let f = h.filter("own");
    assert!(
        f.rows()
            .iter()
            .filter(|r| r.group == topic::OWN_WORKSPACE)
            .count()
            >= 10,
        "typing own lists it all"
    );
}

#[test]
fn the_words_looked_for_find_keys_list_keys_and_commands() {
    let h = help();
    for (word, row) in [
        ("move", "move to the monitor left / down / up / right"),
        (
            "monitor",
            "move workspace to the monitor left / down / up / right",
        ),
        ("split", "split: next window beside this one"),
        ("fill", "fill the screen, and back"),
        ("resize", "resize: narrower / taller / shorter / wider"),
        ("balance", "balance sizes: even them out"),
        ("layout", "layout: accordion"),
        ("float", "float, or tile again"),
        ("new workspace", "new workspace (asks its name)"),
        ("spread", "spread: one window per workspace (laptop: auto)"),
        ("laptop", "spread: one window per workspace (laptop: auto)"),
        ("rule", "<app>: its windows open as any other's again"),
        ("app", "always open this window's app here"),
        ("chooser", "put the program there"),
    ] {
        assert!(
            h.filter(word).rows().iter().any(|r| r.what == row),
            "{word}: {row}"
        );
    }
    let found = |q: &str, group: &str, keys: &str| {
        h.filter(q)
            .rows()
            .iter()
            .any(|r| r.group == group && r.keys == keys)
    };
    // The overview's own keys, from the table its handler reads.
    let list = "alt+o  overview";
    assert!(found("rename", list, "ctrl+r  ="));
    assert!(found("label", list, "ctrl+r  ="));
    assert!(found("new", list, "ctrl+n  +"));
    assert!(found("delete", list, "ctrl+d  -"));
    assert!(found("search", list, "/  Space"));
    assert!(found("app", list, "ctrl+p"));
    assert!(found("close", list, "q  ⇧⌫"));
    assert!(found("list", list, "?"));
    assert!(found("every key", list, "alt+/"));
    assert_eq!(
        h.topic_rows(list).len(),
        tables::OVERVIEW_WORDS.len() + 2,
        "the table, any other key, and alt+/"
    );
    let ws = "alt+w  workspaces";
    for (q, k) in [("new", "c"), ("rename", "r"), ("delete", "d")] {
        assert!(found(q, ws, k), "{q}");
    }
    // The commands, each of which parses.
    let t = topic::TERMINAL;
    for (cmd, _) in TERMINAL {
        assert!(Action::parse(&[cmd]).is_ok(), "{cmd}");
        assert!(found(cmd, t, &format!("tatami {cmd}")), "{cmd}");
    }
    assert!(found("monitor label", t, "tatami rename-monitor"));
    assert!(found("rule", topic::RULES, "tatami rule add"));
    assert!(found("keys", "", "tatami keys [query]"));
}

#[test]
fn a_mode_s_name_lists_its_keys() {
    let h = help();
    let f = h.filter("resize");
    for k in ["+, -", "=", "h/j/k/l"] {
        assert!(
            f.topic_rows("alt+r  resize").iter().any(|r| r.keys == k),
            "{k}: {f:?}"
        );
    }
    let f = h.filter("upgrade");
    let hits: Vec<(&str, &str)> = f
        .rows()
        .iter()
        .map(|r| (r.group.as_str(), r.keys.as_str()))
        .collect();
    assert_eq!(hits, [("alt+s  service", "u")]);
}

#[test]
fn keys_export_carries_every_binding_as_json_and_tsv() {
    let mut km = keymap();
    km.bind(
        None,
        KeyChord::parse("alt+g").unwrap(),
        Action::parse_chain("flatten-workspace-tree").unwrap(),
    );
    let h = build(&km, "alt");
    let json = export(&km, "alt", Format::Json, "");
    assert!(json.ends_with("}\n"));
    let v: serde_json::Value = serde_json::from_str(&json).expect("parses");
    assert_eq!(v["schema"], 1);
    assert_eq!(v["product"], "tatami");
    let rows = v["keys"].as_array().unwrap();
    assert_eq!(rows.len(), h.rows().len());
    let all: Vec<String> = rows
        .iter()
        .flat_map(|r| {
            let row = Row {
                section: Section::Product,
                group: String::new(),
                keys: r["keys"].as_str().unwrap().to_string(),
                what: r["what"].as_str().unwrap().to_string(),
            };
            keys_of(&row)
        })
        .collect();
    for (mode, chord, actions) in km.bindings() {
        let k = match mode {
            None => chord.to_string(),
            Some(_) => mode_key(chord),
        };
        let _ = actions;
        assert!(all.contains(&k), "{k} ({mode:?}) not in the JSON");
    }
    assert!(all.contains(&"alt+g".to_string()));
    for r in rows {
        for f in ["keys", "what", "topic", "section"] {
            assert!(r[f].is_string(), "{f}: {r}");
        }
    }
    let tsv = export(&km, "alt", Format::Tsv, "");
    let lines: Vec<&str> = tsv.lines().collect();
    assert_eq!(lines[0], "keys\twhat\ttopic\tsection");
    assert_eq!(lines.len(), h.rows().len() + 1);
    for l in &lines {
        assert_eq!(l.split('\t').count(), 4, "{l:?}");
    }
    // A query narrows it as typing does.
    let few = export(&km, "alt", Format::Tsv, "upgrade");
    assert_eq!(few.lines().count(), 2, "{few}");
    assert!(few.contains("hot") || few.contains("upgrade"));
    let text = export(&km, "alt", Format::Text, "flatten");
    assert!(text.contains("alt+g"), "{text}");
}
