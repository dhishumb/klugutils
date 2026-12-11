//! The key help (`alt+/`), built from the keymap each time it opens so it
//! cannot drift from the bindings. It reads like the overview's `?` list
//! (`OVERVIEW_KEYS`): short plain headings, then one row per action, a key
//! column and what the key does in plain words, not the command it runs.
//! The owner found the earlier layout (shared and product sections, raw
//! command words, keys folded across actions) hard to read; the `?` list
//! was the one that read well.
//!
//! As it opens the sheet is short ([`short`]): the everyday keys under
//! "windows", "layout" and "workspaces" (the few that live in a mode as
//! `alt+m then H/J/K/L`), then each mode as one line (`alt+m  move: 9
//! keys`). Typing filters the whole help ([`build`],
//! [`klug_help::Help::filter`]), where every binding is listed once: the
//! direct chords under their headings, each mode's keys under its own
//! (`move keys (alt+m, then)`), then the overview's keys, rules and the
//! commands to type in a terminal. A mode's name lists its keys.

use klug_help::{Help, Row, Section, either, join_keys};
use tatami_keymap::{KeyChord, KeyName, Keymap, ModeMap, Mods};
use tatami_protocol::{
    Action, Dir, LayoutArg, MonitorTarget, ProfileCmd, ResizeDelta, ResizeDim, SplitArg,
    WorkspaceTarget,
};

use crate::platform::{OverlayContent, OverlayRow};

/// The help sheet's text is cut here.
const DESC_MAX: usize = 80;

/// The key column is as wide as the widest key shown, up to this; a longer
/// key (`tatami rename-workspace`) pushes its own text along.
const KEY_COL_MAX: usize = 20;

/// The headings of the direct chords, in the order they are shown.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Heading {
    Windows,
    Layout,
    Workspaces,
    Monitors,
    More,
}

impl Heading {
    fn name(self) -> &'static str {
        match self {
            Heading::Windows => "windows",
            Heading::Layout => "layout",
            Heading::Workspaces => "workspaces",
            Heading::Monitors => "monitors",
            Heading::More => "more keys",
        }
    }
}

/// Where a binding is listed and in what words.
struct Plain {
    heading: Heading,
    /// Orders the rows under a heading (and within a mode).
    rank: u16,
    /// The row's words; `{}` stands for the parts of the keys folded into
    /// the row (`focus {}`: `focus left / down / up / right`).
    text: String,
    /// This binding's part and its place among the row's parts.
    part: Option<(u8, String)>,
}

/// The whole help for `km`, whose leader reads `leader` (`alt`): what a
/// filter searches. Every binding is in it once.
pub fn build(km: &Keymap<Action>, leader: &str) -> Help {
    assemble(km, leader, false)
}

/// The help as it opens: the direct chords and the everyday keys that
/// live in a mode, each mode as one line, nothing below.
pub fn short(km: &Keymap<Action>, leader: &str) -> Help {
    assemble(km, leader, true)
}
/// One row being gathered: the bindings that read as one action.
struct Family {
    heading: Heading,
    rank: u16,
    text: String,
    /// Each binding's part (its place and word) and its chord.
    members: Vec<(u8, String, KeyChord)>,
}

/// `map`'s bindings that `keep` keeps, gathered into rows: the bindings
/// whose words are the same but for their part (left, right) are one.
fn gather(
    km: &Keymap<Action>,
    map: &ModeMap<Action>,
    keep: impl Fn(&[Action]) -> bool,
) -> Vec<Family> {
    let mut out: Vec<Family> = Vec::new();
    for (chord, actions) in map.iter() {
        if !keep(actions) {
            continue;
        }
        let p = plain(km, actions);
        let (n, w) = p.part.unwrap_or((0, String::new()));
        match out
            .iter_mut()
            .find(|f| f.heading == p.heading && f.rank == p.rank && f.text == p.text)
        {
            Some(f) => f.members.push((n, w, *chord)),
            None => out.push(Family {
                heading: p.heading,
                rank: p.rank,
                text: p.text,
                members: vec![(n, w, *chord)],
            }),
        }
    }
    out
}

/// The rows before they are sorted: (heading's place, heading, place
/// under it, keys, words). Headings: 10.. the direct chords' (`Heading`),
/// 100.. the modes'.
#[derive(Default)]
struct Rows(Vec<(u16, String, u16, String, String)>);

impl Rows {
    fn under(&mut self, h: Heading, rank: u16, keys: String, what: String) {
        self.0
            .push((10 + h as u16, h.name().to_string(), rank, keys, what));
    }
}

fn assemble(km: &Keymap<Action>, leader: &str, short: bool) -> Help {
    let mut h = Help::new("Tatami", leader);
    if !short {
        typed(&mut h, km);
    }
    let mut rows = Rows::default();
    // The short sheet is what `alt+/` opened: its own key is no news.
    let direct = gather(km, km.direct(), |a| !(short && matches!(a, [Action::Help])));
    for f in &direct {
        let (keys, what) = family_row(f, |c| c.to_string());
        rows.under(f.heading, f.rank, keys, what);
    }
    if short {
        // The everyday keys that only a mode has, as `alt+m then
        // H/J/K/L`, from the first mode that has them.
        let mut seen: Vec<String> = Vec::new();
        for m in km.modes() {
            let path = km.mode_path(m);
            let Some(map) = km.mode(m).filter(|_| !path.is_empty()) else {
                continue;
            };
            let path: Vec<String> = path.iter().map(ToString::to_string).collect();
            for f in gather(km, map, everyday) {
                let known = direct.iter().any(|d| d.text == f.text);
                if known || seen.contains(&f.text) {
                    continue;
                }
                seen.push(f.text.clone());
                let (keys, what) = family_row(&f, mode_key);
                rows.under(
                    f.heading,
                    f.rank,
                    format!("{} then {keys}", path.join(" ")),
                    what,
                );
            }
        }
        // The overview's key that writes a rule, asked for by name.
        if let Some(k) = overview_chord(km) {
            rows.under(
                Heading::Workspaces,
                1,
                format!("{k} then ctrl+p"),
                "always open the highlighted window's app here".into(),
            );
        }
    }
    // Esc / Enter leave every mode: one row, not one per mode.
    let mut chrome: Vec<String> = Vec::new();
    for (i, m) in km.modes().iter().enumerate() {
        let Some(map) = km.mode(m) else { continue };
        // A mode no chord reaches still gets its one line.
        if km.mode_path(m).is_empty() {
            rows.under(
                Heading::More,
                50,
                format!("tatami mode {m}"),
                mode_line(km, m),
            );
        }
        for (chord, actions) in map.iter() {
            let k = mode_key(chord);
            if leaves(actions) && !chrome.contains(&k) {
                chrome.push(k);
            }
        }
        if short {
            continue;
        }
        // Within a mode, rows in the order of the headings they would
        // have, then their place under it.
        let group = group_name(km, m);
        for f in gather(km, map, |a| !leaves(a)) {
            let (keys, what) = family_row(&f, mode_key);
            let rank = f.heading as u16 * 100 + f.rank;
            rows.0
                .push((100 + i as u16, group.clone(), rank, keys, what));
        }
    }
    if !chrome.is_empty() && !short {
        // Esc first: it is the one reached for.
        chrome.sort_by_key(|k| k != "esc");
        rows.under(
            Heading::More,
            90,
            either(&chrome),
            "leave a mode, back to normal".into(),
        );
    }
    // Stable: rows that tie keep the keymap's order.
    rows.0.sort_by_key(|r| (r.0, r.2));
    for (_, group, _, keys, what) in rows.0 {
        h.product(&group, &keys, &what);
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
        for (keys, what) in own_workspace(km) {
            h.product(OWN_WORKSPACE, &keys, &what);
        }
        for (cmd, what) in RULES {
            h.product("rules", &format!("tatami {cmd}"), what);
        }
        for (cmd, what) in TERMINAL {
            h.product("in a terminal", &format!("tatami {cmd}"), what);
        }
    }
    h
}

/// A family's keys and words: its keys folded (`alt+h/j/k/l`), its parts
/// joined into the text, and keys of another kind for the same action
/// (`alt+shift+left/...` beside `alt+shift+h/j/k/l`) said after it.
fn family_row(f: &Family, key: impl Fn(&KeyChord) -> String) -> (String, String) {
    let mut m: Vec<&(u8, String, KeyChord)> = f.members.iter().collect();
    m.sort_by_key(|x| x.0);
    // Keys fold within one kind: letters (`alt+shift+h/j/k/l`) apart
    // from the arrows (`alt+shift+left/...`).
    let mut buckets: Vec<(bool, Vec<String>)> = Vec::new();
    for (_, _, c) in &m {
        let b = matches!(c.key, KeyName::Char(_));
        match buckets.iter_mut().find(|x| x.0 == b) {
            Some(x) => x.1.push(key(c)),
            None => buckets.push((b, vec![key(c)])),
        }
    }
    // Letters first: `alt+shift+h/j/k/l`, then the arrows.
    buckets.sort_by_key(|b| !b.0);
    let mut parts: Vec<&str> = Vec::new();
    for (_, p, _) in &m {
        if !p.is_empty() && !parts.contains(&p.as_str()) {
            parts.push(p);
        }
    }
    let text = if f.text.contains("{}") {
        f.text.replace("{}", &join_parts(&parts))
    } else {
        f.text.clone()
    };
    let keys = buckets.first().map(|b| join_keys(&b.1)).unwrap_or_default();
    let also: Vec<String> = buckets.iter().skip(1).map(|b| join_keys(&b.1)).collect();
    let what = if also.is_empty() {
        text
    } else {
        format!("{text} (also {})", also.join(", "))
    };
    (keys, what)
}

/// `left / down / up / right`; three digits or more in a run, `1-9`.
fn join_parts(parts: &[&str]) -> String {
    let digits: Option<Vec<u32>> = parts
        .iter()
        .map(|p| {
            let mut c = p.chars();
            match (c.next().and_then(|d| d.to_digit(10)), c.next()) {
                (Some(d), None) => Some(d),
                _ => None,
            }
        })
        .collect();
    if let Some(d) = digits
        && d.len() >= 3
        && d.windows(2).all(|w| w[1] == w[0] + 1)
    {
        return format!("{}-{}", d[0], d[d.len() - 1]);
    }
    parts.join(" / ")
}

/// The everyday keys worth a row on the short sheet when only a mode
/// has them.
fn everyday(actions: &[Action]) -> bool {
    let actions = match actions {
        [rest @ .., Action::Normal] if !rest.is_empty() => rest,
        a => a,
    };
    matches!(
        actions,
        [Action::MoveNodeToMonitor {
            target: MonitorTarget::Dir(_),
            ..
        }] | [Action::BalanceSizes]
            | [Action::SpreadWorkspaces]
            | [Action::MoveWorkspaceToMonitor {
                target: MonitorTarget::Dir(_),
                ..
            }]
    )
}

/// Left, down, up, right: the order the keys are named in (h, j, k, l).
fn dir_part(d: &Dir) -> (u8, String) {
    let (n, w) = match d {
        Dir::Left => (0, "left"),
        Dir::Down => (1, "down"),
        Dir::Up => (2, "up"),
        Dir::Right => (3, "right"),
    };
    (n, w.to_string())
}

fn next_part(next: bool) -> (u8, String) {
    if next {
        (0, "next".into())
    } else {
        (1, "previous".into())
    }
}

/// What a binding does, in plain words, and where it is listed. A
/// one-shot mode key ends in `normal`: what it does is the rest. Anything
/// not worded here reads as its command.
fn plain(km: &Keymap<Action>, actions: &[Action]) -> Plain {
    use Heading as H;
    let actions = match actions {
        [rest @ .., Action::Normal] if !rest.is_empty() => rest,
        a => a,
    };
    let p = |heading, rank, text: &str| Plain {
        heading,
        rank,
        text: text.to_string(),
        part: None,
    };
    let f = |heading, rank, text: &str, part: (u8, String)| Plain {
        heading,
        rank,
        text: text.to_string(),
        part: Some(part),
    };
    let other = || p(H::More, 99, &km.describe(actions));
    match actions {
        [Action::Focus { dir, .. }] => f(H::Windows, 0, "focus {}", dir_part(dir)),
        [Action::Move { dir }] => f(H::Windows, 1, "move {}", dir_part(dir)),
        [Action::Resize { dim, delta }] => {
            let (n, w) = match (dim, delta) {
                (ResizeDim::Width, ResizeDelta::Sub(_)) => (0, "narrower"),
                (ResizeDim::Height, ResizeDelta::Add(_)) => (1, "taller"),
                (ResizeDim::Height, ResizeDelta::Sub(_)) => (2, "shorter"),
                (ResizeDim::Width, ResizeDelta::Add(_)) => (3, "wider"),
                (ResizeDim::Smart | ResizeDim::SmartOpposite, ResizeDelta::Add(_)) => {
                    return f(H::Windows, 3, "make it {}", (0, "bigger".into()));
                }
                (ResizeDim::Smart | ResizeDim::SmartOpposite, ResizeDelta::Sub(_)) => {
                    return f(H::Windows, 3, "make it {}", (1, "smaller".into()));
                }
                _ => return p(H::Windows, 3, &km.describe(actions)),
            };
            f(H::Windows, 2, "resize: {}", (n, w.into()))
        }
        [Action::FocusDfs { next }] => f(H::Windows, 4, "{} window", next_part(*next)),
        [Action::Fullscreen(_)] => p(H::Windows, 5, "fill the screen, and back"),
        [Action::Layout(args)]
            if layout_kind(args).is_none()
                && args
                    .iter()
                    .any(|a| matches!(a, LayoutArg::Floating | LayoutArg::Tiling)) =>
        {
            p(H::Windows, 6, "float, or tile again")
        }
        [Action::MoveNodeToWorkspaceCreate { .. }] => {
            p(H::Windows, 7, "move to a workspace (a new name makes one)")
        }
        [Action::MoveNodeToWorkspace { target, .. }] => match target {
            WorkspaceTarget::Name(n) => match digit(n) {
                Some(d) => f(H::Windows, 8, "move to workspace {}", (d, n.clone())),
                None => p(H::Windows, 8, &format!("move to workspace {n}")),
            },
            WorkspaceTarget::Next => f(H::Windows, 9, "move to the {} workspace", next_part(true)),
            WorkspaceTarget::Prev => f(H::Windows, 9, "move to the {} workspace", next_part(false)),
        },
        [Action::MoveNodeToMonitor { target, .. }] => match target {
            MonitorTarget::Dir(d) => f(H::Windows, 10, "move to the monitor {}", dir_part(d)),
            MonitorTarget::Next => f(H::Windows, 11, "move to the {} monitor", next_part(true)),
            MonitorTarget::Prev => f(H::Windows, 11, "move to the {} monitor", next_part(false)),
            _ => p(H::Windows, 11, &km.describe(actions)),
        },
        [Action::Swap { dir, .. }] => f(H::Windows, 12, "swap with the one {}", dir_part(dir)),
        [Action::SwapDfs { next }] => {
            f(H::Windows, 13, "swap with the {} window", next_part(*next))
        }
        [Action::FocusBackAndForth] => p(H::Windows, 14, "focus the window before"),
        [Action::JoinWith(d)] => f(H::Windows, 15, "join the one {}", dir_part(d)),
        [Action::Close] => p(H::Windows, 16, "close"),
        [Action::CloseAllWindowsButCurrent] => p(H::Windows, 17, "close all but this one"),
        [Action::Split(SplitArg::Horizontal)] => {
            p(H::Layout, 0, "split: next window beside this one")
        }
        [Action::Split(SplitArg::Vertical)] => p(H::Layout, 1, "split: next window below this one"),
        [Action::Split(SplitArg::Opposite)] => p(H::Layout, 2, "split the other way"),
        [Action::Flip] => p(H::Layout, 3, "flip a pair: side by side / stacked"),
        [Action::BalanceSizes] => p(H::Layout, 4, "balance sizes: even them out"),
        [Action::Layout(args)] => {
            let has = |a: LayoutArg| args.contains(&a);
            match layout_kind(args) {
                Some(0) => p(H::Layout, 5, "layout: tiles"),
                Some(1) if has(LayoutArg::Vertical) && !has(LayoutArg::Horizontal) => {
                    p(H::Layout, 7, "layout: master and stack, master on top")
                }
                Some(1) if has(LayoutArg::Horizontal) && !has(LayoutArg::Vertical) => {
                    p(H::Layout, 6, "layout: master and stack, master on the left")
                }
                Some(1) => p(H::Layout, 6, "layout: master and stack"),
                Some(_) => p(H::Layout, 8, "layout: accordion"),
                None => p(H::Layout, 9, &km.describe(actions)),
            }
        }
        [Action::FlattenWorkspaceTree] => p(H::Layout, 10, "flatten: undo every split"),
        [Action::Overview(None)] => p(
            H::Workspaces,
            0,
            "list windows and workspaces: switch, search",
        ),
        [Action::WorkspaceNew(_)] => p(H::Workspaces, 2, "new workspace (asks its name)"),
        [Action::WorkspaceBackAndForth] => p(H::Workspaces, 3, "back to the workspace before"),
        [Action::Workspace { target, .. }] => match target {
            WorkspaceTarget::Name(n) => match digit(n) {
                Some(d) => f(H::Workspaces, 4, "workspace {}", (d, n.clone())),
                None => p(H::Workspaces, 4, &format!("workspace {n}")),
            },
            WorkspaceTarget::Next => f(H::Workspaces, 5, "{} workspace", next_part(true)),
            WorkspaceTarget::Prev => f(H::Workspaces, 5, "{} workspace", next_part(false)),
        },
        [Action::SummonWorkspace(n)] => p(H::Workspaces, 6, &format!("bring workspace {n} here")),
        [Action::RenameWorkspace { .. }] => p(H::Workspaces, 7, "rename this workspace"),
        [Action::DeleteWorkspace(_)] => p(H::Workspaces, 8, "delete this workspace (when empty)"),
        [Action::SpreadWorkspaces] => p(
            H::Workspaces,
            9,
            "spread: one window per workspace (laptop: auto)",
        ),
        [Action::MoveWorkspaceToMonitor { target, .. }] => match target {
            MonitorTarget::Dir(d) => f(
                H::Workspaces,
                10,
                "move workspace to the monitor {}",
                dir_part(d),
            ),
            MonitorTarget::Next => f(
                H::Workspaces,
                11,
                "move workspace to the {} monitor",
                next_part(true),
            ),
            MonitorTarget::Prev => f(
                H::Workspaces,
                11,
                "move workspace to the {} monitor",
                next_part(false),
            ),
            _ => p(H::Workspaces, 11, &km.describe(actions)),
        },
        [Action::FocusMonitor { target, .. }] => match target {
            MonitorTarget::Dir(d) => f(H::Monitors, 0, "focus the monitor {}", dir_part(d)),
            MonitorTarget::Next => f(H::Monitors, 1, "focus the {} monitor", next_part(true)),
            MonitorTarget::Prev => f(H::Monitors, 1, "focus the {} monitor", next_part(false)),
            _ => p(H::Monitors, 1, &km.describe(actions)),
        },
        [Action::RenameMonitor { .. }] => p(H::Monitors, 2, "rename (label) a monitor"),
        [Action::Info] => p(H::More, 0, "info: the [info] command's output"),
        [Action::Mode(m)] if km.mode(m).is_some() => p(H::More, 1, &mode_line(km, m)),
        [Action::Help] => p(H::More, 2, "this help (type to filter)"),
        [Action::ReloadConfig] => p(H::More, 3, "reload the config"),
        [Action::Profile(ProfileCmd::Save(_) | ProfileCmd::SaveAsk)] => {
            p(H::More, 4, "save this layout as a profile")
        }
        [Action::Enable(_)] => p(H::More, 5, "turn tiling off, or on again"),
        [Action::EditConfig] => p(H::More, 6, "edit the config"),
        [Action::HotSwap] => p(H::More, 7, "upgrade in place to the installed tatamid"),
        [Action::Quit] => p(H::More, 8, "quit Tatami"),
        _ => other(),
    }
}

/// A workspace name that is one digit, as a part's place.
fn digit(n: &str) -> Option<u8> {
    match n.as_bytes() {
        [d] if d.is_ascii_digit() => Some(d - b'0'),
        _ => None,
    }
}

/// The heading of the one place that says how "each program in its own
/// workspace" (`new_window = "ask"`, the default, and `own-workspace`)
/// works: typing `own` on the sheet lists it.
const OWN_WORKSPACE: &str = "each program in its own workspace";

/// The rows under [`OWN_WORKSPACE`]: what it does, how to turn it off,
/// how to pin an app, and the keys of this keymap that move a window to
/// another workspace and a workspace to another monitor (`tatami …`
/// when no key does).
fn own_workspace(km: &Keymap<Action>) -> Vec<(String, String)> {
    let window = km
        .direct()
        .iter()
        .find(|(_, a)| matches!(a, [Action::MoveNodeToWorkspaceCreate { .. }, ..]))
        .map_or_else(
            || "tatami move-node-to-workspace <name>".to_string(),
            |(c, _)| c.to_string(),
        );
    let to_monitor = km
        .modes()
        .iter()
        .find_map(|m| {
            let map = km.mode(m)?;
            let path = km.mode_path(m);
            let keys: Vec<String> = map
                .iter()
                .filter(|(_, a)| {
                    matches!(
                        a.first(),
                        Some(Action::MoveWorkspaceToMonitor {
                            target: MonitorTarget::Dir(_),
                            ..
                        })
                    )
                })
                .map(|(c, _)| mode_key(c))
                .collect();
            if path.is_empty() || keys.is_empty() {
                return None;
            }
            let path: Vec<String> = path.iter().map(ToString::to_string).collect();
            let arrows = ["left", "right", "up", "down"]
                .iter()
                .all(|k| keys.iter().any(|x| x == k));
            let keys = if arrows {
                "arrows".to_string()
            } else {
                keys.join("/")
            };
            Some(format!("{} then {keys}", path.join(" ")))
        })
        .unwrap_or_else(|| "tatami move-workspace-to-monitor <dir>".to_string());
    vec![
        (
            "new_window".into(),
            "a program opens on a workspace named after it, here".into(),
        ),
        (
            "ask".into(),
            "the default: a chooser offers another place; Esc keeps".into(),
        ),
        (
            "later windows".into(),
            "join their program; an empty chrome you made is used".into(),
        ),
        (
            "empty".into(),
            "it goes, unless you made or named it".into(),
        ),
        (
            "new_window = \"own-workspace\"".into(),
            "no chooser; each window its own: chrome-2".into(),
        ),
        (
            "new_window = \"tile\"".into(),
            "turn it off: new windows join the one shown".into(),
        ),
        (
            "tatami rule add <app>".into(),
            "pin an app to a workspace named after it".into(),
        ),
        (
            window,
            "move the window in beside others, as a split".into(),
        ),
        (
            to_monitor,
            "move the workspace to the monitor that way".into(),
        ),
    ]
}

/// `tatami rule …`: where new windows of an app open.
const RULES: [(&str, &str); 3] = [
    (
        "rule add",
        "<app> [--workspace W] [--follow]: new windows go there",
    ),
    ("rule list", "the rules, and the running apps they name"),
    (
        "rule remove",
        "<app>: its windows open as any other's again",
    ),
];

/// Commands worth finding by a word that no key spells out (the others
/// are `tatami <the command a key runs>`), with their arguments in the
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

/// What can be typed into: this help, the desk's search and the CLI.
fn typed(h: &mut Help, km: &Keymap<Action>) {
    h.typed("type", "filter these keys; a mode's name lists its keys");
    if let Some(k) = overview_chord(km) {
        h.typed(
            &format!("{k} then /"),
            "search every window and key on the desk",
        );
    }
    h.typed(
        "tatami <command>",
        "in a terminal: any command (focus left, ...)",
    );
}

/// A mode key as the sheet shows it (`H` for shift+h).
fn mode_key(c: &KeyChord) -> String {
    c.display_relative(Mods::NONE)
}

/// `move keys (alt+m, then)`: a mode's heading, its name first so typing
/// it lists the mode.
fn group_name(km: &Keymap<Action>, mode: &str) -> String {
    let path: Vec<String> = km.mode_path(mode).iter().map(|c| c.to_string()).collect();
    if path.is_empty() {
        format!("{mode} keys (tatami mode {mode}, then)")
    } else {
        format!("{mode} keys ({}, then)", path.join(" "))
    }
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

/// Keys as the sheet shows them: the four arrows are `arrows`.
fn shown(s: &str) -> String {
    s.replace("left/down/up/right", "arrows")
}

/// The heading a row sits under.
fn heading_of(r: &Row) -> &str {
    if r.section == Section::Type {
        "type"
    } else {
        &r.group
    }
}

/// The rows of `h` as the sheet lays them out, the way the overview's `?`
/// list does: a heading, then each row's key column and its words.
fn sheet_rows(h: &Help) -> Vec<OverlayRow> {
    let src = h.rows();
    let w = src
        .iter()
        .map(|r| shown(&r.keys).chars().count())
        .filter(|&n| n <= KEY_COL_MAX)
        .max()
        .unwrap_or(0);
    let mut rows = Vec::with_capacity(src.len() * 2);
    let mut at: Option<&str> = None;
    for r in src {
        let heading = heading_of(r);
        if at != Some(heading) {
            rows.push(OverlayRow {
                dim: false,
                key: String::new(),
                desc: format!("  {heading}"),
                prefix: true,
                command: Vec::new(),
            });
            at = Some(heading);
        }
        rows.push(OverlayRow {
            dim: false,
            key: String::new(),
            desc: format!("   {:<w$}  {}", shown(&r.keys), shown(&r.what)),
            prefix: false,
            command: Vec::new(),
        });
    }
    rows
}

/// The sheet: `short` while nothing is typed, else `help` filtered by
/// `query`. One column of rows (`sheet::compose`), headings in the second
/// accent.
pub fn content(help: &Help, short: &Help, query: &str) -> OverlayContent {
    let typed = !query.trim().is_empty();
    let filtered;
    let src = if typed {
        filtered = help.filter(query);
        &filtered
    } else {
        short
    };
    let mut rows = sheet_rows(src);
    if rows.is_empty() {
        rows.push(OverlayRow {
            dim: false,
            key: String::new(),
            desc: "no key matches; Backspace edits, Esc clears".into(),
            prefix: false,
            command: Vec::new(),
        });
    }
    let (title, exit_hint) = if typed {
        let n = src.rows().len();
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
            // `own` lists [`OWN_WORKSPACE`]: the short sheet has no row
            // to spare (it fits 31), so the pointer is here.
            "type to filter, a mode's name, or own (a workspace per program)  ·  Esc  close",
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
    use klug_help::expand_keys;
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

    /// The headings, in order, as the sheet shows them.
    fn headings(h: &Help) -> Vec<String> {
        sheet_rows(h)
            .into_iter()
            .filter(|r| r.prefix)
            .map(|r| r.desc.trim().to_string())
            .collect()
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

    #[test]
    fn the_short_view_reads_like_the_overview_list_and_fits() {
        let km = keymap();
        let s = short(&km, "alt");
        assert_eq!(
            headings(&s),
            ["windows", "layout", "workspaces", "more keys"],
            "short plain headings"
        );
        let c = content(&help(), &s, "");
        assert!(c.rows.len() <= 31, "{} rows", c.rows.len());
        let (_, layout) = crate::sheet::compose(&c, 200, 32);
        // One column: the title line, then every row under it.
        assert_eq!(layout.lines(), c.rows.len() + 1);
        assert_eq!(c.title, "keys");
        assert!(c.exit_hint.contains("type to filter"));
        // A key column, then the words, lined up as on the `?` list.
        let lines = sheet_lines(&c);
        let at = |k: &str| {
            lines
                .iter()
                .find(|l| l.trim_start().starts_with(&format!("{k} ")))
                .unwrap_or_else(|| panic!("{k} in {lines:#?}"))
                .clone()
        };
        let col = |l: &str, w: &str| l.find(w).unwrap();
        assert_eq!(
            col(&at("alt+b"), "split"),
            col(&at("alt+t"), "float"),
            "{lines:#?}"
        );
        assert!(at("alt+h/j/k/l").ends_with("focus left / down / up / right"));
        assert!(
            at("alt+shift+h/j/k/l")
                .ends_with("move left / down / up / right (also alt+shift+arrows)")
        );
        assert!(at("alt+arrows").ends_with("resize: narrower / taller / shorter / wider"));
        assert!(at("alt+m then H/J/K/L").ends_with("move to the monitor left / down / up / right"));
        assert!(
            at("alt+w then arrows")
                .ends_with("move workspace to the monitor left / down / up / right")
        );
        assert!(at("alt+o then ctrl+p").contains("always open"));
        // Each mode one line, with its count.
        let modes: Vec<(&str, &str)> = s
            .rows()
            .iter()
            .filter(|r| r.what.ends_with(" keys"))
            .map(|r| (r.keys.as_str(), r.what.as_str()))
            .collect();
        assert_eq!(
            modes,
            [
                ("alt+m", "move: 9 keys"),
                ("alt+r", "resize: 7 keys"),
                ("alt+s", "service: 7 keys"),
                ("alt+w", "workspaces: 13 keys"),
            ]
        );
        // None of a mode's own keys, nor alt+/ (it opened the sheet).
        assert!(s.rows().iter().all(|r| !r.group.contains("keys (")));
        assert!(!s.covers("alt+/"));
        assert!(help().covers("alt+/"));
    }

    #[test]
    fn typing_own_lists_how_each_program_gets_its_own_workspace() {
        // One place says what it does, how to turn it off, how to pin an
        // app, and the keys that move windows and workspaces.
        let c = content(&help(), &short_help(), "");
        assert!(
            c.exit_hint.contains("own (a workspace per program)"),
            "the short sheet points to it"
        );
        let h = help();
        let rows: Vec<(String, String)> = h
            .rows()
            .iter()
            .filter(|r| r.group == OWN_WORKSPACE)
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
                "alt+w then arrows",
            ],
            "{rows:?}"
        );
        let f = h.filter("own");
        assert!(
            f.rows().iter().filter(|r| r.group == OWN_WORKSPACE).count() >= 9,
            "typing own lists it all"
        );
        for (_, what) in &rows {
            assert!(what.chars().count() <= DESC_MAX, "{what}");
        }
    }

    #[test]
    fn one_action_per_row() {
        let h = help();
        let row = |k: &str| {
            let v: Vec<&Row> = h.rows().into_iter().filter(|r| r.keys == k).collect();
            assert_eq!(v.len(), 1, "{k}");
            v[0].what.clone()
        };
        assert_eq!(row("alt+b"), "split: next window beside this one");
        assert_eq!(row("alt+v"), "split: next window below this one");
        assert_eq!(row("alt+d"), "layout: master and stack, master on the left");
        assert_eq!(
            row("alt+shift+d"),
            "layout: master and stack, master on top"
        );
        assert_eq!(row("alt+n/p"), "next / previous window");
        // Plain words, not the command a key runs.
        for r in h.rows() {
            for cmd in ["move-node", "workspace-new", "dfs-", "balance-sizes", "-50"] {
                assert!(!r.what.contains(cmd) || r.group.starts_with("in "), "{r:?}");
            }
        }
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
                // The own-workspace section repeats two keys where they
                // belong to its story; listed once elsewhere.
                .filter(|r| {
                    r.section == Section::Product
                        && r.group != OWN_WORKSPACE
                        && keys_of(r).contains(&k)
                })
                .collect();
            assert_eq!(rows.len(), 1, "{k}: {rows:?}");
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
        let f = build(&km, "alt").filter("extra");
        assert!(f.covers("x"), "{f:?}");
    }

    #[test]
    fn an_unbound_key_has_no_row() {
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
        let h = build(&km, "alt");
        assert!(
            h.rows()
                .iter()
                .any(|r| r.keys == "alt+1-3" && r.what == "workspace 1-3")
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
            ("app", "always open this window's app in this workspace"),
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
        // The overview's own keys, from the table its `?` shows.
        let list = "in the alt+o list";
        assert!(found("rename", list, "ctrl+r  ="));
        assert!(found("label", list, "ctrl+r  ="));
        assert!(found("new", list, "ctrl+n  +"));
        assert!(found("delete", list, "ctrl+d  -"));
        assert!(found("search", list, "/"));
        assert!(found("app", list, "ctrl+p"));
        assert_eq!(
            h.rows().iter().filter(|r| r.group == list).count(),
            crate::reactor::OVERVIEW_KEYS.len()
        );
        let ws = "workspaces keys (alt+w, then)";
        for (q, k) in [("new", "c"), ("rename", "r"), ("delete", "d")] {
            assert!(found(q, ws, k), "{q}");
        }
        // The commands, each of which parses.
        let t = "in a terminal";
        for (cmd, _) in TERMINAL {
            assert!(Action::parse(&[cmd]).is_ok(), "{cmd}");
            assert!(found(cmd, t, &format!("tatami {cmd}")), "{cmd}");
        }
        assert!(found("monitor label", t, "tatami rename-monitor"));
        assert!(found("rule", "rules", "tatami rule add"));
        // Every row fits the sheet's 80 characters, uncut.
        for q in ["tatami", "keys", "a"] {
            let lines = sheet_lines(&content(&h, &short_help(), q));
            assert!(lines.iter().all(|l| !l.ends_with('…')), "{lines:#?}");
        }
        let lines = sheet_lines(&content(&h, &short_help(), ""));
        assert!(lines.iter().all(|l| !l.ends_with('…')), "{lines:#?}");
    }

    #[test]
    fn a_filter_reaches_mode_keys_and_clearing_returns_to_the_short_view() {
        let km = keymap();
        let mut v = HelpView::new(&km, "alt");
        let first = v.content();
        assert!(!first.rows.iter().any(|r| r.desc.contains("upgrade")));
        // A mode key, by its words: shown under its mode's heading.
        v.query = "upgrade".into();
        let c = v.content();
        let descs: Vec<&str> = c.rows.iter().map(|r| r.desc.trim()).collect();
        assert_eq!(
            descs,
            [
                "service keys (alt+s, then)",
                "u  upgrade in place to the installed tatamid"
            ]
        );
        // A mode's name lists all its keys.
        v.query = "resize".into();
        let c = v.content();
        for k in ["+, -", "=", "h/j/k/l"] {
            assert!(
                c.rows
                    .iter()
                    .any(|r| r.desc.trim_start().starts_with(&format!("{k} "))),
                "{k}: {:#?}",
                c.rows
            );
        }
        // Backspace to nothing, or a lone space: the short view again.
        for q in ["", " "] {
            v.query = q.into();
            assert_eq!(v.content(), first);
        }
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
        assert!(text.contains("  windows"), "{text}");
        let ftext = ["move", "rename"]
            .map(|q| sheet_lines(&content(&h, &s, q)).join("\n"))
            .join("\n\n");
        assert!(ftext.contains("in the alt+o list"), "{ftext}");
        if let Some(dir) = std::env::var_os("KLUG_HELP_PICTURES") {
            let dir = std::path::PathBuf::from(dir);
            let all: Vec<String> = sheet_rows(&h).into_iter().map(|r| r.desc).collect();
            std::fs::write(dir.join("tatami-short.txt"), format!("{text}\n")).unwrap();
            std::fs::write(dir.join("tatami-short-filtered.txt"), format!("{ftext}\n")).unwrap();
            std::fs::write(
                dir.join("tatami.txt"),
                format!("--- everything a filter searches ---\n{}\n", all.join("\n")),
            )
            .unwrap();
        }
    }
}
