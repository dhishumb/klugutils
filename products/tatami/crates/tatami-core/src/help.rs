//! The key help (`alt+/`): every product's one layout
//! (docs/plans/help-across-products.md), built from the keymap each time it
//! opens so it cannot drift from the bindings. What you can type first,
//! then the keys every klugutils product has (only the leader differs),
//! then tatami's own: the other direct chords, then each mode's keys.
//! Typing filters it ([`klug_help::Help::filter`]).

use klug_help::{Common, Help, Line, either};
use tatami_keymap::{KeyChord, KeyName, Keymap, Mods};
use tatami_protocol::{Action, Dir, WorkspaceTarget};

use crate::platform::{OverlayContent, OverlayRow};

/// The help sheet's text is cut here; long command chains end in `...`.
const DESC_MAX: usize = 80;

/// The help for `km`, whose leader reads `leader` (`alt`).
pub fn build(km: &Keymap<Action>, leader: &str) -> Help {
    let mut h = Help::new("Tatami", leader);
    typed(&mut h, km);
    let mut product: Vec<(KeyChord, String)> = Vec::new();
    // In the order the buckets first appear.
    let mut shared: Vec<SharedRow> = Vec::new();
    for (chord, actions) in km.direct().iter() {
        match common(actions) {
            Some((c, noun, order)) => {
                let order = if c == Common::Resize {
                    arrow_rank(chord)
                } else {
                    order
                };
                let b = Bucket::of(chord);
                let key = chord.to_string();
                match shared.iter_mut().find(|s| s.common == c && s.bucket == b) {
                    Some(s) => s.keys.push((order, key)),
                    None => shared.push(SharedRow {
                        common: c,
                        noun,
                        bucket: b,
                        keys: vec![(order, key)],
                    }),
                }
            }
            None => product.push((*chord, what(km, actions))),
        }
    }
    for c in Common::ALL {
        for s in shared.iter_mut().filter(|s| s.common == c) {
            s.keys.sort_by_key(|k| k.0);
            let keys: Vec<&str> = s.keys.iter().map(|k| k.1.as_str()).collect();
            h.shared(c, s.noun, &keys);
        }
    }
    for (keys, what) in fold(&product, |c| c.to_string()) {
        h.product("", &keys, &what);
    }
    // Esc / Enter leave every mode: one row, not one per mode.
    let mut chrome: Vec<String> = Vec::new();
    for m in km.modes() {
        let Some(map) = km.mode(m) else { continue };
        let group = group_name(km, m);
        let mut rows: Vec<(KeyChord, String)> = Vec::new();
        for (chord, actions) in map.iter() {
            if actions.iter().all(|a| matches!(a, Action::Normal)) {
                let k = mode_key(chord);
                if !chrome.contains(&k) {
                    chrome.push(k);
                }
                continue;
            }
            rows.push((*chord, what(km, actions)));
        }
        for (keys, what) in fold(&rows, mode_key) {
            h.product(&group, &keys, &what);
        }
    }
    if !chrome.is_empty() {
        h.product("", &either(&chrome), "leave a mode, back to normal");
    }
    h
}

/// What can be typed into: this help, the desk's search and the CLI.
fn typed(h: &mut Help, km: &Keymap<Action>) {
    h.typed("type", "filter this list (Backspace edits, Esc clears)");
    let overview = km
        .direct()
        .iter()
        .find(|(_, a)| matches!(a, [Action::Overview(None)]))
        .map(|(c, _)| c.to_string());
    if let Some(k) = overview {
        h.typed(
            &format!("{k}, then /"),
            "search every window and key on the desk",
        );
    }
    h.typed(
        "tatami <command>",
        "in a terminal: any command (focus left, workspace web, ...)",
    );
}

/// A direct binding's place in the shared section: which common key, its
/// noun and its place among its siblings (left, down, up, right; 1-9).
fn common(actions: &[Action]) -> Option<(Common, &'static str, u8)> {
    let dir = |d: &Dir| match d {
        Dir::Left => 0,
        Dir::Down => 1,
        Dir::Up => 2,
        Dir::Right => 3,
    };
    Some(match actions {
        [Action::Help] => (Common::Help, "", 0),
        [Action::Focus { dir: d, .. }] => (Common::Focus, "window", dir(d)),
        [Action::Move { dir: d }] => (Common::Move, "window", dir(d)),
        [Action::Resize { .. }] => (Common::Resize, "window", 0),
        [
            Action::Workspace {
                target: WorkspaceTarget::Name(n),
                ..
            },
        ] if n.len() == 1 && n.as_bytes()[0].is_ascii_digit() => {
            (Common::Number, "workspace", n.as_bytes()[0])
        }
        [Action::FocusDfs { next }] => (Common::NextPrev, "window", u8::from(!next)),
        [Action::Fullscreen(_)] => (Common::Fullscreen, "", 0),
        [Action::Close] => (Common::Close, "window", 0),
        [Action::Quit] => (Common::Quit, "", 0),
        _ => return None,
    })
}

/// A binding's text: the command words, or for a chord that opens a mode
/// (`+workspaces`) a pointer to that mode's group below.
fn what(km: &Keymap<Action>, actions: &[Action]) -> String {
    let d = km.describe(actions);
    match d.strip_prefix('+') {
        Some(mode) => format!("{mode}: the keys below"),
        None => d,
    }
}

/// Arrows and hjkl in the order the shared wording names them: left,
/// down, up, right.
fn arrow_rank(c: &KeyChord) -> u8 {
    match c.key {
        KeyName::Left | KeyName::Char('h') => 0,
        KeyName::Down | KeyName::Char('j') => 1,
        KeyName::Up | KeyName::Char('k') => 2,
        KeyName::Right | KeyName::Char('l') => 3,
        _ => 4,
    }
}

/// One shared row being gathered: its keys with their place among them.
struct SharedRow {
    common: Common,
    noun: &'static str,
    bucket: Bucket,
    keys: Vec<(u8, String)>,
}

/// Digit keys whose text ends in their digit, folded into one row at `at`.
struct DigitRun {
    mods: Mods,
    stem: String,
    at: usize,
    keys: Vec<String>,
    digits: Vec<char>,
}

/// Shared keys fold only within one set of modifiers and one kind of key,
/// so `alt+h/j/k/l` and `alt+shift+left/...` stay two rows.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Bucket(Mods, bool);

impl Bucket {
    fn of(c: &KeyChord) -> Self {
        Bucket(c.mods, matches!(c.key, KeyName::Char(_)))
    }
}

/// A mode key as the sheet shows it (`H` for shift+h).
fn mode_key(c: &KeyChord) -> String {
    c.display_relative(Mods::NONE)
}

/// `alt+w  workspaces`: the chords that reach a mode, then its name.
fn group_name(km: &Keymap<Action>, mode: &str) -> String {
    let path: Vec<String> = km.mode_path(mode).iter().map(|c| c.to_string()).collect();
    if path.is_empty() {
        format!("{mode} (from the CLI)")
    } else {
        format!("{}  {mode}", path.join(" "))
    }
}

/// Rows whose text ends in the digit of their key fold into one
/// (`alt+shift+1-9  move-node-to-workspace 1-9`); the rest stay as they are.
fn fold(rows: &[(KeyChord, String)], key: impl Fn(&KeyChord) -> String) -> Vec<(String, String)> {
    let mut runs: Vec<DigitRun> = Vec::new();
    let mut out: Vec<(String, String)> = Vec::new();
    for (chord, what) in rows {
        if let KeyName::Char(d @ '0'..='9') = chord.key
            && let Some(stem) = what.strip_suffix(d)
            && stem.ends_with(' ')
        {
            match runs
                .iter_mut()
                .find(|r| r.mods == chord.mods && r.stem == stem)
            {
                Some(r) => {
                    r.keys.push(key(chord));
                    r.digits.push(d);
                }
                None => {
                    runs.push(DigitRun {
                        mods: chord.mods,
                        stem: stem.to_string(),
                        at: out.len(),
                        keys: vec![key(chord)],
                        digits: vec![d],
                    });
                    out.push((String::new(), String::new()));
                }
            }
            continue;
        }
        out.push((key(chord), what.clone()));
    }
    for DigitRun {
        stem,
        at,
        keys,
        digits,
        ..
    } in runs
    {
        let joined = klug_help::join_keys(&keys);
        let tail = match digits.as_slice() {
            [one] => one.to_string(),
            _ if joined.ends_with(&format!("{}-{}", digits[0], digits[digits.len() - 1])) => {
                format!("{}-{}", digits[0], digits[digits.len() - 1])
            }
            _ => digits
                .iter()
                .map(char::to_string)
                .collect::<Vec<_>>()
                .join("/"),
        };
        out[at] = (joined, format!("{stem}{tail}"));
    }
    out
}

/// The help while it is open: the rows, built once on open, and the text
/// typed to filter them.
pub struct HelpView {
    pub help: Help,
    pub query: String,
}

impl HelpView {
    pub fn new(km: &Keymap<Action>, leader: &str) -> Self {
        Self {
            help: build(km, leader),
            query: String::new(),
        }
    }

    pub fn content(&self) -> OverlayContent {
        content(&self.help, &self.query)
    }
}

/// The sheet for `help` filtered by `query`: one line per row of the
/// layout, headings in the second accent, as many columns as fit.
pub fn content(help: &Help, query: &str) -> OverlayContent {
    let shown = help.filter(query);
    let text = shown.render(usize::MAX);
    let mut rows: Vec<OverlayRow> = shown
        .lines()
        .iter()
        .zip(text.lines())
        .map(|(l, t)| OverlayRow {
            key: String::new(),
            desc: t.to_string(),
            prefix: matches!(l, Line::Heading(_) | Line::Group(_)),
            command: Vec::new(),
        })
        .collect();
    if rows.is_empty() {
        rows.push(OverlayRow {
            key: String::new(),
            desc: "no key matches; Backspace edits, Esc clears".into(),
            prefix: false,
            command: Vec::new(),
        });
    }
    let title = if query.is_empty() {
        "keys".to_string()
    } else {
        let n = shown.rows().len();
        format!(
            "keys: {query}  ({n} match{})",
            if n == 1 { "" } else { "es" }
        )
    };
    OverlayContent {
        title,
        exit_hint: "type to filter  ·  Esc  close".into(),
        rows,
        columns: None,
        max_desc: Some(DESC_MAX),
        list: true,
        info: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use klug_help::{Section, expand_keys};
    use tatami_config::Config;

    fn keymap() -> Keymap<Action> {
        Config::default().keymap().0
    }

    fn help() -> Help {
        build(&keymap(), "alt")
    }

    #[test]
    fn sections_come_out_in_the_shared_order_with_type_first() {
        let h = help();
        assert_eq!(h.sections(), Section::ORDER.to_vec());
        assert_eq!(h.rows()[0].section, Section::Type);
        let order: Vec<Section> = h.rows().iter().map(|r| r.section).collect();
        assert!(order.windows(2).all(|w| w[0] <= w[1]));
    }

    #[test]
    fn every_binding_of_the_keymap_is_in_the_help() {
        let km = keymap();
        let h = build(&km, "alt");
        let mut n = 0;
        for (chord, _) in km.direct().iter() {
            assert!(h.covers(&chord.to_string()), "{chord}");
            n += 1;
        }
        for m in km.modes() {
            let group = group_name(&km, m);
            for (chord, actions) in km.mode(m).into_iter().flat_map(|mm| mm.iter()) {
                let k = mode_key(chord);
                let chrome = actions.iter().all(|a| matches!(a, Action::Normal));
                let found = h
                    .rows()
                    .iter()
                    .any(|r| (chrome || r.group == group) && expand_keys(&r.keys).contains(&k));
                assert!(found, "{m}: {k}");
                n += 1;
            }
        }
        assert!(n > 60, "the default keymap has {n} bindings");
    }

    #[test]
    fn shared_keys_use_the_common_wording_and_fold() {
        let h = help();
        let shared: Vec<(&str, &str)> = h
            .rows()
            .iter()
            .filter(|r| r.section == Section::Shared)
            .map(|r| (r.keys.as_str(), r.what.as_str()))
            .collect();
        assert!(shared.contains(&("alt+/", "this help (type to filter)")));
        assert!(shared.contains(&("alt+h/j/k/l", "focus window left / down / up / right")));
        // Workspaces are named (1.11.0): the default keymap has no
        // numbered workspace keys, so the help lists none. The rows come
        // from the table: a keymap that binds some shows them, folded.
        assert!(!h.covers("alt+1"));
        let mut km = keymap();
        for d in 1..=3 {
            km.bind(
                None,
                KeyChord::parse(&format!("alt+{d}")).unwrap(),
                Action::parse_chain(&format!("workspace {d}")).unwrap(),
            );
        }
        let h = build(&km, "alt");
        assert!(h.rows().iter().any(|r| r.keys == "alt+1-3"));
        assert!(!h.covers("alt+4"));
    }

    #[test]
    fn modes_are_groups_named_by_their_chord() {
        let h = help();
        let groups: Vec<&str> = h
            .rows()
            .iter()
            .filter(|r| !r.group.is_empty())
            .map(|r| r.group.as_str())
            .fold(Vec::new(), |mut v, g| {
                if v.last() != Some(&g) {
                    v.push(g);
                }
                v
            });
        let km = keymap();
        let want: Vec<String> = km.modes().iter().map(|m| group_name(&km, m)).collect();
        assert_eq!(groups, want);
        assert!(groups.contains(&"alt+w  workspaces"));
        assert!(
            h.rows()
                .iter()
                .any(|r| r.keys == "alt+w" && r.what == "workspaces: the keys below")
        );
        assert!(
            h.rows()
                .iter()
                .any(|r| r.group == "alt+w  workspaces" && r.keys == "c")
        );
    }

    #[test]
    fn the_filter_narrows() {
        let h = help();
        let all = h.rows().len();
        let ws = h.filter("workspace").rows().len();
        let next = h.filter("workspace next").rows().len();
        assert!(ws < all && ws > 2, "{ws} of {all}");
        assert!(next < ws && next >= 1, "{next} of {ws}");
        assert!(h.filter("zzqx").is_empty());
        let c = content(&h, "zzqx");
        assert_eq!(c.rows.len(), 1);
        assert!(c.rows[0].desc.starts_with("no key matches"));
        let c = content(&h, "focus");
        assert!(c.title.starts_with("keys: focus  ("));
        assert!(c.rows[0].prefix);
    }

    #[test]
    fn the_picture() {
        let h = help();
        let c = content(&h, "");
        let (runs, _) = crate::sheet::compose(&c, 200, 60);
        let text: String = runs.iter().map(|(_, s)| s.as_str()).collect();
        assert!(text.contains("Shared keys (leader: alt)"), "{text}");
        let filtered = content(&h, "work");
        let (runs, _) = crate::sheet::compose(&filtered, 200, 60);
        let ftext: String = runs.iter().map(|(_, s)| s.as_str()).collect();
        if let Some(dir) = std::env::var_os("KLUG_HELP_PICTURES") {
            let dir = std::path::PathBuf::from(dir);
            std::fs::write(
                dir.join("tatami.txt"),
                format!("{text}\n\n--- as a list ---\n{}", h.render(100)),
            )
            .unwrap();
            std::fs::write(dir.join("tatami-filtered.txt"), format!("{ftext}\n")).unwrap();
        }
    }
}
