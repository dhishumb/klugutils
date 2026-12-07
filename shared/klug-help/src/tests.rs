use super::*;

fn sample() -> Help {
    let mut h = Help::new("Demo", "alt");
    // Added out of order on purpose: the sections still come out in ORDER.
    h.product("alt+w  workspaces", "h", "previous workspace");
    h.shared(
        Common::Focus,
        "window",
        &["alt+h", "alt+j", "alt+k", "alt+l"],
    );
    h.typed("alt+o /", "search windows and keys");
    h.product("", "alt+f", "fullscreen");
    h.shared(Common::Help, "", &["alt+/"]);
    h.product("alt+w  workspaces", "l", "next workspace");
    h
}

#[test]
fn sections_come_out_in_the_one_order() {
    let h = sample();
    assert_eq!(h.sections(), Section::ORDER.to_vec());
    let order: Vec<Section> = h.rows().iter().map(|r| r.section).collect();
    let mut sorted = order.clone();
    sorted.sort();
    assert_eq!(order, sorted);
}

#[test]
fn groups_stay_together_in_first_seen_order() {
    let h = sample();
    let product: Vec<(&str, &str)> = h
        .rows()
        .iter()
        .filter(|r| r.section == Section::Product)
        .map(|r| (r.group.as_str(), r.keys.as_str()))
        .collect();
    assert_eq!(
        product,
        vec![
            ("alt+w  workspaces", "h"),
            ("alt+w  workspaces", "l"),
            ("", "alt+f"),
        ]
    );
}

#[test]
fn the_render_is_the_picture() {
    let text = sample().render(80);
    let want = "\
Type
  alt+o /      search windows and keys
Shared keys (leader: alt)
  alt+h/j/k/l  focus window left / down / up / right
  alt+/        this help (type to filter)
Demo keys
  alt+w  workspaces
    h          previous workspace
    l          next workspace
  alt+f        fullscreen
";
    assert_eq!(text, want);
}

#[test]
fn the_filter_narrows_by_every_word() {
    let h = sample();
    assert_eq!(h.filter("").rows().len(), h.rows().len());
    let f = h.filter("WORKSPACE next");
    let keys: Vec<&str> = f.rows().iter().map(|r| r.keys.as_str()).collect();
    assert_eq!(keys, vec!["l"]);
    // A group's name and a section's title are searched too.
    assert_eq!(h.filter("workspaces").rows().len(), 2);
    assert_eq!(h.filter("shared").rows().len(), 2);
    assert!(h.filter("nothing like this").is_empty());
    // The filtered help keeps the one order and its headings.
    let text = h.filter("focus").render(80);
    assert!(text.starts_with("Shared keys (leader: alt)\n"), "{text}");
}

#[test]
fn shared_wording_is_one_text_and_skips_an_empty_noun() {
    assert_eq!(
        Common::Focus.what("pane"),
        "focus pane left / down / up / right"
    );
    assert_eq!(Common::Number.what(""), "go to 1-9");
    assert_eq!(Common::Number.what("workspace"), "go to workspace 1-9");
    assert_eq!(Common::Quit.what("anything"), "quit");
    let mut h = Help::new("X", "");
    h.shared::<&str>(Common::Close, "tab", &[]);
    assert!(h.is_empty());
    h.shared(Common::Close, "tab", &["q"]);
    assert_eq!(h.title(Section::Shared), "Shared keys");
}

#[test]
fn keys_fold_and_expand_back() {
    assert_eq!(
        join_keys(&["alt+h", "alt+j", "alt+k", "alt+l"]),
        "alt+h/j/k/l"
    );
    assert_eq!(
        join_keys(&(1..=9).map(|d| format!("alt+{d}")).collect::<Vec<_>>()),
        "alt+1-9"
    );
    assert_eq!(join_keys(&["1", "2"]), "1/2");
    assert_eq!(join_keys(&["cmd+?", "cmd+/"]), "cmd+?, cmd+/");
    assert_eq!(join_keys(&["alt+w h", "alt+w l"]), "alt+w h/l");
    assert_eq!(join_keys(&["F1", "cmd+?"]), "F1, cmd+?");
    assert_eq!(join_keys(&["-", "+"]), "-, +");
    // A fold that would not read back is listed (`+/=` reads as `+`, `+=`).
    assert_eq!(join_keys(&["+", "="]), "+, =");
    assert_eq!(join_keys(&["cmd++", "cmd+="]), "cmd++, cmd+=");
    for keys in [
        vec!["alt+h", "alt+j", "alt+k", "alt+l"],
        vec!["alt+shift+left", "alt+shift+right"],
        vec!["cmd+?", "cmd+/"],
        vec!["alt+1", "alt+2", "alt+3"],
        vec!["alt+w h", "alt+w l"],
        vec!["-", "+", "="],
        vec!["/"],
    ] {
        assert_eq!(expand_keys(&join_keys(&keys)), keys, "{keys:?}");
    }
}

#[test]
fn covers_finds_a_key_inside_a_fold() {
    let h = sample();
    for k in ["alt+h", "alt+l", "alt+/", "alt+f", "h", "l"] {
        assert!(h.covers(k), "{k}");
    }
    assert!(!h.covers("alt+x"));
}

#[test]
fn a_narrow_render_cuts_text_not_keys() {
    let text = sample().render(30);
    assert!(text.lines().all(|l| l.chars().count() <= 30), "{text}");
    assert!(text.contains("  alt+h/j/k/l  focus window..."), "{text}");
}
