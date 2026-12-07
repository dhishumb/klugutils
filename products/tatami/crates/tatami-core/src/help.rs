//! The key help (`alt+/`): every product's one layout
//! (docs/plans/help-across-products.md), built from the keymap each time it
//! opens so it cannot drift from the bindings. What you can type first,
//! then the keys every klugutils product has (only the leader differs),
//! then tatami's own: the everyday ones ("basics", in plain words), the
//! other direct chords, then each mode's keys.
//!
//! As it opens the sheet is short ([`short`]): each mode is one line
//! (`alt+m  move: 9 keys`) and none of its keys are listed, because the
//! whole list is some 65 lines in two columns and the owner found it too
//! long to read. Typing filters the whole list ([`build`],
//! [`klug_help::Help::filter`]), mode keys included, so a mode's name
//! lists its keys.

use klug_help::{Common, Help, Line, either};
use tatami_keymap::{KeyChord, KeyName, Keymap, ModeMap, Mods};
use tatami_protocol::{Action, Dir, LayoutArg, MonitorTarget, SplitArg, WorkspaceTarget};

use crate::platform::{OverlayContent, OverlayRow};

/// The help sheet's text is cut here; long command chains end in `...`.
const DESC_MAX: usize = 80;

/// The group the everyday keys sit in, first in Tatami's section.
const BASICS: &str = "basics";

/// The whole help for `km`, whose leader reads `leader` (`alt`): what a
/// filter searches.
pub fn build(km: &Keymap<Action>, leader: &str) -> Help {
    assemble(km, leader, false)
}

/// The help as it opens: [`build`] without the keys inside modes (each
/// mode is one line with its count), the row about leaving one and the
/// row for `alt+/` itself.
pub fn short(km: &Keymap<Action>, leader: &str) -> Help {
    assemble(km, leader, true)
}

fn assemble(km: &Keymap<Action>, leader: &str, short: bool) -> Help {
    let mut h = Help::new("Tatami", leader);
    typed(&mut h, km);
    basics(&mut h, km);
    let mut product: Vec<(KeyChord, String)> = Vec::new();
    // In the order the buckets first appear.
    let mut shared: Vec<SharedRow> = Vec::new();
    for (chord, actions) in km.direct().iter() {
        if basic(actions).is_some() {
            continue;
        }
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
        // The short sheet is what `alt+/` opened: its own key is no news.
        if short && c == Common::Help {
            continue;
        }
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
        // A mode no chord reaches still gets its one line.
        if km.mode_path(m).is_empty() {
            h.product("", &format!("tatami mode {m}"), &mode_line(km, m));
        }
        let group = group_name(km, m);
        let mut rows: Vec<(KeyChord, String)> = Vec::new();
        for (chord, actions) in map.iter() {
            if leaves(actions) {
                let k = mode_key(chord);
                if !chrome.contains(&k) {
                    chrome.push(k);
                }
                continue;
            }
            rows.push((*chord, what(km, actions)));
        }
        if short {
            continue;
        }
        for (keys, what) in fold(&rows, mode_key) {
            h.product(&group, &keys, &what);
        }
    }
    if !chrome.is_empty() && !short {
        h.product("", &either(&chrome), "leave a mode, back to normal");
    }
    // Keys and commands the keymap does not hold, from the tables the
    // overview and the CLI use, so a filter finds them too.
    if !short {
        let list = match overview_chord(km) {
            Some(k) => format!("in the {k} list"),
            None => "in the overview list (tatami overview)".to_string(),
        };
        for (keys, what) in crate::reactor::OVERVIEW_KEYS {
            h.product(&list, keys, what);
        }
        for (cmd, what) in TERMINAL {
            h.product("in a terminal", &format!("tatami {cmd}"), what);
        }
    }
    h
}

/// Commands worth finding by a word that no key spells out (the others
/// are `tatami <the command a key shows>`), with their arguments in the
/// text so the line fits the sheet. Each parses bare: tested.
const TERMINAL: [(&str, &str); 5] = [
    ("workspace-new", "[name]: new workspace on this monitor"),
    ("rename-workspace", "[[old] new]: rename a workspace"),
    ("delete-workspace", "[name]: delete an empty workspace"),
    (
        "rename-monitor",
        "[[monitor] name]: rename (label) a monitor",
    ),
    ("list-monitors", "the monitors: numbers, names, uuids"),
];

/// The chord that opens the overview (`alt+o`), if one does.
fn overview_chord(km: &Keymap<Action>) -> Option<String> {
    km.direct()
        .iter()
        .find(|(_, a)| matches!(a, [Action::Overview(None)]))
        .map(|(c, _)| c.to_string())
}

/// A mode key that only leaves the mode (Esc, Enter).
fn leaves(actions: &[Action]) -> bool {
    actions.iter().all(|a| matches!(a, Action::Normal))
}

/// `move: 9 keys`: a mode as the short sheet shows it, the keys that
/// leave it not counted.
fn mode_line(km: &Keymap<Action>, mode: &str) -> String {
    let n = km
        .mode(mode)
        .map_or(0, |m| m.iter().filter(|(_, a)| !leaves(a)).count());
    format!("{mode}: {n} key{}", if n == 1 { "" } else { "s" })
}

/// The everyday keys, in the order they are looked for, worded as they
/// are looked for ("move", "split", "resize"; the shared section above
/// already has focus, move, resize and fill the screen). A row's text holds
/// the words a filter is typed with; `rank` orders a row's keys.
const BASIC_ROWS: [&str; 12] = [
    "move window to another monitor",
    "split: next window side by side / stacked",
    "flip a pair: side by side / stacked",
    "balance sizes: even them out",
    "switch layout: tiles",
    "switch layout: master and stack",
    "switch layout: accordion",
    "float window, or tile it again",
    "list windows and workspaces: switch, search",
    "new workspace (asks its name)",
    "move window to a workspace (new name makes one)",
    "spread: one window per workspace (laptop: auto)",
];

/// Which basic row a binding belongs to, and its key's place in that row.
fn basic(actions: &[Action]) -> Option<(usize, u8)> {
    let dir = |d: &Dir| match d {
        Dir::Left => 0,
        Dir::Down => 1,
        Dir::Up => 2,
        Dir::Right => 3,
    };
    // A one-shot mode key ends in `normal`: what it does is the rest.
    let actions = match actions {
        [rest @ .., Action::Normal] if !rest.is_empty() => rest,
        a => a,
    };
    Some(match actions {
        [
            Action::MoveNodeToMonitor {
                target: MonitorTarget::Dir(d),
                ..
            },
        ] => (0, dir(d)),
        [Action::MoveNodeToMonitor { target, .. }] => {
            (0, 4 + u8::from(matches!(target, MonitorTarget::Prev)))
        }
        [Action::Split(SplitArg::Horizontal)] => (1, 0),
        [Action::Split(SplitArg::Vertical)] => (1, 1),
        [Action::Split(SplitArg::Opposite)] => (1, 2),
        [Action::Flip] => (2, 0),
        [Action::BalanceSizes] => (3, 0),
        [Action::Layout(args)] => match layout_kind(args) {
            Some(k) => (4 + k, 0),
            None if args
                .iter()
                .any(|a| matches!(a, LayoutArg::Floating | LayoutArg::Tiling)) =>
            {
                (7, 0)
            }
            None => return None,
        },
        [Action::Overview(None)] => (8, 0),
        [Action::WorkspaceNew(_)] => (9, 0),
        [Action::MoveNodeToWorkspaceCreate { .. }] => (10, 0),
        [Action::SpreadWorkspaces] => (11, 0),
        _ => return None,
    })
}

/// The first of tiles (0), master (1), accordion (2) a `layout` names.
fn layout_kind(args: &[LayoutArg]) -> Option<usize> {
    use tatami_protocol::Layout as L;
    args.iter().find_map(|a| match a {
        LayoutArg::Tiles | LayoutArg::Exact(L::HTiles | L::VTiles) => Some(0),
        LayoutArg::Master | LayoutArg::Exact(L::HMaster | L::VMaster) => Some(1),
        LayoutArg::Accordion | LayoutArg::Exact(L::HAccordion | L::VAccordion) => Some(2),
        _ => None,
    })
}

/// The basics group: each row's direct chords, or, with none, its keys in
/// the first mode that has some (`alt+m, then H/J/K/L`). A row nothing is
/// bound to is left out.
fn basics(h: &mut Help, km: &Keymap<Action>) {
    // Row `i`'s keys in `map`, in their order within the row.
    let found = |map: &ModeMap<Action>, i: usize| {
        let mut v: Vec<(u8, KeyChord)> = map
            .iter()
            .filter_map(|(c, a)| basic(a).filter(|b| b.0 == i).map(|b| (b.1, *c)))
            .collect();
        v.sort_by_key(|k| k.0);
        v
    };
    for (i, label) in BASIC_ROWS.iter().enumerate() {
        let direct = found(km.direct(), i);
        let keys = if direct.is_empty() {
            let inside = km.modes().iter().find_map(|m| {
                let path = km.mode_path(m);
                let v = found(km.mode(m)?, i);
                (!path.is_empty() && !v.is_empty()).then_some((path, v))
            });
            let Some((path, v)) = inside else { continue };
            let path: Vec<String> = path.iter().map(ToString::to_string).collect();
            let keys: Vec<String> = v.iter().map(|k| mode_key(&k.1)).collect();
            format!("{}, then {}", path.join(" "), klug_help::join_keys(&keys))
        } else {
            let keys: Vec<String> = direct.iter().map(|k| k.1.to_string()).collect();
            klug_help::join_keys(&keys)
        };
        h.product(BASICS, &keys, label);
    }
}

/// What can be typed into: this help, the desk's search and the CLI.
fn typed(h: &mut Help, km: &Keymap<Action>) {
    h.typed("type", "filter all keys; a mode's name lists its keys");
    if let Some(k) = overview_chord(km) {
        h.typed(
            &format!("{k}, then /"),
            "search every window and key on the desk",
        );
    }
    h.typed(
        "tatami <command>",
        "in a terminal: any command (focus left, ...)",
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
        // "fill" is the word looked for; the shared wording has only
        // "fullscreen", so it rides in the noun.
        [Action::Fullscreen(_)] => (Common::Fullscreen, "window (fill the screen and back)", 0),
        [Action::Close] => (Common::Close, "window", 0),
        [Action::Quit] => (Common::Quit, "", 0),
        _ => return None,
    })
}

/// A binding's text: the command words, or for a chord that opens a mode
/// (`+workspaces`) the mode's name and how many keys it has.
fn what(km: &Keymap<Action>, actions: &[Action]) -> String {
    let d = km.describe(actions);
    match d.strip_prefix('+') {
        Some(mode) if km.mode(mode).is_some() => mode_line(km, mode),
        _ => d,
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

/// The help while it is open: the whole help and its short form, built
/// once on open, and the text typed to filter them.
pub struct HelpView {
    pub help: Help,
    pub short: Help,
    pub query: String,
}

impl HelpView {
    pub fn new(km: &Keymap<Action>, leader: &str) -> Self {
        Self {
            help: build(km, leader),
            short: short(km, leader),
            query: String::new(),
        }
    }

    pub fn content(&self) -> OverlayContent {
        content(&self.help, &self.short, &self.query)
    }
}

/// The sheet: `short` while nothing is typed, else `help` filtered by
/// `query`. One line per row of the layout, headings in the second
/// accent, in as few columns as hold it (`sheet::compose`).
pub fn content(help: &Help, short: &Help, query: &str) -> OverlayContent {
    let typed = !query.trim().is_empty();
    let filtered;
    let shown = if typed {
        filtered = help.filter(query);
        &filtered
    } else {
        short
    };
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
    let (title, exit_hint) = if typed {
        let n = shown.rows().len();
        (
            format!(
                "keys: {query}  ({n} match{})",
                if n == 1 { "" } else { "es" }
            ),
            "Backspace edits  ·  Esc  clears",
        )
    } else {
        (
            "keys".to_string(),
            "type to filter, a mode's name for its keys  ·  Esc  close",
        )
    };
    OverlayContent {
        title,
        exit_hint: exit_hint.into(),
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

    fn short_help() -> Help {
        short(&keymap(), "alt")
    }

    /// The sheet's text lines (title line first).
    fn sheet_lines(c: &OverlayContent) -> Vec<String> {
        let (runs, _) = crate::sheet::compose(c, 200, 60);
        let text: String = runs.iter().map(|(_, s)| s.as_str()).collect();
        text.lines().map(str::to_string).collect()
    }

    #[test]
    fn sections_come_out_in_the_shared_order_with_type_first() {
        for h in [help(), short_help()] {
            assert_eq!(h.sections(), Section::ORDER.to_vec());
            assert_eq!(h.rows()[0].section, Section::Type);
            let order: Vec<Section> = h.rows().iter().map(|r| r.section).collect();
            assert!(order.windows(2).all(|w| w[0] <= w[1]));
        }
    }

    #[test]
    fn the_short_view_has_one_line_per_mode_and_none_of_its_keys() {
        let km = keymap();
        let s = short(&km, "alt");
        assert!(
            s.rows()
                .iter()
                .all(|r| r.group.is_empty() || r.group == BASICS),
            "{s:?}"
        );
        assert!(!s.rows().iter().any(|r| r.what.contains("leave a mode")));
        for m in km.modes() {
            let n = km
                .mode(m)
                .unwrap()
                .iter()
                .filter(|(_, a)| !a.iter().all(|a| matches!(a, Action::Normal)))
                .count();
            let line = format!("{m}: {n} keys");
            let rows: Vec<_> = s.rows().into_iter().filter(|r| r.what == line).collect();
            assert_eq!(rows.len(), 1, "{line}");
        }
        let lines: Vec<(&str, &str)> = s
            .rows()
            .iter()
            .filter(|r| r.what.ends_with(" keys") && r.section == Section::Product)
            .map(|r| (r.keys.as_str(), r.what.as_str()))
            .collect();
        assert_eq!(
            lines,
            [
                ("alt+m", "move: 9 keys"),
                ("alt+r", "resize: 7 keys"),
                ("alt+s", "service: 7 keys"),
                ("alt+w", "workspaces: 9 keys"),
            ]
        );
        // Short enough to read in one column: about 30 lines, from 65
        // (31 since 1.13's two workspace basics).
        let c = content(&help(), &s, "");
        let full = help().render(usize::MAX).lines().count();
        assert!(c.rows.len() <= 31, "{} rows", c.rows.len());
        assert!(full > 60, "{full}");
        let (_, layout) = crate::sheet::compose(&c, 200, 32);
        // One column: the title line, then every row under it.
        assert_eq!(layout.lines(), c.rows.len() + 1);
        assert_eq!(c.title, "keys");
        assert!(c.exit_hint.contains("a mode's name"));
    }

    #[test]
    fn a_mode_no_chord_reaches_still_has_its_line() {
        let mut km = keymap();
        km.bind(
            Some("extra"),
            KeyChord::parse("x").unwrap(),
            Action::parse_chain("flatten-workspace-tree").unwrap(),
        );
        let s = short(&km, "alt");
        assert!(
            s.rows()
                .iter()
                .any(|r| r.keys == "tatami mode extra" && r.what == "extra: 1 key")
        );
        assert!(build(&km, "alt").filter("extra").covers("x"));
    }

    #[test]
    fn the_basics_come_first_in_tatami_keys_in_plain_words() {
        let s = short_help();
        let product: Vec<(&str, &str, &str)> = s
            .rows()
            .iter()
            .filter(|r| r.section == Section::Product)
            .map(|r| (r.group.as_str(), r.keys.as_str(), r.what.as_str()))
            .collect();
        let want = [
            ("alt+m, then H/J/K/L", "move window to another monitor"),
            ("alt+b/v", "split: next window side by side / stacked"),
            ("alt+e", "flip a pair: side by side / stacked"),
            ("alt+r, then =", "balance sizes: even them out"),
            ("alt+shift+e", "switch layout: tiles"),
            ("alt+d, alt+shift+d", "switch layout: master and stack"),
            ("alt+a", "switch layout: accordion"),
            ("alt+t", "float window, or tile it again"),
            ("alt+o", "list windows and workspaces: switch, search"),
            ("alt+shift+n", "new workspace (asks its name)"),
            (
                "alt+shift+m",
                "move window to a workspace (new name makes one)",
            ),
            (
                "alt+w, then s",
                "spread: one window per workspace (laptop: auto)",
            ),
        ];
        let got: Vec<(&str, &str)> = product
            .iter()
            .take_while(|r| r.0 == BASICS)
            .map(|r| (r.1, r.2))
            .collect();
        assert_eq!(got, want);
        assert!(product[want.len()..].iter().all(|r| r.0 != BASICS));
        // The shared section above them, in plain words too.
        let shared: Vec<&str> = s
            .rows()
            .iter()
            .filter(|r| r.section == Section::Shared)
            .map(|r| r.what.as_str())
            .collect();
        assert_eq!(
            shared,
            [
                "focus window left / down / up / right",
                "move window left / down / up / right",
                "move window left / down / up / right",
                "resize window",
                "next / previous window",
                "fullscreen window (fill the screen and back)",
            ]
        );
        // A basic's direct chord is listed once, in the basics.
        let h = help();
        assert_eq!(h.rows().iter().filter(|r| r.keys == "alt+t").count(), 1);
        // The words looked for find their rows.
        for (word, row) in [
            ("move", "move window to another monitor"),
            ("move", "move window left / down / up / right"),
            ("split", "split: next window side by side / stacked"),
            ("fill", "fullscreen window (fill the screen and back)"),
            ("full", "fullscreen window (fill the screen and back)"),
            ("resize", "resize window"),
            ("balance", "balance sizes: even them out"),
            ("layout", "switch layout: tiles"),
            ("layout", "switch layout: master and stack"),
            ("layout", "switch layout: accordion"),
            ("float", "float window, or tile it again"),
            ("workspace", "new workspace (asks its name)"),
            ("monitor", "move window to another monitor"),
            ("move", "move window to a workspace (new name makes one)"),
            (
                "workspace",
                "move window to a workspace (new name makes one)",
            ),
            ("new", "move window to a workspace (new name makes one)"),
            ("spread", "spread: one window per workspace (laptop: auto)"),
            ("laptop", "spread: one window per workspace (laptop: auto)"),
        ] {
            assert!(
                h.filter(word).rows().iter().any(|r| r.what == row),
                "{word}: {row}"
            );
        }
    }

    #[test]
    fn the_words_looked_for_find_keys_list_keys_and_commands() {
        let h = help();
        for word in [
            "rename",
            "new",
            "delete",
            "monitor",
            "label",
            "workspace",
            "move",
            "split",
            "fill",
            "resize",
        ] {
            assert!(!h.filter(word).is_empty(), "{word}");
        }
        let found = |q: &str, group: &str, keys: &str| {
            h.filter(q)
                .rows()
                .iter()
                .any(|r| r.group == group && r.keys == keys)
        };
        // The overview's own keys, from the table its `?` shows.
        let list = "in the alt+o list";
        assert!(found("rename", list, "ctrl+r  ="));
        assert!(found("rename monitor", list, "ctrl+r  ="));
        assert!(found("label", list, "ctrl+r  ="));
        assert!(found("new", list, "ctrl+n  +"));
        assert!(found("delete", list, "ctrl+d  -"));
        assert!(found("move workspace", list, "⇧Enter"));
        assert!(found("search", list, "/"));
        assert_eq!(
            h.rows().iter().filter(|r| r.group == list).count(),
            crate::reactor::OVERVIEW_KEYS.len()
        );
        // alt+shift+n and the alt+w keys.
        assert!(found("new workspace", BASICS, "alt+shift+n"));
        for (q, k) in [("new", "c"), ("rename", "r"), ("delete", "d")] {
            assert!(found(q, "alt+w  workspaces", k), "{q}");
        }
        // The commands, each of which parses.
        let t = "in a terminal";
        for q in [
            "rename-monitor",
            "rename-workspace",
            "workspace-new",
            "delete-workspace",
        ] {
            let rows = h.filter(q);
            let row = rows.rows().into_iter().find(|r| r.group == t);
            assert!(row.is_some(), "{q}");
        }
        for (cmd, _) in TERMINAL {
            assert!(Action::parse(&[cmd]).is_ok(), "{cmd}");
        }
        assert!(found("monitor label", t, "tatami rename-monitor"));
        // Every row fits the sheet's 80 characters, uncut.
        let lines = sheet_lines(&content(&h, &short_help(), "tatami"));
        assert!(lines.iter().all(|l| !l.ends_with('…')), "{lines:#?}");
        // None of it in the short view.
        assert!(
            !short_help()
                .rows()
                .iter()
                .any(|r| r.group == list || r.group == t)
        );
    }

    #[test]
    fn an_unbound_basic_has_no_row() {
        let mut km = keymap();
        for k in ["alt+t", "alt+b", "alt+v"] {
            km.bind(None, KeyChord::parse(k).unwrap(), Vec::new());
        }
        let s = short(&km, "alt");
        assert!(!s.rows().iter().any(|r| r.what.starts_with("float")));
        assert!(!s.rows().iter().any(|r| r.what.starts_with("split")));
        assert!(s.rows().iter().any(|r| r.what.starts_with("flip")));
    }

    #[test]
    fn a_filter_reaches_mode_keys_and_clearing_returns_to_the_short_view() {
        let km = keymap();
        let mut v = HelpView::new(&km, "alt");
        let first = v.content();
        assert!(!first.rows.iter().any(|r| r.desc.contains("hot-swap")));
        // A mode key, by its words: shown under its mode's name.
        v.query = "hot".into();
        let c = v.content();
        let descs: Vec<&str> = c.rows.iter().map(|r| r.desc.as_str()).collect();
        let at = descs.iter().position(|d| d.trim() == "alt+s  service");
        assert!(at.is_some(), "{descs:?}");
        assert!(
            descs[at.unwrap() + 1].trim_start().starts_with("u "),
            "{descs:?}"
        );
        assert!(descs[at.unwrap() + 1].ends_with("hot-swap"));
        // A mode's name lists all its keys.
        v.query = "resize".into();
        let c = v.content();
        for k in ["+", "-", "=", "h", "j", "k", "l"] {
            assert!(
                c.rows
                    .iter()
                    .any(|r| r.desc.trim_start().starts_with(&format!("{k} "))),
                "{k}"
            );
        }
        // Backspace to nothing, or a lone space: the short view again.
        for q in ["", " "] {
            v.query = q.into();
            assert_eq!(v.content(), first);
        }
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
            .filter(|r| !r.group.is_empty() && r.group != BASICS && !r.group.starts_with("in "))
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
                .any(|r| r.keys == "alt+w" && r.what == "workspaces: 9 keys")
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
        let s = short_help();
        let c = content(&h, &s, "zzqx");
        assert_eq!(c.rows.len(), 1);
        assert!(c.rows[0].desc.starts_with("no key matches"));
        let c = content(&h, &s, "focus");
        assert!(c.title.starts_with("keys: focus  ("));
        assert!(c.rows[0].prefix);
    }

    #[test]
    fn the_picture() {
        let h = help();
        let s = short_help();
        let text = sheet_lines(&content(&h, &s, "")).join("\n");
        assert!(text.contains("Shared keys (leader: alt)"), "{text}");
        assert!(text.contains("    basics"), "{text}");
        let ftext = ["move", "rename"]
            .map(|q| sheet_lines(&content(&h, &s, q)).join("\n"))
            .join("\n\n");
        assert!(ftext.contains("in the alt+o list"), "{ftext}");
        if let Some(dir) = std::env::var_os("KLUG_HELP_PICTURES") {
            let dir = std::path::PathBuf::from(dir);
            std::fs::write(
                dir.join("tatami-short.txt"),
                format!("{text}\n\n--- as a list ---\n{}", s.render(100)),
            )
            .unwrap();
            std::fs::write(dir.join("tatami-short-filtered.txt"), format!("{ftext}\n")).unwrap();
            std::fs::write(
                dir.join("tatami.txt"),
                format!("--- everything a filter searches ---\n{}", h.render(100)),
            )
            .unwrap();
        }
    }
}
