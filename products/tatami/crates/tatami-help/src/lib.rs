//! Tatami's key help, built from the keymap each time it is asked for so
//! it cannot drift from the bindings: the drill-down every klugutils
//! product follows (`klug_help`, Kludge's model).
//!
//! - **Level 0, one line.** Holding the leader shows one line of keys:
//!   the chords that enter a mode, the overview's, and as many everyday
//!   keys as fit (`alt+m move  …  alt+o overview  alt+h/j/k/l focus  …
//!   alt+] next  alt+/ keys`); the step key ([`step_keys`], `alt+]`, back
//!   `alt+[`) walks the topics (`windows:  alt+h/j/k/l focus  …`) and the
//!   pages of each, one line at a time ([`line::hold_line`]). A mode's
//!   sheet is the same line for that mode (`move: h/j/k/l move …  Esc
//!   back  alt+/ keys`, [`line::mode_line`]). Every entry is a key to
//!   press; no word stands alone.
//! - **Level 1 and 2, the full help** (`alt+/`): every topic with its
//!   count, Here first, its keys beside; Left/Right switch topic, typing
//!   filters across every topic ([`build`], `klug_help::HelpNav`).
//! - **Export**: `tatami keys [--json|--tsv] [query]` prints the same
//!   table ([`klug_help::Help::to_json`]).
//!
//! The topics, in order: `windows`, `layout`, `workspaces`, `monitors`,
//! `more` (the direct chords under plain headings), `modes` (the chords
//! that enter one, and the keys that leave), one topic per mode named by
//! the chord that enters it (`alt+w  workspaces`), then the overview's
//! keys, the chooser's, how each program gets its own workspace, rules
//! and the commands to type in a terminal. Every binding is in one
//! topic, once.

pub mod line;
pub mod tables;

use klug_help::{Help, Row, either, join_keys};
use tatami_keymap::{KeyChord, KeyName, Keymap, ModeMap, Mods};
use tatami_protocol::{
    Action, Dir, LayoutArg, MonitorTarget, ProfileCmd, ResizeDelta, ResizeDim, SplitArg,
    WorkspaceTarget,
};

pub use line::{LinePage, LineScreen, SheetLine};

/// The topics of the direct chords and the fixed ones, as `Help` groups.
pub mod topic {
    pub const WINDOWS: &str = "windows";
    pub const LAYOUT: &str = "layout";
    pub const WORKSPACES: &str = "workspaces";
    pub const MONITORS: &str = "monitors";
    pub const MORE: &str = "more";
    pub const MODES: &str = "modes";
    pub const CHOOSER: &str = "chooser";
    /// How "each program in its own workspace" (`new_window = "ask"`, the
    /// default, and `own-workspace`) works: typing `own` lists it.
    pub const OWN_WORKSPACE: &str = "own workspace";
    pub const RULES: &str = "rules";
    pub const TERMINAL: &str = "in a terminal";
}

/// The headings of the direct chords, in the order they are shown.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Heading {
    Windows,
    Layout,
    Workspaces,
    Monitors,
    More,
    Modes,
}

impl Heading {
    const ALL: [Heading; 6] = [
        Heading::Windows,
        Heading::Layout,
        Heading::Workspaces,
        Heading::Monitors,
        Heading::More,
        Heading::Modes,
    ];

    fn name(self) -> &'static str {
        match self {
            Heading::Windows => topic::WINDOWS,
            Heading::Layout => topic::LAYOUT,
            Heading::Workspaces => topic::WORKSPACES,
            Heading::Monitors => topic::MONITORS,
            Heading::More => topic::MORE,
            Heading::Modes => topic::MODES,
        }
    }
}

/// The topics of the direct chords' headings, in order.
pub fn heading_topics() -> [&'static str; 6] {
    Heading::ALL.map(Heading::name)
}

/// Where a binding is listed and in what words.
struct Plain {
    heading: Heading,
    /// Orders the rows under a heading (and within a mode).
    rank: u16,
    /// The row's words; `{}` stands for the parts of the keys folded into
    /// the row (`focus {}`: `focus left / down / up / right`).
    text: String,
    /// The row's word or two on a one-line sheet (`focus`); `{}` as in
    /// `text`, its parts joined by `/`.
    word: String,
    /// This binding's part and its place among the row's parts.
    part: Option<(u8, String)>,
}

/// How a row of the keymap reads on a one-line sheet.
#[derive(Clone, Debug, PartialEq, Eq)]
struct LineForm {
    topic: String,
    keys: String,
    word: String,
    /// Whether the keys its text names after "also" are on the line too.
    /// Not when they are the arrows beside letters for the same action
    /// (`alt+shift+arrows` beside `alt+shift+h/j/k/l`): a vim user
    /// assumes them, and they crowd the line. The full help and `tatami
    /// keys` list them all the same.
    also: bool,
}

/// Tatami's help: the rows, and how each reads on the one-line sheets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Keys {
    pub help: Help,
    /// The rows from the keymap, with their words and marks.
    forms: Vec<LineForm>,
}

impl Keys {
    fn form(&self, row: &Row) -> Option<&LineForm> {
        let topic = klug_help::topic_of(row);
        self.forms
            .iter()
            .find(|f| f.topic == topic && f.keys == row.keys)
    }

    /// The word `row` gets on a one-line sheet: its own, or the first
    /// words of its text ([`short_word`]).
    pub fn word(&self, row: &Row) -> String {
        self.form(row)
            .map_or_else(|| short_word(&row.what), |f| f.word.clone())
    }

    /// Whether the keys `row` names after "also" go on a one-line sheet
    /// ([`LineForm::also`]).
    pub fn also_on_line(&self, row: &Row) -> bool {
        self.form(row).is_none_or(|f| f.also)
    }
}

/// The whole help for `km`, whose leader reads `leader` (`alt`): every
/// binding once, in its topic, and the overview's, the chooser's and the
/// terminal's words.
pub fn build(km: &Keymap<Action>, leader: &str) -> Help {
    keys(km, leader).help
}

/// [`build`] with each row's short word.
pub fn keys(km: &Keymap<Action>, leader: &str) -> Keys {
    assemble(km, leader)
}

/// One row being gathered: the bindings that read as one action.
struct Family {
    heading: Heading,
    rank: u16,
    text: String,
    word: String,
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
                word: p.word,
                members: vec![(n, w, *chord)],
            }),
        }
    }
    out
}

/// A row's keys, text and short word, and whether its "also" keys go on
/// the one-line sheets ([`LineForm::also`]).
struct RowText {
    keys: String,
    what: String,
    word: String,
    also: bool,
}

impl RowText {
    /// A row with no keys of another kind.
    fn plain(keys: String, what: String, word: String) -> Self {
        Self {
            keys,
            what,
            word,
            also: true,
        }
    }
}

/// A row before the rows are sorted.
struct Pending {
    /// The topic's place: 10.. the headings', 100.. the modes'.
    order: u16,
    topic: String,
    rank: u16,
    row: RowText,
}

#[derive(Default)]
struct Rows(Vec<Pending>);

impl Rows {
    fn push(&mut self, order: u16, topic: &str, rank: u16, row: RowText) {
        self.0.push(Pending {
            order,
            topic: topic.to_string(),
            rank,
            row,
        });
    }

    fn under(&mut self, h: Heading, rank: u16, row: RowText) {
        self.push(10 + h as u16, h.name(), rank, row);
    }
}

fn assemble(km: &Keymap<Action>, leader: &str) -> Keys {
    let mut h = Help::new("Tatami", leader);
    let mut forms: Vec<LineForm> = Vec::new();
    typed(&mut h, km);
    let mut rows = Rows::default();
    for f in &gather(km, km.direct(), |_| true) {
        rows.under(f.heading, f.rank, family_row(f, |c| c.to_string()));
    }
    // Esc / Enter leave every mode: one row, not one per mode.
    let mut chrome: Vec<String> = Vec::new();
    for (i, m) in modes(km).iter().enumerate() {
        let Some(map) = km.mode(m) else { continue };
        // A mode no chord reaches still gets its line.
        if km.mode_path(m).is_empty() {
            rows.under(
                Heading::Modes,
                50,
                RowText::plain(format!("tatami mode {m}"), mode_count(km, m), m.clone()),
            );
        }
        for (chord, actions) in map.iter() {
            let k = mode_key(chord);
            if leaves(actions) && !chrome.contains(&k) {
                chrome.push(k);
            }
        }
        // Within a mode, rows in the order of the headings they would
        // have, then their place under it.
        let group = mode_topic(km, m);
        for f in gather(km, map, |a| !leaves(a)) {
            let rank = f.heading as u16 * 100 + f.rank;
            rows.push(100 + i as u16, &group, rank, family_row(&f, mode_key));
        }
    }
    if !chrome.is_empty() {
        // Esc first: it is the one reached for.
        chrome.sort_by_key(|k| k != "esc");
        rows.under(
            Heading::Modes,
            90,
            RowText::plain(
                either(&chrome),
                "leave a mode, back to normal".into(),
                "leave".into(),
            ),
        );
    }
    // Stable: rows that tie keep the keymap's order.
    rows.0.sort_by_key(|r| (r.order, r.rank));
    for Pending { topic, row, .. } in rows.0 {
        h.product(&topic, &row.keys, &row.what);
        forms.push(LineForm {
            topic,
            keys: row.keys,
            word: row.word,
            also: row.also,
        });
    }
    // Keys the keymap does not hold, from the tables the overview, the
    // chooser and the CLI use, so a filter finds them too.
    let ov = overview_topic(km);
    for (keys, what) in tables::overview_rows() {
        h.product(&ov, &keys, &what);
    }
    if let Some(k) = help_chord(km) {
        h.product(&ov, &k.to_string(), "every key, by topic (this help)");
    }
    for (keys, what) in tables::chooser_rows() {
        h.product(topic::CHOOSER, &keys, &what);
    }
    for (keys, what) in own_workspace(km) {
        h.product(topic::OWN_WORKSPACE, &keys, &what);
    }
    for (cmd, what) in RULES {
        h.product(topic::RULES, &format!("tatami {cmd}"), what);
    }
    for (cmd, what) in TERMINAL {
        h.product(topic::TERMINAL, &format!("tatami {cmd}"), what);
    }
    Keys { help: h, forms }
}

/// A family's keys, words and short word: its keys folded
/// (`alt+h/j/k/l`), its parts joined into the text, and keys of another
/// kind for the same action (`alt+shift+left/...` beside
/// `alt+shift+h/j/k/l`) said after it. Arrows that only repeat parts the
/// letters already have are marked off the one-line sheets.
fn family_row(f: &Family, key: impl Fn(&KeyChord) -> String) -> RowText {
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
    let word = if f.word.contains("{}") {
        f.word
            .replace("{}", &join_parts(&parts).replace(" / ", "/"))
    } else {
        f.word.clone()
    };
    let keys = buckets.first().map(|b| join_keys(&b.1)).unwrap_or_default();
    let also: Vec<String> = buckets.iter().skip(1).map(|b| join_keys(&b.1)).collect();
    let what = if also.is_empty() {
        text
    } else {
        format!("{text} (also {})", also.join(", "))
    };
    // The arrows beside letters, each doing what a letter of the row
    // already does: the line shows the letters alone.
    let letter = |c: &KeyChord| matches!(c.key, KeyName::Char(_));
    let arrow = |c: &KeyChord| {
        matches!(
            c.key,
            KeyName::Left | KeyName::Down | KeyName::Up | KeyName::Right
        )
    };
    let repeats_letters = m.iter().any(|x| letter(&x.2))
        && m.iter()
            .filter(|x| !letter(&x.2))
            .all(|x| arrow(&x.2) && m.iter().any(|y| letter(&y.2) && y.0 == x.0 && y.1 == x.1));
    RowText {
        keys,
        what,
        word,
        also: also.is_empty() || !repeats_letters,
    }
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
    let p = |heading, rank, text: &str, word: &str| Plain {
        heading,
        rank,
        text: text.to_string(),
        word: word.to_string(),
        part: None,
    };
    let f = |heading, rank, text: &str, word: &str, part: (u8, String)| Plain {
        heading,
        rank,
        text: text.to_string(),
        word: word.to_string(),
        part: Some(part),
    };
    let described = || km.describe(actions);
    let other = || {
        let d = described();
        p(H::More, 99, &d, &short_word(&d))
    };
    match actions {
        [Action::Focus { dir, .. }] => f(H::Windows, 0, "focus {}", "focus", dir_part(dir)),
        [Action::Move { dir }] => f(H::Windows, 1, "move {}", "move", dir_part(dir)),
        [Action::Resize { dim, delta }] => {
            let (n, w) = match (dim, delta) {
                (ResizeDim::Width, ResizeDelta::Sub(_)) => (0, "narrower"),
                (ResizeDim::Height, ResizeDelta::Add(_)) => (1, "taller"),
                (ResizeDim::Height, ResizeDelta::Sub(_)) => (2, "shorter"),
                (ResizeDim::Width, ResizeDelta::Add(_)) => (3, "wider"),
                (ResizeDim::Smart | ResizeDim::SmartOpposite, ResizeDelta::Add(_)) => {
                    return f(H::Windows, 3, "make it {}", "{}", (0, "bigger".into()));
                }
                (ResizeDim::Smart | ResizeDim::SmartOpposite, ResizeDelta::Sub(_)) => {
                    return f(H::Windows, 3, "make it {}", "{}", (1, "smaller".into()));
                }
                _ => return p(H::Windows, 3, &described(), "resize"),
            };
            f(H::Windows, 2, "resize: {}", "resize", (n, w.into()))
        }
        [Action::FocusDfs { next }] => f(H::Windows, 4, "{} window", "{}", next_part(*next)),
        [Action::Fullscreen(_)] => p(H::Windows, 5, "fill the screen, and back", "fullscreen"),
        [Action::Layout(args)]
            if layout_kind(args).is_none()
                && args
                    .iter()
                    .any(|a| matches!(a, LayoutArg::Floating | LayoutArg::Tiling)) =>
        {
            p(H::Windows, 6, "float, or tile again", "float")
        }
        [Action::MoveNodeToWorkspaceCreate { .. }] => p(
            H::Windows,
            7,
            "move to a workspace (a new name makes one)",
            "to workspace",
        ),
        [Action::MoveNodeToOwnWorkspace] => p(
            H::Windows,
            8,
            "move alone to a workspace of its app's name",
            "own workspace",
        ),
        [Action::MoveNodeToWorkspace { target, .. }] => match target {
            WorkspaceTarget::Name(n) => match digit(n) {
                Some(d) => f(
                    H::Windows,
                    9,
                    "move to workspace {}",
                    "to {}",
                    (d, n.clone()),
                ),
                None => p(
                    H::Windows,
                    9,
                    &format!("move to workspace {n}"),
                    &format!("to {n}"),
                ),
            },
            WorkspaceTarget::Next => f(
                H::Windows,
                10,
                "move to the {} workspace",
                "to {}",
                next_part(true),
            ),
            WorkspaceTarget::Prev => f(
                H::Windows,
                10,
                "move to the {} workspace",
                "to {}",
                next_part(false),
            ),
        },
        [Action::MoveNodeToMonitor { target, .. }] => match target {
            MonitorTarget::Dir(d) => f(
                H::Windows,
                11,
                "move to the monitor {}",
                "to monitor",
                dir_part(d),
            ),
            MonitorTarget::Next => f(
                H::Windows,
                12,
                "move to the {} monitor",
                "to {} monitor",
                next_part(true),
            ),
            MonitorTarget::Prev => f(
                H::Windows,
                12,
                "move to the {} monitor",
                "to {} monitor",
                next_part(false),
            ),
            _ => p(H::Windows, 12, &described(), "to monitor"),
        },
        [Action::Swap { dir, .. }] => f(
            H::Windows,
            13,
            "swap with the one {}",
            "swap",
            dir_part(dir),
        ),
        [Action::SwapDfs { next }] => f(
            H::Windows,
            14,
            "swap with the {} window",
            "swap {}",
            next_part(*next),
        ),
        [Action::FocusBackAndForth] => p(H::Windows, 15, "focus the window before", "last window"),
        [Action::JoinWith(d)] => f(H::Windows, 16, "join the one {}", "join", dir_part(d)),
        [Action::Close] => p(H::Windows, 17, "close", "close"),
        [Action::CloseAllWindowsButCurrent] => {
            p(H::Windows, 18, "close all but this one", "close others")
        }
        [Action::Split(SplitArg::Horizontal)] => p(
            H::Layout,
            0,
            "split: next window beside this one",
            "split beside",
        ),
        [Action::Split(SplitArg::Vertical)] => p(
            H::Layout,
            1,
            "split: next window below this one",
            "split below",
        ),
        [Action::Split(SplitArg::Opposite)] => {
            p(H::Layout, 2, "split the other way", "split other way")
        }
        [Action::Flip] => p(H::Layout, 3, "flip a pair: side by side / stacked", "flip"),
        [Action::BalanceSizes] => p(H::Layout, 4, "balance sizes: even them out", "balance"),
        [Action::Layout(args)] => {
            let has = |a: LayoutArg| args.contains(&a);
            match layout_kind(args) {
                Some(0) => p(H::Layout, 5, "layout: tiles", "tiles"),
                Some(1) if has(LayoutArg::Vertical) && !has(LayoutArg::Horizontal) => p(
                    H::Layout,
                    7,
                    "layout: master and stack, master on top",
                    "master top",
                ),
                Some(1) if has(LayoutArg::Horizontal) && !has(LayoutArg::Vertical) => p(
                    H::Layout,
                    6,
                    "layout: master and stack, master on the left",
                    "master",
                ),
                Some(1) => p(H::Layout, 6, "layout: master and stack", "master"),
                Some(_) => p(H::Layout, 8, "layout: accordion", "accordion"),
                None => p(H::Layout, 9, &described(), "layout"),
            }
        }
        [Action::FlattenWorkspaceTree] => p(H::Layout, 10, "flatten: undo every split", "flatten"),
        [Action::Overview(None)] => p(
            H::Workspaces,
            0,
            "list windows and workspaces: switch, search",
            "overview",
        ),
        [Action::WorkspaceNew(_)] => p(
            H::Workspaces,
            2,
            "new workspace (asks its name)",
            "new workspace",
        ),
        [Action::WorkspaceBackAndForth] => p(
            H::Workspaces,
            3,
            "back to the workspace before",
            "last workspace",
        ),
        [Action::Workspace { target, .. }] => match target {
            WorkspaceTarget::Name(n) => match digit(n) {
                Some(d) => f(
                    H::Workspaces,
                    4,
                    "workspace {}",
                    "workspace {}",
                    (d, n.clone()),
                ),
                None => p(
                    H::Workspaces,
                    4,
                    &format!("workspace {n}"),
                    &format!("workspace {n}"),
                ),
            },
            WorkspaceTarget::Next => f(
                H::Workspaces,
                5,
                "{} workspace",
                "{} workspace",
                next_part(true),
            ),
            WorkspaceTarget::Prev => f(
                H::Workspaces,
                5,
                "{} workspace",
                "{} workspace",
                next_part(false),
            ),
        },
        [Action::SummonWorkspace(n)] => p(
            H::Workspaces,
            6,
            &format!("bring workspace {n} here"),
            &format!("bring {n}"),
        ),
        [Action::RenameWorkspace { .. }] => p(H::Workspaces, 7, "rename this workspace", "rename"),
        [Action::DeleteWorkspace(_)] => p(
            H::Workspaces,
            8,
            "delete this workspace (when empty)",
            "delete",
        ),
        [Action::SpreadWorkspaces] => p(
            H::Workspaces,
            9,
            "spread: one window per workspace (laptop: auto)",
            "spread",
        ),
        [Action::MoveWorkspaceToMonitor { target, .. }] => match target {
            MonitorTarget::Dir(d) => f(
                H::Workspaces,
                10,
                "move workspace to the monitor {}",
                "workspace to monitor",
                dir_part(d),
            ),
            MonitorTarget::Next => f(
                H::Workspaces,
                11,
                "move workspace to the {} monitor",
                "workspace to {}",
                next_part(true),
            ),
            MonitorTarget::Prev => f(
                H::Workspaces,
                11,
                "move workspace to the {} monitor",
                "workspace to {}",
                next_part(false),
            ),
            _ => p(H::Workspaces, 11, &described(), "workspace to monitor"),
        },
        [Action::FocusMonitor { target, .. }] => match target {
            MonitorTarget::Dir(d) => f(
                H::Monitors,
                0,
                "focus the monitor {}",
                "monitor",
                dir_part(d),
            ),
            MonitorTarget::Next => f(
                H::Monitors,
                1,
                "focus the {} monitor",
                "{} monitor",
                next_part(true),
            ),
            MonitorTarget::Prev => f(
                H::Monitors,
                1,
                "focus the {} monitor",
                "{} monitor",
                next_part(false),
            ),
            _ => p(H::Monitors, 1, &described(), "monitor"),
        },
        [Action::RenameMonitor { .. }] => {
            p(H::Monitors, 2, "rename (label) a monitor", "rename monitor")
        }
        [Action::Info] => p(H::More, 0, "info: the [info] command's output", "info"),
        [Action::Mode(m)] if km.mode(m).is_some() => p(H::Modes, 1, &mode_count(km, m), m),
        [Action::Help] => p(H::More, 2, "every key, by topic (type to filter)", "keys"),
        [Action::ReloadConfig] => p(H::More, 3, "reload the config", "reload"),
        [Action::Profile(ProfileCmd::Save(_) | ProfileCmd::SaveAsk)] => {
            p(H::More, 4, "save this layout as a profile", "save profile")
        }
        [Action::Enable(_)] => p(H::More, 5, "turn tiling off, or on again", "on/off"),
        [Action::EditConfig] => p(H::More, 6, "edit the config", "edit config"),
        [Action::HotSwap] => p(
            H::More,
            7,
            "upgrade in place to the installed tatamid",
            "upgrade",
        ),
        [Action::Quit] => p(H::More, 8, "quit Tatami", "quit"),
        _ => other(),
    }
}

/// A row's word or two from its text, for a row with no word of its own:
/// the clause before the first `(`, `,`, `;` or `:`, ` / ` closed up,
/// little words (`a`, `the`, `to`, `it`, `with`, `one`) left out, the
/// first two words that remain. `move the highlight up` -> `move
/// highlight`.
pub fn short_word(what: &str) -> String {
    let clause = what.split(['(', ',', ';', ':']).next().unwrap_or_default();
    let closed = clause.replace(" / ", "/");
    let words: Vec<&str> = closed
        .split_whitespace()
        .filter(|w| w.chars().any(char::is_alphanumeric))
        .filter(|w| {
            !matches!(
                w.to_lowercase().as_str(),
                "a" | "an" | "the" | "to" | "it" | "with" | "one"
            )
        })
        .take(2)
        .collect();
    words.join(" ")
}

/// A workspace name that is one digit, as a part's place.
fn digit(n: &str) -> Option<u8> {
    match n.as_bytes() {
        [d] if d.is_ascii_digit() => Some(d - b'0'),
        _ => None,
    }
}

/// The rows under [`topic::OWN_WORKSPACE`]: what it does, how to turn it
/// off, how to pin an app, and the keys of this keymap that move a window
/// to another workspace, out to one of its own, and a workspace to
/// another monitor (`tatami …` when no key does).
fn own_workspace(km: &Keymap<Action>) -> Vec<(String, String)> {
    let window = km
        .direct()
        .iter()
        .find(|(_, a)| matches!(a, [Action::MoveNodeToWorkspaceCreate { .. }, ..]))
        .map_or_else(
            || "tatami move-node-to-workspace <name>".to_string(),
            |(c, _)| c.to_string(),
        );
    let own = km
        .direct()
        .iter()
        .find(|(_, a)| matches!(a, [Action::MoveNodeToOwnWorkspace, ..]))
        .map_or_else(
            || "tatami move-node-to-own-workspace".to_string(),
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
        (own, "and out again: alone on its own, chrome-2".into()),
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
pub const TERMINAL: [(&str, &str); 5] = [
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
pub fn overview_chord(km: &Keymap<Action>) -> Option<KeyChord> {
    km.direct()
        .iter()
        .find(|(_, a)| matches!(a, [Action::Overview(None)]))
        .map(|(c, _)| *c)
}

/// The chord that opens this help (`alt+/`), if one does.
pub fn help_chord(km: &Keymap<Action>) -> Option<KeyChord> {
    km.direct()
        .iter()
        .find(|(_, a)| matches!(a, [Action::Help]))
        .map(|(c, _)| *c)
}

/// The overview's topic: `alt+o  overview`, or `overview` when no chord
/// opens it.
pub fn overview_topic(km: &Keymap<Action>) -> String {
    match overview_chord(km) {
        Some(k) => format!("{k}  overview"),
        None => "overview".to_string(),
    }
}

/// A mode's topic, named by the chords that enter it (`alt+w
/// workspaces`), or for a mode no chord reaches, by its command (`extra
/// (tatami mode extra)`). Its name is in it, so typing the name lists it.
pub fn mode_topic(km: &Keymap<Action>, mode: &str) -> String {
    let path: Vec<String> = km.mode_path(mode).iter().map(|c| c.to_string()).collect();
    if path.is_empty() {
        format!("{mode} (tatami mode {mode})")
    } else {
        format!("{}  {mode}", path.join(" "))
    }
}

/// The modes in the order the chords that enter them are bound (`alt+w`,
/// `alt+m`, ...), then those no chord reaches, in the keymap's order.
pub fn modes(km: &Keymap<Action>) -> Vec<String> {
    let direct: Vec<KeyChord> = km.direct().iter().map(|(c, _)| *c).collect();
    let mut v: Vec<(usize, String)> = km
        .modes()
        .iter()
        .map(|m| {
            let at = km
                .mode_path(m)
                .first()
                .and_then(|c| direct.iter().position(|d| d == c))
                .unwrap_or(usize::MAX);
            (at, m.clone())
        })
        .collect();
    v.sort_by_key(|x| x.0);
    v.into_iter().map(|x| x.1).collect()
}

/// Where the help was opened from, for its Here topic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place<'a> {
    /// Normal mode: the everyday keys (`windows`).
    Normal,
    Mode(&'a str),
    Overview,
    Chooser,
}

/// The topic Here stands for at `place`.
pub fn here(km: &Keymap<Action>, place: Place<'_>) -> String {
    match place {
        Place::Normal => topic::WINDOWS.to_string(),
        Place::Mode(m) => mode_topic(km, m),
        Place::Overview => overview_topic(km),
        Place::Chooser => topic::CHOOSER.to_string(),
    }
}

/// A mode key that only leaves the mode (Esc, Enter).
fn leaves(actions: &[Action]) -> bool {
    actions.iter().all(|a| matches!(a, Action::Normal))
}

/// `move: 9 keys`: a mode as the `modes` topic shows it, the keys that
/// leave it not counted.
fn mode_count(km: &Keymap<Action>, mode: &str) -> String {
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
    h.typed(
        "tatami keys [query]",
        "print these keys (--json, --tsv for scripts)",
    );
}

/// A mode key as the sheet shows it (`H` for shift+h).
pub fn mode_key(c: &KeyChord) -> String {
    c.display_relative(Mods::NONE)
}

/// Keys as the sheets show them: the four arrows are `arrows`.
pub fn shown(s: &str) -> String {
    s.replace("left/down/up/right", "arrows")
}

/// The `tatami keys` output: the help (`query` narrows it, as typing
/// does on the sheet) as JSON, TSV or the plain-text picture.
pub fn export(km: &Keymap<Action>, leader: &str, format: Format, query: &str) -> String {
    let h = build(km, leader).filter(query);
    match format {
        Format::Json => {
            let mut s = h.to_json("tatami");
            s.push('\n');
            s
        }
        Format::Tsv => h.to_tsv(),
        Format::Text => h.render(usize::MAX),
    }
}

/// `tatami keys`' output formats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Json,
    Tsv,
    Text,
}

/// The leader as the help says it (`alt`, `ctrl+alt`).
pub fn leader_words(m: Mods) -> String {
    let mut v: Vec<&str> = Vec::new();
    for (on, w) in [(m.cmd, "cmd"), (m.ctrl, "ctrl"), (m.alt, "alt")] {
        if on {
            v.push(w);
        }
    }
    v.join("+")
}

#[cfg(test)]
mod tests;
