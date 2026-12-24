//! The overview's (`alt+o`) and the chooser's keys as tables that their
//! key handlers match on and their lists print, so the two cannot
//! disagree: `overview_key` asks [`overview_act`] what a key does and
//! matches on the answer; the `?` list, the hint line and the key help
//! print [`overview_rows`], whose keys are spelled from the same
//! [`Trigger`]s. The same for the chooser ([`chooser_act`],
//! [`chooser_rows`]).
//!
//! Before 3.1.0 the `?` list was hand-written beside the handler and had
//! drifted: shift+Backspace closing the highlighted window, Space
//! starting a search and `?` itself were not on it.

use tatami_keymap::{KeyName, Mods};

/// Which key a trigger answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyPat {
    Key(KeyName),
    /// `1` to `9`.
    Digit,
    /// Any character key (a letter, a digit, punctuation).
    AnyChar,
}

/// Which modifiers a trigger answers. Cmd never reaches the overview,
/// and ctrl only as ctrl alone with `n`, `r`, `d`, `p` or `o`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModsPat {
    Any,
    NoShift,
    Shift,
    /// Ctrl alone.
    Ctrl,
}

/// When a trigger answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    Always,
    /// Not searching (the desk as a list).
    Listing,
    /// A search (or a name) is being typed.
    Searching,
    /// Not searching, a window highlighted.
    OnWindow,
    /// Shift held and a window highlighted, searching or not.
    ShiftOnWindow,
}

/// One key the overview or the chooser answers, and what it does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trigger<A> {
    pub key: KeyPat,
    pub mods: ModsPat,
    pub when: When,
    pub act: A,
}

/// What a key does on the overview.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OverviewAct {
    Close,
    /// Close the highlighted window.
    CloseWindow,
    /// Send the highlighted window to the monitor beside (`←`: left).
    SendMonitor,
    /// Move the highlighted window to a workspace, by name.
    MoveToWorkspace,
    /// The highlighted window alone on a workspace named after its app
    /// (`move-node-to-own-workspace`).
    OwnWorkspace,
    NewWorkspace,
    Rename,
    Delete,
    /// Always open the highlighted window's app in its workspace.
    Pin,
    /// Show the highlighted monitor's windows.
    Expand,
    /// Hide them.
    Collapse,
    /// Open monitor N.
    OpenMonitor,
    /// Show or hide the `?` list.
    ToggleKeys,
    Search,
    /// Focus the window with that letter (none: close, the key goes on).
    Pick,
    /// Enter: show the workspace, focus the window, open the monitor, run
    /// the key.
    Go,
    /// Backspace while searching.
    Edit,
    Down,
    Up,
    /// A character while searching.
    Text,
    /// Any other key while searching: nothing.
    Ignore,
    /// Any other key on the list: the overview closes and the key goes on.
    Leave,
}

/// What a key does on the chooser.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ChooserAct {
    /// Esc: the program stays where it was put.
    Keep,
    /// Enter: it goes to the highlighted line.
    Put,
    Down,
    Up,
    /// Any other key: the chooser goes (the program stays) and the key
    /// goes on to the app or to Tatami's bindings.
    Other,
}

use KeyPat as K;
use ModsPat as M;
use When as W;

const fn t<A>(key: KeyPat, mods: ModsPat, when: When, act: A) -> Trigger<A> {
    Trigger {
        key,
        mods,
        when,
        act,
    }
}

/// The overview's keys in the order `overview_key` tries them: the first
/// that matches decides.
pub const OVERVIEW_TRIGGERS: &[Trigger<OverviewAct>] = &[
    t(
        K::Key(KeyName::Escape),
        M::Any,
        W::Always,
        OverviewAct::Close,
    ),
    // `q` closes the highlighted window (no window gets that letter);
    // shift acts on it as the chords do on the focused one.
    t(
        K::Key(KeyName::Char('q')),
        M::NoShift,
        W::OnWindow,
        OverviewAct::CloseWindow,
    ),
    t(
        K::Key(KeyName::Backspace),
        M::Shift,
        W::ShiftOnWindow,
        OverviewAct::CloseWindow,
    ),
    t(
        K::Key(KeyName::Left),
        M::Shift,
        W::ShiftOnWindow,
        OverviewAct::SendMonitor,
    ),
    t(
        K::Key(KeyName::Right),
        M::Shift,
        W::ShiftOnWindow,
        OverviewAct::SendMonitor,
    ),
    t(
        K::Key(KeyName::Enter),
        M::Shift,
        W::ShiftOnWindow,
        OverviewAct::MoveToWorkspace,
    ),
    // Ctrl, because every plain letter but `q` picks a window and while
    // searching it is text; `+`, `=` and `-` outside a search.
    t(
        K::Key(KeyName::Char('n')),
        M::Ctrl,
        W::Always,
        OverviewAct::NewWorkspace,
    ),
    t(
        K::Key(KeyName::Char('=')),
        M::Shift,
        W::Listing,
        OverviewAct::NewWorkspace,
    ),
    t(
        K::Key(KeyName::Char('r')),
        M::Ctrl,
        W::Always,
        OverviewAct::Rename,
    ),
    t(
        K::Key(KeyName::Char('=')),
        M::Any,
        W::Listing,
        OverviewAct::Rename,
    ),
    t(
        K::Key(KeyName::Char('d')),
        M::Ctrl,
        W::Always,
        OverviewAct::Delete,
    ),
    t(
        K::Key(KeyName::Char('p')),
        M::Ctrl,
        W::Always,
        OverviewAct::Pin,
    ),
    t(
        K::Key(KeyName::Char('o')),
        M::Ctrl,
        W::Always,
        OverviewAct::OwnWorkspace,
    ),
    t(
        K::Key(KeyName::Char('-')),
        M::Any,
        W::Listing,
        OverviewAct::Delete,
    ),
    t(
        K::Key(KeyName::Right),
        M::Any,
        W::Listing,
        OverviewAct::Expand,
    ),
    t(
        K::Key(KeyName::Left),
        M::Any,
        W::Listing,
        OverviewAct::Collapse,
    ),
    t(K::Digit, M::Any, W::Listing, OverviewAct::OpenMonitor),
    t(
        K::Key(KeyName::Char('/')),
        M::Shift,
        W::Listing,
        OverviewAct::ToggleKeys,
    ),
    t(
        K::Key(KeyName::Char('/')),
        M::Any,
        W::Listing,
        OverviewAct::Search,
    ),
    t(
        K::Key(KeyName::Space),
        M::Any,
        W::Listing,
        OverviewAct::Search,
    ),
    t(K::AnyChar, M::Any, W::Listing, OverviewAct::Pick),
    t(K::Key(KeyName::Enter), M::Any, W::Always, OverviewAct::Go),
    t(
        K::Key(KeyName::Backspace),
        M::Any,
        W::Searching,
        OverviewAct::Edit,
    ),
    t(
        K::Key(KeyName::Down),
        M::NoShift,
        W::Always,
        OverviewAct::Down,
    ),
    t(
        K::Key(KeyName::Tab),
        M::NoShift,
        W::Always,
        OverviewAct::Down,
    ),
    t(K::Key(KeyName::Up), M::Any, W::Always, OverviewAct::Up),
    t(K::Key(KeyName::Tab), M::Any, W::Always, OverviewAct::Up),
    t(K::AnyChar, M::Any, W::Searching, OverviewAct::Text),
    t(
        K::Key(KeyName::Space),
        M::Any,
        W::Searching,
        OverviewAct::Text,
    ),
];

/// The overview's keys as its `?` list and the key help read them, in
/// reading order: what each does, and the word its hint uses. The keys
/// are spelled from [`OVERVIEW_TRIGGERS`] ([`overview_rows`]).
pub const OVERVIEW_WORDS: &[(OverviewAct, &str, &str)] = &[
    (OverviewAct::Up, "move the highlight up", "move"),
    (OverviewAct::Down, "move the highlight down", "move"),
    (OverviewAct::Expand, "show a monitor's windows", ""),
    (OverviewAct::Collapse, "hide a monitor's windows", ""),
    (
        OverviewAct::Go,
        "show the workspace, focus the window",
        "go",
    ),
    (OverviewAct::Pick, "focus the window with that letter", ""),
    (OverviewAct::OpenMonitor, "open monitor N", ""),
    (
        OverviewAct::Search,
        "search windows, workspaces and keys",
        "search",
    ),
    (OverviewAct::Text, "while searching: type the words", ""),
    (
        OverviewAct::Edit,
        "while searching: delete a letter",
        "edit",
    ),
    (OverviewAct::ToggleKeys, "show or hide this list", "keys"),
    (OverviewAct::CloseWindow, "close the highlighted window", ""),
    (
        OverviewAct::SendMonitor,
        "send the window to the monitor beside",
        "",
    ),
    (
        OverviewAct::MoveToWorkspace,
        "move the window to a workspace, by name",
        "",
    ),
    (
        OverviewAct::OwnWorkspace,
        "the window alone on a workspace of its app's name",
        "",
    ),
    (
        OverviewAct::NewWorkspace,
        "new workspace on this monitor",
        "",
    ),
    (
        OverviewAct::Rename,
        "rename (label) this workspace or monitor",
        "",
    ),
    (
        OverviewAct::Delete,
        "delete this workspace (when empty)",
        "",
    ),
    (OverviewAct::Pin, "always open this window's app here", ""),
    (OverviewAct::Close, "close", "close"),
];

/// The key words for the hint line, listing (`Enter go  / search  ? keys`)
/// and searching.
const OVERVIEW_HINT_LISTING: &[OverviewAct] = &[
    OverviewAct::Up,
    OverviewAct::Down,
    OverviewAct::Go,
    OverviewAct::Search,
    OverviewAct::ToggleKeys,
    OverviewAct::Close,
];
const OVERVIEW_HINT_SEARCHING: &[OverviewAct] = &[
    OverviewAct::Up,
    OverviewAct::Down,
    OverviewAct::Go,
    OverviewAct::Edit,
    OverviewAct::Close,
];

/// The chooser's keys, in the order `chooser_key` tries them. Only keys
/// with no ctrl, alt or cmd reach it.
pub const CHOOSER_TRIGGERS: &[Trigger<ChooserAct>] = &[
    t(K::Key(KeyName::Escape), M::Any, W::Always, ChooserAct::Keep),
    t(K::Key(KeyName::Enter), M::Any, W::Always, ChooserAct::Put),
    t(
        K::Key(KeyName::Down),
        M::NoShift,
        W::Always,
        ChooserAct::Down,
    ),
    t(
        K::Key(KeyName::Tab),
        M::NoShift,
        W::Always,
        ChooserAct::Down,
    ),
    t(K::Key(KeyName::Up), M::Any, W::Always, ChooserAct::Up),
    t(K::Key(KeyName::Tab), M::Any, W::Always, ChooserAct::Up),
];

/// The chooser's keys as its hint and the key help read them.
pub const CHOOSER_WORDS: &[(ChooserAct, &str, &str)] = &[
    (ChooserAct::Up, "move the highlight up", "move"),
    (ChooserAct::Down, "move the highlight down", "move"),
    (ChooserAct::Put, "put the program there", "put it there"),
    (ChooserAct::Keep, "keep it where it is", "keep"),
];

/// What the chooser says about any other key (not a trigger: the rest).
pub const CHOOSER_OTHER: (&str, &str) = (
    "other keys",
    "keep it where it is; the key goes on to the app",
);

/// What the overview says about any other key.
pub const OVERVIEW_OTHER: (&str, &str) = ("other keys", "close; the key goes on");

fn key_ok(p: KeyPat, k: KeyName) -> bool {
    match p {
        K::Key(want) => want == k,
        K::Digit => matches!(k, KeyName::Char('1'..='9')),
        K::AnyChar => matches!(k, KeyName::Char(_)),
    }
}

fn mods_ok(p: ModsPat, m: Mods) -> bool {
    match p {
        M::Any => true,
        M::NoShift => !m.shift,
        M::Shift => m.shift,
        M::Ctrl => m.ctrl && !m.alt && !m.shift && !m.cmd,
    }
}

/// The overview's answer to `key` with `mods`, `searching` or not, with a
/// window highlighted or not: the first of [`OVERVIEW_TRIGGERS`] that
/// matches, else [`OverviewAct::Ignore`] (searching) or
/// [`OverviewAct::Leave`].
pub fn overview_act(key: KeyName, mods: Mods, searching: bool, on_window: bool) -> OverviewAct {
    let when_ok = |w: When| match w {
        W::Always => true,
        W::Listing => !searching,
        W::Searching => searching,
        W::OnWindow => !searching && on_window,
        W::ShiftOnWindow => mods.shift && on_window,
    };
    OVERVIEW_TRIGGERS
        .iter()
        .find(|tr| key_ok(tr.key, key) && mods_ok(tr.mods, mods) && when_ok(tr.when))
        .map_or(
            if searching {
                OverviewAct::Ignore
            } else {
                OverviewAct::Leave
            },
            |tr| tr.act,
        )
}

/// The chooser's answer to a key with no ctrl, alt or cmd.
pub fn chooser_act(key: KeyName, mods: Mods) -> ChooserAct {
    CHOOSER_TRIGGERS
        .iter()
        .find(|tr| key_ok(tr.key, key) && mods_ok(tr.mods, mods))
        .map_or(ChooserAct::Other, |tr| tr.act)
}

/// A trigger as its list spells it: `ctrl+n`, `+`, `⇧←`, `a–z`, `Esc`.
pub fn trigger_label<A>(tr: &Trigger<A>) -> String {
    let shift = matches!(tr.mods, M::Shift);
    let ctrl = matches!(tr.mods, M::Ctrl);
    let base = match tr.key {
        K::Digit => "1–9".to_string(),
        K::AnyChar => "a–z".to_string(),
        K::Key(KeyName::Char(c)) if shift => match c {
            '=' => return "+".into(),
            '/' => return "?".into(),
            c => c.to_uppercase().collect(),
        },
        K::Key(k) => key_glyph(k),
    };
    match (ctrl, shift) {
        (true, _) => format!("ctrl+{base}"),
        (false, true) => format!("⇧{base}"),
        _ => base,
    }
}

/// A key as the lists spell it (`Esc`, `↑`, `⌫`).
pub fn key_glyph(k: KeyName) -> String {
    match k {
        KeyName::Char(c) => c.to_string(),
        KeyName::Enter => "Enter".into(),
        KeyName::Tab => "Tab".into(),
        KeyName::Escape => "Esc".into(),
        KeyName::Space => "Space".into(),
        KeyName::Backspace => "⌫".into(),
        KeyName::Up => "↑".into(),
        KeyName::Down => "↓".into(),
        KeyName::Left => "←".into(),
        KeyName::Right => "→".into(),
        KeyName::PageUp => "PgUp".into(),
        KeyName::PageDown => "PgDn".into(),
        KeyName::Home => "Home".into(),
        KeyName::End => "End".into(),
        KeyName::F(n) => format!("F{n}"),
    }
}

/// Every key that does `act`, spelled and in trigger order, each once:
/// `ctrl+n  +`. A trigger whose mods are "any" is spelled as its key
/// alone, and a shifted Tab as `⇧Tab`.
fn label_of<A: PartialEq + Copy>(triggers: &[Trigger<A>], act: A) -> String {
    let mut out: Vec<String> = Vec::new();
    for tr in triggers.iter().filter(|tr| tr.act == act) {
        let mut l = trigger_label(tr);
        // `Up` answers a shifted Tab: the unshifted one went to `Down`.
        if tr.key == K::Key(KeyName::Tab) && tr.mods == M::Any {
            l = "⇧Tab".into();
        }
        if !out.contains(&l) {
            out.push(l);
        }
    }
    out.join("  ")
}

/// The overview's keys and what each does, in reading order, then the
/// words for any other key.
pub fn overview_rows() -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = OVERVIEW_WORDS
        .iter()
        .map(|(a, what, _)| (label_of(OVERVIEW_TRIGGERS, *a), what.to_string()))
        .collect();
    v.push((OVERVIEW_OTHER.0.into(), OVERVIEW_OTHER.1.into()));
    v
}

/// The chooser's keys and what each does, then any other key.
pub fn chooser_rows() -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = CHOOSER_WORDS
        .iter()
        .map(|(a, what, _)| (label_of(CHOOSER_TRIGGERS, *a), what.to_string()))
        .collect();
    v.push((CHOOSER_OTHER.0.into(), CHOOSER_OTHER.1.into()));
    v
}

/// A hint line's entries for `acts`: the first key of each and its word;
/// acts in a row with the same word share it (`↑↓ move`).
fn hint<A: PartialEq + Copy>(
    triggers: &[Trigger<A>],
    words: &[(A, &str, &str)],
    acts: &[A],
) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for a in acts {
        let Some((_, _, word)) = words.iter().find(|w| w.0 == *a) else {
            continue;
        };
        let Some(tr) = triggers.iter().find(|tr| tr.act == *a) else {
            continue;
        };
        let key = trigger_label(tr);
        match out.last_mut() {
            Some((k, w)) if w == word => k.push_str(&key),
            _ => out.push((key, word.to_string())),
        }
    }
    out
}

/// The overview's hint: `↑↓ move  Enter go  / search  ? keys  Esc close`,
/// or while searching `↑↓ move  Enter go  ⌫ edit  Esc close`. With the
/// `?` list up, its word is `hide keys`.
pub fn overview_hint(searching: bool, list_shown: bool) -> Vec<(String, String)> {
    let acts = if searching {
        OVERVIEW_HINT_SEARCHING
    } else {
        OVERVIEW_HINT_LISTING
    };
    let mut v = hint(OVERVIEW_TRIGGERS, OVERVIEW_WORDS, acts);
    if list_shown && let Some(e) = v.iter_mut().find(|e| e.1 == "keys") {
        e.1 = "hide keys".into();
    }
    v
}

/// The chooser's hint: `↑↓ move  Enter put it there  Esc keep`.
pub fn chooser_hint() -> Vec<(String, String)> {
    hint(
        CHOOSER_TRIGGERS,
        CHOOSER_WORDS,
        &[
            ChooserAct::Up,
            ChooserAct::Down,
            ChooserAct::Put,
            ChooserAct::Keep,
        ],
    )
}

/// Hint entries as one line: `key word` two spaces apart.
pub fn hint_text(entries: &[(String, String)]) -> String {
    entries
        .iter()
        .map(|(k, w)| {
            if w.is_empty() {
                k.clone()
            } else if k.is_empty() {
                w.clone()
            } else {
                format!("{k} {w}")
            }
        })
        .collect::<Vec<_>>()
        .join("  ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_KEYS: &[KeyName] = &[
        KeyName::Enter,
        KeyName::Tab,
        KeyName::Escape,
        KeyName::Space,
        KeyName::Backspace,
        KeyName::Up,
        KeyName::Down,
        KeyName::Left,
        KeyName::Right,
        KeyName::PageUp,
        KeyName::PageDown,
        KeyName::Home,
        KeyName::End,
        KeyName::F(5),
    ];

    /// Every key the overview can be handed: named keys, letters, digits,
    /// punctuation; with every mix of shift, alt and ctrl that reaches it.
    fn sweep() -> Vec<(KeyName, Mods)> {
        let mut keys: Vec<KeyName> = ALL_KEYS.to_vec();
        for c in ('a'..='z').chain('0'..='9').chain("-=[];',./`\\".chars()) {
            keys.push(KeyName::Char(c));
        }
        let mut out = Vec::new();
        for k in keys {
            for bits in 0..8u8 {
                let m = Mods {
                    shift: bits & 1 != 0,
                    alt: bits & 2 != 0,
                    ctrl: bits & 4 != 0,
                    cmd: false,
                };
                out.push((k, m));
            }
        }
        out
    }

    const OVERVIEW_ALL: &[OverviewAct] = &[
        OverviewAct::Close,
        OverviewAct::CloseWindow,
        OverviewAct::SendMonitor,
        OverviewAct::MoveToWorkspace,
        OverviewAct::NewWorkspace,
        OverviewAct::Rename,
        OverviewAct::Delete,
        OverviewAct::Pin,
        OverviewAct::Expand,
        OverviewAct::Collapse,
        OverviewAct::OpenMonitor,
        OverviewAct::ToggleKeys,
        OverviewAct::Search,
        OverviewAct::Pick,
        OverviewAct::Go,
        OverviewAct::Edit,
        OverviewAct::Down,
        OverviewAct::Up,
        OverviewAct::Text,
        OverviewAct::Ignore,
        OverviewAct::Leave,
    ];

    #[test]
    fn every_overview_act_the_handler_can_give_is_listed_and_every_listed_one_happens() {
        let listed: Vec<OverviewAct> = OVERVIEW_WORDS.iter().map(|w| w.0).collect();
        let mut seen: Vec<OverviewAct> = Vec::new();
        for (k, m) in sweep() {
            for searching in [false, true] {
                for on_window in [false, true] {
                    let a = overview_act(k, m, searching, on_window);
                    if !seen.contains(&a) {
                        seen.push(a);
                    }
                }
            }
        }
        for a in OVERVIEW_ALL {
            assert!(seen.contains(a), "{a:?} is never the answer");
            // Every answer is on the list, but for the two fallbacks,
            // which the list words as "other keys".
            if !matches!(a, OverviewAct::Ignore | OverviewAct::Leave) {
                assert!(listed.contains(a), "{a:?} has no row");
                assert!(
                    OVERVIEW_TRIGGERS.iter().any(|t| t.act == *a),
                    "{a:?} has no key"
                );
            }
        }
        // Each act listed once.
        for a in &listed {
            assert_eq!(listed.iter().filter(|x| *x == a).count(), 1, "{a:?}");
        }
    }

    /// The keys each row spells are keys that do that row's thing: each
    /// label part, pressed in a state where it applies, gives the act.
    #[test]
    fn each_spelled_key_does_what_its_row_says() {
        let plain = Mods::default();
        let shift = Mods {
            shift: true,
            ..plain
        };
        let ctrl = Mods {
            ctrl: true,
            ..plain
        };
        let a = |k, m, s, w| overview_act(k, m, s, w);
        use KeyName::*;
        use OverviewAct as O;
        assert_eq!(a(Escape, plain, true, true), O::Close);
        assert_eq!(a(Char('q'), plain, false, true), O::CloseWindow);
        assert_eq!(a(Char('q'), plain, false, false), O::Pick);
        assert_eq!(a(Char('q'), plain, true, true), O::Text);
        assert_eq!(a(Backspace, shift, false, true), O::CloseWindow);
        assert_eq!(a(Backspace, plain, false, true), O::Leave);
        assert_eq!(a(Backspace, plain, true, true), O::Edit);
        assert_eq!(a(Left, shift, false, true), O::SendMonitor);
        assert_eq!(a(Left, shift, false, false), O::Collapse);
        assert_eq!(a(Right, plain, false, false), O::Expand);
        assert_eq!(a(Right, plain, true, false), O::Ignore);
        assert_eq!(a(Enter, shift, true, true), O::MoveToWorkspace);
        assert_eq!(a(Enter, plain, true, true), O::Go);
        assert_eq!(a(Char('n'), ctrl, true, false), O::NewWorkspace);
        assert_eq!(a(Char('='), shift, false, false), O::NewWorkspace);
        assert_eq!(a(Char('='), plain, false, false), O::Rename);
        assert_eq!(a(Char('='), plain, true, false), O::Text);
        assert_eq!(a(Char('r'), ctrl, false, false), O::Rename);
        assert_eq!(a(Char('d'), ctrl, false, false), O::Delete);
        assert_eq!(a(Char('-'), plain, false, false), O::Delete);
        assert_eq!(a(Char('p'), ctrl, false, true), O::Pin);
        assert_eq!(a(Char('p'), plain, false, true), O::Pick);
        assert_eq!(a(Char('3'), plain, false, false), O::OpenMonitor);
        assert_eq!(a(Char('0'), plain, false, false), O::Pick);
        assert_eq!(a(Char('/'), shift, false, false), O::ToggleKeys);
        assert_eq!(a(Char('/'), plain, false, false), O::Search);
        assert_eq!(a(Space, plain, false, false), O::Search);
        assert_eq!(a(Space, plain, true, false), O::Text);
        assert_eq!(a(Down, plain, true, false), O::Down);
        assert_eq!(a(Down, shift, false, false), O::Leave);
        assert_eq!(a(Tab, plain, false, false), O::Down);
        assert_eq!(a(Tab, shift, false, false), O::Up);
        assert_eq!(a(Up, shift, false, false), O::Up);
        assert_eq!(a(Home, plain, false, false), O::Leave);
        assert_eq!(a(Home, plain, true, false), O::Ignore);

        // The spelling: every key named in a row's label.
        let rows = overview_rows();
        let row = |what: &str| {
            rows.iter()
                .find(|r| r.1.starts_with(what))
                .unwrap_or_else(|| panic!("{what}: {rows:#?}"))
                .0
                .clone()
        };
        assert_eq!(row("close the highlighted"), "q  ⇧⌫");
        assert_eq!(row("send the window"), "⇧←  ⇧→");
        assert_eq!(row("move the window"), "⇧Enter");
        assert_eq!(row("new workspace"), "ctrl+n  +");
        assert_eq!(row("rename"), "ctrl+r  =");
        assert_eq!(row("delete this"), "ctrl+d  -");
        assert_eq!(row("always open"), "ctrl+p");
        assert_eq!(row("search"), "/  Space");
        assert_eq!(row("show or hide this list"), "?");
        assert_eq!(row("move the highlight down"), "↓  Tab");
        assert_eq!(row("move the highlight up"), "↑  ⇧Tab");
        assert_eq!(row("open monitor"), "1–9");
        assert_eq!(row("focus the window"), "a–z");
        assert_eq!(row("while searching: delete"), "⌫");
        assert_eq!(rows.iter().find(|r| r.1 == "close").unwrap().0, "Esc");
        assert_eq!(rows.last().unwrap().0, "other keys");
    }

    #[test]
    fn the_chooser_table_and_its_handler_agree() {
        let plain = Mods::default();
        let shift = Mods {
            shift: true,
            ..plain
        };
        use ChooserAct as C;
        use KeyName::*;
        assert_eq!(chooser_act(Escape, plain), C::Keep);
        assert_eq!(chooser_act(Enter, shift), C::Put);
        assert_eq!(chooser_act(Down, plain), C::Down);
        assert_eq!(chooser_act(Down, shift), C::Other);
        assert_eq!(chooser_act(Tab, plain), C::Down);
        assert_eq!(chooser_act(Tab, shift), C::Up);
        assert_eq!(chooser_act(Up, shift), C::Up);
        assert_eq!(chooser_act(Char('a'), plain), C::Other);
        let mut seen: Vec<ChooserAct> = Vec::new();
        for (k, m) in sweep() {
            let a = chooser_act(k, m);
            if !seen.contains(&a) {
                seen.push(a);
            }
        }
        let listed: Vec<ChooserAct> = CHOOSER_WORDS.iter().map(|w| w.0).collect();
        for a in [C::Keep, C::Put, C::Down, C::Up, C::Other] {
            assert!(seen.contains(&a), "{a:?}");
            assert!(a == C::Other || listed.contains(&a), "{a:?}");
        }
        let rows = chooser_rows();
        let labels: Vec<&str> = rows.iter().map(|r| r.0.as_str()).collect();
        assert_eq!(labels, ["↑  ⇧Tab", "↓  Tab", "Enter", "Esc", "other keys"]);
        assert_eq!(
            hint_text(&chooser_hint()),
            "↑↓ move  Enter put it there  Esc keep"
        );
    }

    #[test]
    fn the_overview_hint_is_the_table_s() {
        assert_eq!(
            hint_text(&overview_hint(false, false)),
            "↑↓ move  Enter go  / search  ? keys  Esc close"
        );
        assert_eq!(
            hint_text(&overview_hint(false, true)),
            "↑↓ move  Enter go  / search  ? hide keys  Esc close"
        );
        assert_eq!(
            hint_text(&overview_hint(true, false)),
            "↑↓ move  Enter go  ⌫ edit  Esc close"
        );
    }
}
