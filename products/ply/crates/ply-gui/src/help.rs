//! The `cmd+?` help, in the one layout every klugutils product shares
//! (`klug_help`, docs/plans/help-across-products.md in klugutils): what
//! you can type first (the palette and its commands, the finders), then
//! the keys every product has in their shared wording, then Ply's own
//! keys, the direct chords and each mode as a group (`panes  cmd+p`).
//!
//! Built from the live keymap (preset plus the user's overrides), the
//! palette's `COMMAND_REFERENCE` and the built-in modes' table below each
//! time the help opens, so it cannot drift from the keys. The overlay's
//! categories are its sections and groups; its fuzzy filter ranks the
//! rows (`view`).

use klug_help::{Common, Help, Row, Section};
use ply_palette::{Action, Direction};

use crate::hint::InHint;
use crate::keymap::{KeyChord, KeyName, Keymap};

/// One key of a built-in mode, written once (Kludge's `HereKey`): the
/// key spelled as keymap files spell chords and folded the way
/// `klug_help` folds them, the word or two the one-line hint shows, the
/// line the help shows, and whether the hint's row shows it at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HereKey {
    pub keys: &'static str,
    pub short: &'static str,
    pub full: &'static str,
    pub hint: InHint,
}

/// A key the hint's row shows.
const fn key(keys: &'static str, short: &'static str, full: &'static str) -> HereKey {
    HereKey {
        keys,
        short,
        full,
        hint: InHint::Shown,
    }
}

/// A key the hint's row leaves out (a vim user knows it); `?` and
/// `ply keys` still list it.
const fn assumed(keys: &'static str, short: &'static str, full: &'static str) -> HereKey {
    HereKey {
        keys,
        short,
        full,
        hint: InHint::Assumed,
    }
}

/// A run of a built-in mode's keys under one name: a topic of the hint
/// (`crate::hint::builtin_level`).
pub struct KeyTopic {
    pub name: &'static str,
    pub keys: &'static [HereKey],
}

/// The keys of a mode the keymap doesn't own: copy mode, the scrollback
/// search, the two confirm questions. The hint shows them (short words,
/// by topic) and the help lists them (full lines), so both read here.
pub struct BuiltinMode {
    /// The group's title in the help.
    pub name: &'static str,
    /// What opens it, for the group title's chord.
    pub opened_by: Option<Action>,
    pub topics: &'static [KeyTopic],
}

impl BuiltinMode {
    /// Every key, in order.
    pub fn keys(&self) -> impl Iterator<Item = &'static HereKey> {
        self.topics.iter().flat_map(|t| t.keys.iter())
    }
}

/// Copy mode's keys, which `copy_mode::copy_key` reads; a test there holds
/// the two together both ways. The motions work the same with a selection
/// up: the cursor is the end that moves.
///
/// The hint's row assumes the user knows vim: the cursor motions, `o` and
/// Esc are left to `?` and `ply keys`, and what is Ply's own and can't be
/// guessed (the diff and trash keys, then yank and leave) comes first, so
/// the row is one page at 80 columns.
pub static COPY_MODE: BuiltinMode = BuiltinMode {
    name: "copy mode",
    opened_by: Some(Action::CopyMode),
    topics: &[
        KeyTopic {
            name: "move",
            keys: &[
                assumed(
                    "h/j/k/l",
                    "move",
                    "move the cursor; with a selection up, extend it",
                ),
                assumed("left/down/up/right", "move", "move the cursor, as h/j/k/l"),
                assumed("J/K", "move", "down / up, as j / k"),
                assumed("w/b/e", "word", "word: next / back / end"),
                assumed(
                    "W/B/E",
                    "WORD",
                    "WORD, split on spaces only: next / back / end",
                ),
                assumed("1-9", "count", "count before a motion (3j, 2w)"),
            ],
        },
        KeyTopic {
            name: "jump",
            keys: &[
                assumed("0, ^, $", "line", "line start / first non-blank / line end"),
                assumed("home, end", "line", "line start / line end"),
                assumed("g/gg, G", "top/end", "top (oldest line) / bottom"),
                assumed("H/M/L", "view", "top / middle / bottom of the view"),
                assumed("{, }", "para", "paragraph: previous / next blank line"),
                assumed("ctrl+u/d", "half page", "half page up / down"),
                assumed("ctrl+b/f, pageup, pagedown", "page", "page up / down"),
            ],
        },
        KeyTopic {
            name: "file",
            keys: &[
                key("d", "diff", "stage file for delta diff (twice = run)"),
                key("c", "undiff", "cancel diff staging"),
                key("t", "trash", "gtrash put file at cursor"),
            ],
        },
        KeyTopic {
            name: "leave",
            keys: &[
                key(
                    "y, enter",
                    "yank",
                    "yank: copy the selection to the clipboard and leave",
                ),
                key("q", "leave", "leave copy mode"),
                assumed("esc", "back", "drop the selection, or leave copy mode"),
            ],
        },
        KeyTopic {
            name: "visual",
            keys: &[
                // One word for the three: the hint folds them into
                // `v,V,⌃v select`.
                key(
                    "v",
                    "select",
                    "visual: select characters (v again drops the selection)",
                ),
                key("V", "select", "visual line: select whole lines"),
                key("ctrl+v", "select", "visual block: select a rectangle"),
                assumed("o", "swap ends", "swap the selection's ends"),
            ],
        },
    ],
};

pub static SEARCH_MODE: BuiltinMode = BuiltinMode {
    name: "search",
    opened_by: Some(Action::Search),
    topics: &[KeyTopic {
        name: "",
        keys: &[
            key("type", "search", "search scrollback"),
            key("enter, down", "older", "older match"),
            key("shift+enter, up", "newer", "newer match"),
        ],
    }],
};

pub static CONFIRM_CLEAR: BuiltinMode = BuiltinMode {
    name: "clear all?",
    opened_by: Some(Action::ClearAllSessions),
    topics: &[KeyTopic {
        name: "",
        keys: &[
            key("y, enter", "confirm", "confirm — destructive"),
            key("n", "cancel", "cancel"),
        ],
    }],
};

pub static CONFIRM_CLIPBOARD: BuiltinMode = BuiltinMode {
    name: "clipboard read?",
    opened_by: None,
    topics: &[KeyTopic {
        name: "",
        keys: &[
            key("y", "allow", "allow clipboard reads for this session"),
            key("n, esc", "refuse", "refuse them for this session"),
        ],
    }],
};

/// The peek's keys (`peek::key`, which a test there walks for every key).
/// The send field takes text, Enter and Esc; ↑↓ and the pages scroll
/// there too.
pub static PEEK: BuiltinMode = BuiltinMode {
    name: "peek",
    opened_by: Some(Action::Peek(None)),
    topics: &[
        KeyTopic {
            name: "look",
            keys: &[
                key(
                    "tab, shift+tab",
                    "next pane",
                    "the next pane, or the one before",
                ),
                key("up, down, k, j", "scroll", "scroll a line"),
                key("pageup, pagedown", "page", "scroll a page"),
                assumed("left, right, h, l", "pan", "pan a pane wider than the peek"),
                assumed("home, end, G", "ends", "the oldest line, the live bottom"),
            ],
        },
        KeyTopic {
            name: "act",
            keys: &[
                key(
                    "i, enter",
                    "send a line",
                    "type one line to the pane; Enter sends it with a Return",
                ),
                key("g", "go there", "go to the pane: its tab, its focus"),
                key(
                    "esc, q",
                    "close",
                    "close the peek (Esc first closes the field)",
                ),
            ],
        },
    ],
};

pub static BUILTIN_MODES: [&BuiltinMode; 5] = [
    &COPY_MODE,
    &SEARCH_MODE,
    &CONFIRM_CLEAR,
    &CONFIRM_CLIPBOARD,
    &PEEK,
];

/// Chords the app takes before the keymap sees them (`is_copy_chord`,
/// `is_paste_chord`, `is_quit_chord` in app.rs: ⌘ or Ctrl+Shift with the
/// letter). Not rebindable, so not in any preset.
const FIXED_CHORDS: [(&str, &str, Action); 3] = [
    ("cmd+c, ctrl+shift+c", "copy the selection", Action::Copy),
    ("cmd+v, ctrl+shift+v", "paste", Action::Paste),
    (
        "cmd+q, ctrl+shift+q",
        "quit (sessions live on)",
        Action::Quit,
    ),
];

/// The things you type into, in the order the Type section lists them,
/// and what to say about each; the keys come from the keymap.
const TYPED: [(Action, &str); 8] = [
    (
        Action::Files,
        "find a file (type to narrow; Enter opens it in $EDITOR)",
    ),
    (
        Action::Ripgrep,
        "ripgrep the folder: type a pattern, then a space and words to narrow",
    ),
    (
        Action::Sessions,
        "the sessions sidebar, searching: type a session or tab name",
    ),
    (
        Action::Search,
        "search the scrollback (Enter older match, shift+Enter newer)",
    ),
    (
        Action::History,
        "commands you ran in any pane (type to narrow; Enter types one, shift+Enter runs it)",
    ),
    (
        Action::Dirs,
        "directories you worked in, by frecency (type to narrow; Enter cds there)",
    ),
    (
        Action::Themes,
        "theme picker (type to narrow, live preview; Enter saves)",
    ),
    (Action::Fonts, "font picker (type to narrow, live preview)"),
];

/// The help: the Type section, the shared keys, Ply's keys.
pub fn build(km: &Keymap) -> Help {
    let mut help = Help::new("Ply", "cmd");
    typed(km, &mut help);
    let direct = folds(km, None);
    let mut product: Vec<&Fold> = Vec::new();
    let mut shared: Vec<(Common, &str, Vec<String>)> = Vec::new();
    let mut next_prev: [Vec<String>; 2] = Default::default();
    for f in &direct {
        let common = match (&f.kind, f.actions.as_slice()) {
            (_, [Action::Help]) => Some((Common::Help, "")),
            (_, [Action::Palette]) => Some((Common::Palette, "")),
            (Kind::Dir(_), [Action::Focus(_)]) => Some((Common::Focus, "pane")),
            (Kind::Dir(_), [Action::Resize(_)]) => Some((Common::Resize, "pane")),
            (Kind::Dir(_), [Action::MovePane(_)]) => Some((Common::Move, "pane")),
            (Kind::Tabs, _) => Some((Common::Number, "tab")),
            (_, [Action::ToggleFullscreen]) => Some((Common::Fullscreen, "window")),
            (_, [Action::ClosePane]) => Some((Common::Close, "pane")),
            (_, [Action::CloseTab]) => Some((Common::Close, "tab")),
            (_, [Action::Quit]) => Some((Common::Quit, "")),
            (_, [Action::NextTab]) => {
                next_prev[0].push(f.keys());
                continue;
            }
            (_, [Action::PrevTab]) => {
                next_prev[1].push(f.keys());
                continue;
            }
            // The finders are in the Type section, with their keys.
            (_, [a]) if TYPED.iter().any(|(t, _)| t == a) => continue,
            _ => None,
        };
        match common {
            Some((c, noun)) => shared.push((c, noun, vec![f.keys()])),
            None => product.push(f),
        }
    }
    if !next_prev[0].is_empty() || !next_prev[1].is_empty() {
        shared.push((Common::NextPrev, "tab", next_prev.concat()));
    }
    let quit_keys = FIXED_CHORDS[2].0;
    match shared.iter_mut().find(|(c, _, _)| *c == Common::Quit) {
        Some((_, _, keys)) => keys.push(quit_keys.to_string()),
        None => shared.push((Common::Quit, "", vec![quit_keys.to_string()])),
    }
    shared.sort_by_key(|(c, _, _)| Common::ALL.iter().position(|x| x == c));
    for (c, noun, keys) in &shared {
        help.shared(*c, noun, keys);
    }
    if !aliases(km).is_empty() {
        help.push(Row {
            section: Section::Shared,
            group: String::new(),
            keys: "ctrl+shift+<key>".into(),
            what: "does what cmd+<key> does, for every one-press cmd chord".into(),
        });
    }

    for f in product {
        help.product("", &f.keys(), &f.what(km));
    }
    for (keys, what, _) in &FIXED_CHORDS[..2] {
        help.product("", keys, what);
    }
    let leave = leave_keys(km);
    if !leave.is_empty() {
        help.product("", &klug_help::either(&leave), "leave a group or mode");
    }
    for m in km.mode_names() {
        let group = match mode_entry(km, m) {
            Some(e) => format!("{m}  {e}"),
            None => m.clone(),
        };
        for f in folds(km, Some(m)) {
            help.product(&group, &f.keys(), &f.what(km));
        }
    }
    for b in BUILTIN_MODES {
        let entry = b
            .opened_by
            .as_ref()
            .and_then(|a| keys_for(km, a).into_iter().next());
        let group = match entry {
            Some(e) => format!("{}  {e}", b.name),
            None => b.name.to_string(),
        };
        for k in b.keys() {
            help.product(&group, k.keys, k.full);
        }
        // Copy mode has no `/` of its own; whoever looks for one there
        // should find where searching the scrollback is.
        if std::ptr::eq(b, &COPY_MODE)
            && let Some(search) = keys_for(km, &Action::Search).into_iter().next()
        {
            help.product(
                &group,
                "(search)",
                &format!("not in copy mode: q, then {search} searches the scrollback"),
            );
        }
    }
    help
}

/// The Type section: the palette and its commands, the finders, this
/// help's own filter.
fn typed(km: &Keymap, help: &mut Help) {
    let palette = keys_for(km, &Action::Palette);
    let open = if palette.is_empty() {
        // Unbound: it's still the `palette` action of any other key.
        "(unbound)".to_string()
    } else {
        klug_help::either(&palette)
    };
    help.typed(
        &open,
        "the palette: type a command (split, vsp, tab 3, rename tab <name>, theme <name>, upgrade, ...; every one is listed below)",
    );
    for (action, what) in &TYPED {
        let keys = keys_for(km, action);
        if !keys.is_empty() {
            help.typed(&klug_help::either(&keys), what);
        }
    }
    help.typed("(this help)", "type to filter; Esc clears, then closes");
    help.typed(
        "ply keymap <preset>",
        "(in a shell) print a keymap: save it as ~/.ply/keymaps/<name>.toml, edit, set [keys] preset",
    );
    let group = match palette.first() {
        Some(k) => format!("palette commands  {k}"),
        None => "palette commands".to_string(),
    };
    for (cmd, what) in ply_palette::commands() {
        help.push(Row {
            section: Section::Type,
            group: group.clone(),
            keys: cmd.to_string(),
            what: what.to_string(),
        });
    }
}

/// What a binding does once `normal` and the mode it's in are dropped
/// (they are how you leave, not what it does).
pub(crate) fn doing(acts: &[Action], mode: Option<&str>) -> Vec<Action> {
    acts.iter()
        .filter(|a| !matches!(a, Action::Mode(m) if m == "normal" || Some(m.as_str()) == mode))
        .cloned()
        .collect()
}

/// The `ctrl+shift+<key>` twins `ctrl_shift_alias` adds for every
/// unshifted `cmd+<key>` chord: said once in the shared section instead of
/// doubling every row.
pub fn aliases(km: &Keymap) -> Vec<KeyChord> {
    km.bindings(None)
        .into_iter()
        .filter(|(c, acts)| {
            c.ctrl && c.shift && !c.cmd && !c.alt && {
                let twin = KeyChord {
                    cmd: true,
                    ctrl: false,
                    shift: false,
                    ..*c
                };
                km.lookup(None, &twin) == Some(*acts)
            }
        })
        .map(|(c, _)| c)
        .collect()
}

/// The keys that only leave a mode (`[modes."*"]` Esc / Enter), once.
fn leave_keys(km: &Keymap) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for m in km.mode_names() {
        for (c, acts) in km.bindings(Some(m)) {
            let leaves = acts
                .iter()
                .all(|a| matches!(a, Action::Mode(n) if n == "normal"));
            if leaves && !out.contains(&c.name()) {
                out.push(c.name());
            }
        }
    }
    out
}

/// How you get into `mode`: its direct chord (`cmd+p`), or the chord of
/// the mode that enters it and its key (`cmd+p r`).
fn mode_entry(km: &Keymap, mode: &str) -> Option<String> {
    let enters = |level: Option<&str>| {
        km.bindings(level)
            .into_iter()
            .find(|(_, acts)| {
                acts.iter()
                    .any(|a| matches!(a, Action::Mode(m) if m == mode))
            })
            .map(|(c, _)| c.name())
    };
    if let Some(c) = enters(None) {
        return Some(c);
    }
    km.mode_names().iter().find_map(|parent| {
        let key = enters(Some(parent))?;
        let parent = km
            .bindings(None)
            .into_iter()
            .find(|(_, acts)| acts == &[Action::Mode(parent.clone())])?;
        Some(format!("{} {key}", parent.0.name()))
    })
}

/// Every chord that does `action` and nothing else: direct ones first,
/// then each mode's, spelled with the way in (`cmd+e`, `cmd+g f`).
fn keys_for(km: &Keymap, action: &Action) -> Vec<String> {
    let alias = aliases(km);
    let mut out: Vec<String> = km
        .bindings(None)
        .into_iter()
        .filter(|(c, acts)| !alias.contains(c) && doing(acts, None) == [action.clone()])
        .map(|(c, _)| c.name())
        .collect();
    for m in km.mode_names() {
        let Some(entry) = mode_entry(km, m) else {
            continue;
        };
        for (c, acts) in km.bindings(Some(m)) {
            if doing(acts, Some(m)) == [action.clone()] {
                out.push(format!("{entry} {}", c.name()));
            }
        }
    }
    out
}

/// What makes bindings one row.
#[derive(PartialEq)]
enum Kind {
    /// `tab 1` … `tab 9`.
    Tabs,
    /// One action in four directions (`focus left` … `focus right`): the
    /// label without its direction.
    Dir(String),
    /// The same actions.
    Same(String),
}

/// Bindings that read as one row: their chords and what they do.
struct Fold {
    kind: Kind,
    actions: Vec<Action>,
    chords: Vec<(KeyChord, usize)>,
}

fn dir_of(a: &Action) -> Option<Direction> {
    match a {
        Action::Focus(d)
        | Action::Resize(d)
        | Action::MoveTab(d)
        | Action::MovePane(Some(d))
        | Action::MoveFloat(d) => Some(*d),
        _ => None,
    }
}

fn dir_rank(d: Direction) -> usize {
    match d {
        Direction::Left => 0,
        Direction::Down => 1,
        Direction::Up => 2,
        Direction::Right => 3,
    }
}

/// One level's bindings as rows: the same actions share a row, as do one
/// action's four directions and the nine tab numbers. The aliases and
/// the keys that only leave the mode are left out (said elsewhere once).
fn folds(km: &Keymap, mode: Option<&str>) -> Vec<Fold> {
    let alias = if mode.is_none() {
        aliases(km)
    } else {
        Vec::new()
    };
    let mut out: Vec<Fold> = Vec::new();
    for (chord, acts) in km.bindings(mode) {
        if alias.contains(&chord) {
            continue;
        }
        let actions = doing(acts, mode);
        let (kind, rank) = match actions.as_slice() {
            [] => continue,
            [Action::GoToTab(n)] => (Kind::Tabs, *n as usize),
            [a] if dir_of(a).is_some() => {
                let label = a.label();
                let base = label.rsplit_once(' ').map_or(label.as_str(), |(b, _)| b);
                (Kind::Dir(base.to_string()), dir_of(a).map_or(0, dir_rank))
            }
            _ => (Kind::Same(label_of(&actions)), 0),
        };
        match out.iter_mut().find(|f| f.kind == kind) {
            Some(f) => f.chords.push((chord, rank)),
            None => out.push(Fold {
                kind,
                actions,
                chords: vec![(chord, rank)],
            }),
        }
    }
    out
}

fn label_of(actions: &[Action]) -> String {
    actions
        .iter()
        .map(Action::label)
        .collect::<Vec<_>>()
        .join(" + ")
}

impl Fold {
    /// The chords, folded: the chords that differ only in their last key
    /// share one prefix (`cmd+h/j/k/l`, `cmd+1-9`), the rest are listed.
    fn keys(&self) -> String {
        let mut chords = self.chords.clone();
        if !matches!(self.kind, Kind::Same(_)) {
            chords.sort_by_key(|(_, rank)| *rank);
        }
        // Families: same modifiers, and a named key (left) never folds
        // with a letter (h). The `+` key stays on its own: `+/=` would
        // read back as a `+` prefix.
        let mut families: Vec<((String, bool, bool), Vec<String>)> = Vec::new();
        for (c, _) in &chords {
            let name = c.name();
            let cut = name[..name.len() - 1].rfind('+').map_or(0, |i| i + 1);
            let fam = (
                name[..cut].to_string(),
                !matches!(c.key, KeyName::Char(_)),
                c.key == KeyName::Char('+'),
            );
            match families.iter_mut().find(|(f, _)| *f == fam) {
                Some((_, names)) => names.push(name),
                None => families.push((fam, vec![name])),
            }
        }
        families
            .iter()
            .map(|(_, names)| klug_help::join_keys(names))
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn what(&self, km: &Keymap) -> String {
        match &self.kind {
            Kind::Tabs => {
                let mut ns: Vec<usize> = self.chords.iter().map(|(_, n)| *n).collect();
                ns.sort_unstable();
                ns.dedup();
                let run = ns.len() >= 3 && ns.windows(2).all(|w| w[1] == w[0] + 1);
                if run {
                    format!("go to tab {}-{}", ns[0], ns[ns.len() - 1])
                } else {
                    let ns: Vec<String> = ns.iter().map(usize::to_string).collect();
                    format!("go to tab {}", ns.join(", "))
                }
            }
            Kind::Dir(base) => {
                let mut ds: Vec<usize> = self.chords.iter().map(|(_, r)| *r).collect();
                ds.sort_unstable();
                ds.dedup();
                let words: Vec<&str> = ds
                    .iter()
                    .map(|r| ["left", "down", "up", "right"][*r])
                    .collect();
                format!("{base} {}", words.join(" / "))
            }
            Kind::Same(label) => match self.actions.as_slice() {
                [Action::Mode(m)] if km.is_sticky(m) => {
                    format!("{m} mode: its keys repeat until Esc")
                }
                [Action::Mode(m)] => format!("{m} group: then one key (below)"),
                _ => label.clone(),
            },
        }
    }
}

/// One sidebar entry of the overlay: a section, or a group within one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Category {
    pub title: String,
    /// A group, drawn indented under its section.
    pub nested: bool,
    /// Rows in it (matching rows while a query is typed).
    pub count: usize,
}

/// One body row of the overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewRow {
    pub key: String,
    pub desc: String,
    /// Index into `HelpView::categories`.
    pub category: usize,
    /// Char indices the fuzzy query matched in `key` / `desc`.
    pub key_hl: Vec<usize>,
    pub desc_hl: Vec<usize>,
}

/// What the overlay shows for a query: every category with its count, and
/// the selected category's rows (browsing) or the ranked matches across
/// all of them (searching).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelpView {
    pub categories: Vec<Category>,
    pub rows: Vec<ViewRow>,
    /// Rows in the whole help.
    pub total: usize,
    /// The selected category, clamped.
    pub selected: usize,
}

/// The overlay's categories, in order: each section, then its groups.
pub fn categories(help: &Help) -> Vec<(Section, String)> {
    let mut out: Vec<(Section, String)> = Vec::new();
    for r in help.rows() {
        if !out.iter().any(|(s, g)| *s == r.section && *g == r.group) {
            if !r.group.is_empty() && !out.iter().any(|(s, g)| *s == r.section && g.is_empty()) {
                // A section with only groups still gets its title.
                out.push((r.section, String::new()));
            }
            out.push((r.section, r.group.clone()));
        }
    }
    out
}

/// The category `?` opens on from a level of the hint: the group named
/// `group` (`go`, `copy mode`; its title carries the chord after two
/// spaces), Kludge's "Here". `None` for the ⌘ level: the help's own
/// first category (Type), as ⌘? has always opened it.
pub fn scope(help: &Help, group: Option<&str>) -> usize {
    let Some(group) = group else {
        return 0;
    };
    categories(help)
        .iter()
        .position(|(_, g)| g == group || g.starts_with(&format!("{group}  ")))
        .unwrap_or(0)
}

/// The overlay for `query`: browsing shows category `selected`; a query
/// fuzzy-ranks every row (nucleo, fzf-style: each space-separated word
/// must match) by its keys, text and category.
pub fn view(
    help: &Help,
    query: &str,
    selected: usize,
    matcher: &mut ply_finder::Finder,
) -> HelpView {
    let cats = categories(help);
    let rows = help.rows();
    let cat_of = |r: &Row| {
        cats.iter()
            .position(|(s, g)| *s == r.section && *g == r.group)
            .unwrap_or(0)
    };
    let title = |i: usize| {
        let (s, g) = &cats[i];
        if g.is_empty() {
            help.title(*s)
        } else {
            g.clone()
        }
    };
    let selected = selected.min(cats.len().saturating_sub(1));
    let mut counts = vec![0usize; cats.len()];
    let out_rows: Vec<ViewRow> = if query.is_empty() {
        for r in rows.iter().copied() {
            counts[cat_of(r)] += 1;
        }
        rows.iter()
            .copied()
            .filter(|r| cat_of(r) == selected)
            .map(|r| ViewRow {
                key: r.keys.clone(),
                desc: r.what.clone(),
                category: selected,
                key_hl: Vec::new(),
                desc_hl: Vec::new(),
            })
            .collect()
    } else {
        let hay: Vec<String> = rows
            .iter()
            .copied()
            .map(|r| format!("{}  {}  {}", r.keys, r.what, title(cat_of(r))))
            .collect();
        matcher
            .rank_with_indices(&hay, query)
            .into_iter()
            .map(|(m, hl)| {
                let r = rows[m.index];
                let cat = cat_of(r);
                counts[cat] += 1;
                let klen = r.keys.chars().count();
                let dlen = r.what.chars().count();
                ViewRow {
                    key: r.keys.clone(),
                    desc: r.what.clone(),
                    category: cat,
                    key_hl: hl.iter().copied().filter(|&i| i < klen).collect(),
                    desc_hl: hl
                        .iter()
                        .filter_map(|&i| i.checked_sub(klen + 2))
                        .filter(|&i| i < dlen)
                        .collect(),
                }
            })
            .collect()
    };
    HelpView {
        categories: (0..cats.len())
            .map(|i| Category {
                title: title(i),
                nested: !cats[i].1.is_empty(),
                count: counts[i],
            })
            .collect(),
        rows: out_rows,
        total: rows.len(),
        selected,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ply() -> Help {
        build(&Keymap::preset("ply"))
    }

    #[test]
    fn chords_are_named_the_way_keymap_files_spell_them() {
        let n = |s: &str| KeyChord::parse(s).unwrap().name();
        assert_eq!(n("cmd+d"), "cmd+d");
        assert_eq!(n("cmd+shift+p"), "cmd+shift+p");
        assert_eq!(n("ctrl+cmd+f"), "ctrl+cmd+f");
        assert_eq!(n("H"), "H");
        assert_eq!(n("cmd+left"), "cmd+left");
        assert_eq!(n("space"), "space");
        assert_eq!(n("cmd+?"), "cmd+?");
        // Every name parses back to its chord.
        for s in ["ctrl+shift+w", "cmd+shift+=", "+", "esc", "alt+H", "f5"] {
            let c = KeyChord::parse(s).unwrap();
            assert_eq!(KeyChord::parse(&c.name()), Some(c), "{s}");
        }
    }

    /// Type first, then the shared keys, then Ply's: the one order.
    #[test]
    fn sections_come_in_the_shared_order_type_first() {
        for preset in ["ply", "zellij"] {
            let help = build(&Keymap::preset(preset));
            assert_eq!(help.sections(), Section::ORDER.to_vec(), "{preset}");
            let rows = help.rows();
            assert_eq!(rows[0].section, Section::Type);
            let order: Vec<usize> = rows
                .iter()
                .map(|r| Section::ORDER.iter().position(|s| *s == r.section).unwrap())
                .collect();
            assert!(order.windows(2).all(|w| w[0] <= w[1]), "{preset}");
        }
        // The overlay's categories follow the same order.
        let cats = categories(&ply());
        assert_eq!(cats[0], (Section::Type, String::new()));
        assert!(cats[1].1.starts_with("palette commands"));
    }

    /// Every binding of the live keymap is in the help: the direct chords
    /// (bar the ctrl+shift twins, which one shared row covers), each
    /// mode's keys in its own group, and the built-in modes' table.
    #[test]
    fn every_binding_is_in_the_help() {
        for preset in ["ply", "zellij"] {
            let km = Keymap::preset(preset);
            let help = build(&km);
            let alias = aliases(&km);
            assert_eq!(
                !alias.is_empty(),
                help.covers("ctrl+shift+<key>"),
                "{preset}"
            );
            for (c, _) in km.bindings(None) {
                if alias.contains(&c) {
                    continue;
                }
                assert!(help.covers(&c.name()), "{preset}: {}", c.name());
            }
            let rows = help.rows();
            for m in km.mode_names() {
                for (c, acts) in km.bindings(Some(m)) {
                    if doing(acts, Some(m)).is_empty() {
                        // Esc / Enter: the one "leave" row.
                        assert!(help.covers(&c.name()), "{preset}: {m} {}", c.name());
                        continue;
                    }
                    // In this mode's own group, not just somewhere.
                    let found = rows.iter().any(|r| {
                        (r.group == *m || r.group.starts_with(&format!("{m}  ")))
                            && klug_help::expand_keys(&r.keys).contains(&c.name())
                    });
                    assert!(found, "{preset}: {m} {}", c.name());
                }
            }
            for b in BUILTIN_MODES {
                for here in b.keys() {
                    for k in klug_help::expand_keys(here.keys) {
                        assert!(help.covers(&k), "{preset}: {} {k}", b.name);
                    }
                }
            }
            for (keys, _, _) in FIXED_CHORDS {
                for k in klug_help::expand_keys(keys) {
                    assert!(help.covers(&k), "{preset}: {k}");
                }
            }
        }
    }

    /// The point of the Type section: the palette, with the chord that
    /// opens it and every command it takes.
    #[test]
    fn the_palette_and_its_commands_lead_the_help() {
        let help = ply();
        let rows = help.rows();
        assert_eq!(rows[0].keys, "cmd+:, cmd+;");
        assert!(rows[0].what.starts_with("the palette: type a command"));
        for (cmd, _) in ply_palette::commands() {
            assert!(
                rows.iter()
                    .any(|r| r.section == Section::Type && r.keys == cmd),
                "{cmd}"
            );
        }
        // The shared keys use the shared wording.
        let shared: Vec<(&str, &str)> = rows
            .iter()
            .filter(|r| r.section == Section::Shared)
            .map(|r| (r.keys.as_str(), r.what.as_str()))
            .collect();
        for want in [
            ("cmd+?, cmd+/", "this help (type to filter)"),
            (
                "cmd+h/j/k/l, cmd+shift+left/down/up/right",
                "focus pane left / down / up / right",
            ),
            ("cmd+left/down/up/right", "resize pane"),
            ("cmd+1-9", "go to tab 1-9"),
            ("cmd+]/[", "next / previous tab"),
            ("ctrl+cmd+f", "fullscreen window"),
            ("cmd+w", "close pane"),
            ("cmd+q, ctrl+shift+q", "quit"),
        ] {
            assert!(shared.contains(&want), "{want:?} in {shared:?}");
        }
        assert_eq!(help.title(Section::Shared), "Shared keys (leader: cmd)");
    }

    /// Through the overlay's own fuzzy filter: a word keeps its rows, a
    /// second narrows them, nonsense leaves nothing.
    #[test]
    fn the_filter_narrows_as_you_type() {
        let help = ply();
        let mut m = ply_finder::Finder::new();
        let all = view(&help, "", 0, &mut m).total;
        let tab = view(&help, "tab", 0, &mut m);
        let tab_next = view(&help, "tab next", 0, &mut m);
        let none = view(&help, "qqxzzv", 0, &mut m);
        assert!(tab.rows.len() < all && !tab.rows.is_empty());
        assert!(tab_next.rows.len() < tab.rows.len() && !tab_next.rows.is_empty());
        assert!(none.rows.is_empty());
        assert!(
            tab_next
                .rows
                .iter()
                .any(|r| r.key == "cmd+]/[" && r.desc == "next / previous tab")
        );
        // The category counts add up to the hits.
        let n: usize = tab.categories.iter().map(|c| c.count).sum();
        assert_eq!(n, tab.rows.len());
        // A group's name finds its keys.
        let panes = view(&help, "panes split", 0, &mut m);
        assert!(
            panes
                .rows
                .iter()
                .any(|r| { help_title(&panes, r).starts_with("panes") && r.key == "s" })
        );
    }

    /// The words someone types to find copy mode's keys each find one of
    /// its rows by the row's own text, not only by the group's title.
    #[test]
    fn copy_mode_keys_are_found_by_the_obvious_words() {
        for preset in ["ply", "zellij"] {
            let help = build(&Keymap::preset(preset));
            let mut m = ply_finder::Finder::new();
            for word in [
                "copy",
                "select",
                "selection",
                "visual",
                "line",
                "word",
                "yank",
                "page",
                "top",
                "bottom",
                "search",
            ] {
                let v = view(&help, word, 0, &mut m);
                let hit = v.rows.iter().any(|r| {
                    help_title(&v, r).starts_with("copy mode")
                        && format!("{} {}", r.key, r.desc)
                            .to_lowercase()
                            .contains(word)
                });
                assert!(hit, "{preset}: `{word}` finds no copy-mode row");
            }
            // The search pointer names the chord the keymap really binds.
            let rows = help.rows();
            let note = rows
                .iter()
                .find(|r| r.group.starts_with("copy mode") && r.keys == "(search)")
                .expect("search pointer");
            let chord = keys_for(&Keymap::preset(preset), &Action::Search)[0].clone();
            assert!(note.what.contains(&chord), "{preset}: {}", note.what);
        }
    }

    fn help_title<'a>(v: &'a HelpView, r: &ViewRow) -> &'a str {
        &v.categories[r.category].title
    }

    /// Browsing shows one category: the first is Type, and every row of
    /// the help is in exactly one.
    #[test]
    fn browsing_walks_the_categories() {
        let help = ply();
        let mut m = ply_finder::Finder::new();
        let v = view(&help, "", 0, &mut m);
        assert_eq!(v.categories[0].title, "Type");
        assert!(!v.categories[0].nested);
        assert_eq!(v.rows[0].key, "cmd+:, cmd+;");
        let sum: usize = v.categories.iter().map(|c| c.count).sum();
        assert_eq!(sum, v.total);
        // Out of range clamps to the last.
        let last = view(&help, "", 999, &mut m);
        assert_eq!(last.selected, v.categories.len() - 1);
        assert_eq!(last.rows.len(), v.categories[last.selected].count);
    }
}
