//! The global `<leader>` chords: one table, one state machine.
//!
//! Every tab answers the same chords after the leader (`Space` by
//! default): `f` / `/` search, `c` / `s` cycle chat / terminal, `i`
//! focus chat, `p` the profile picker, `?` help, `1`..`9` a tab,
//! and the leader again opens the tab group: `<leader> <leader> e`
//! Editor, `g` Git, `h` HTTP, `c` Cloud, `n` Notes, `s` Settings, `f`
//! Files ([`TAB_LEADER_TREE`]), `q` quit ([`TAB_GROUP_EXTRA`]); a third
//! leader opens the session switcher (`<leader> <leader> <leader>`,
//! [`GlobalChord::SessionSwitch`]).
//!
//! The shell runs [`Leader`] for every tab that doesn't capture input and
//! for every tab that does but has nothing being typed
//! ([`crate::Tab::allows_leader`]); the editor, which owns the leader in a
//! buffer for its own chord tree, delegates these through
//! [`GlobalChord::of_code`]. So `<leader> f` is search everywhere and a
//! tab's bare `f` stays the tab's.
//!
//! No tab binds a bare `Space` (a guard test in `kludge-core` greps for
//! it): the leader is the only thing `Space` means outside a text field
//! or a vim buffer. Pure, so the whole machine is unit-tested here.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::{SearchMode, TabAction, WhichKeyEntry, WhichKeySheet, sort_key, which_key_rows};

/// The global chords as `(chord, desc)`, the canonical table behind the
/// top-level which-key sheet. A tab with a leader tree of its own (the
/// editor) lists every one of these in it too.
pub const GLOBAL_LEADER_TREE: &[(&str, &str)] = &[
    ("?", "keybinding help"),
    ("/", "search text"),
    ("1-9", "jump to tab"),
    ("c", "cycle chat"),
    ("f", "search files"),
    ("i", "focus chat"),
    ("p", "profile picker"),
    ("s", "cycle terminal"),
];

/// The tab group, `<leader> <leader> <letter>`: `(letter, [ui] tabs
/// name)`. The second leader press shows these on the which-key sheet;
/// the shell brings the tab forward (building it on first use).
pub const TAB_LEADER_TREE: &[(&str, &str)] = &[
    ("c", "cloud"),
    ("e", "editor"),
    ("f", "files"),
    ("g", "git"),
    ("h", "http"),
    ("n", "notes"),
    ("s", "settings"),
];

/// The tab group's rows that are no tab: `q` quits (the shell's bare
/// `q`: the same confirm), so a tab that keeps every bare key (an editor
/// buffer) still has a way out. Kept apart from [`TAB_LEADER_TREE`],
/// which is the letter -> tab map ([`tab_for_arg`], the build's tabs).
pub const TAB_GROUP_EXTRA: &[(&str, &str)] = &[("q", "quit")];

/// The tab a command-line word names (`kl e`, `kludge --tab http`): a
/// letter of [`TAB_LEADER_TREE`] or exactly a tab key, trimmed and
/// ASCII-case-insensitive. Returns the key (`"editor"`, `"http"`, ...).
pub fn tab_for_arg(arg: &str) -> Option<&'static str> {
    let arg = arg.trim();
    TAB_LEADER_TREE
        .iter()
        .find(|(letter, key)| letter.eq_ignore_ascii_case(arg) || key.eq_ignore_ascii_case(arg))
        .map(|(_, key)| *key)
}

/// The first-level sheet's row for the tab group: the leader key again,
/// `+tab`.
pub fn tab_group_entry(leader: char) -> WhichKeyEntry {
    WhichKeyEntry {
        key: leader_label(leader),
        desc: "+tab".into(),
        prefix: true,
    }
}

/// `entries` with the tab group's row added and the order restored.
pub fn with_tab_group(mut entries: Vec<WhichKeyEntry>, leader: char) -> Vec<WhichKeyEntry> {
    entries.push(tab_group_entry(leader));
    entries.sort_by_cached_key(|e| sort_key(&e.key));
    entries
}

/// The tab group's which-key sheet (`<leader> <leader>` pending): the
/// tab letters. The shell's [`Leader::sheet`] adds the third leader (the
/// session switcher), which the editor's own leader does not answer.
pub fn tab_sheet(leader: char, footer: &str) -> WhichKeySheet {
    let l = leader_label(leader);
    let tree: Vec<(&str, &str)> = TAB_LEADER_TREE
        .iter()
        .chain(TAB_GROUP_EXTRA)
        .copied()
        .collect();
    let mut entries = which_key_rows(&tree, &[], &[]);
    entries.sort_by_cached_key(|e| sort_key(&e.key));
    WhichKeySheet {
        level: "leader/leader".into(),
        title: format!("{l} {l}  tab"),
        footer: footer.into(),
        entries,
        pin: false,
    }
}

/// The tab group's row for the third leader: the session switcher.
pub fn session_switch_entry(leader: char) -> WhichKeyEntry {
    WhichKeyEntry {
        key: leader_label(leader),
        desc: "sessions".into(),
        prefix: false,
    }
}

/// One global chord, resolved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlobalChord {
    /// `?` - the keybinding modal.
    Help,
    /// `f` - workspace search, Files mode.
    SearchFiles,
    /// `/` - workspace search, Text mode.
    SearchText,
    /// `c` - cycle the chat pane.
    CycleChat,
    /// `s` - cycle the inline terminal.
    CycleTerminal,
    /// `i` - focus the chat input.
    FocusChat,
    /// `p` - the profile picker. A shifted `P` is not a chord: kludge
    /// binds no capital letters (`docs/plans/no-capital-keybinds.md`).
    ProfilePicker,
    /// `1`..`9` - top-level tab N (0-based here).
    Tab(usize),
    /// `<leader> <leader> <letter>` - the tab with this `[ui] tabs` name
    /// (`"editor"`, `"git"`, ...; [`TAB_LEADER_TREE`]).
    GoTab(&'static str),
    /// `<leader> <leader> <leader>` - the session switcher.
    SessionSwitch,
    /// `<leader> <leader> q` - quit, as the shell's bare `q` (the
    /// confirm; in an edit session `:qa`).
    Quit,
}

impl GlobalChord {
    /// The chord a key completes after the leader, if any. Only plain
    /// keys (Shift allowed, for `?`).
    pub fn of(key: &KeyEvent) -> Option<Self> {
        if !(key.modifiers - KeyModifiers::SHIFT).is_empty() {
            return None;
        }
        Self::of_code(key.code)
    }

    /// [`GlobalChord::of`] by key code alone, for a tab that sees only the
    /// code (the editor's leader handler).
    pub fn of_code(code: KeyCode) -> Option<Self> {
        Some(match code {
            KeyCode::Char('?') => Self::Help,
            KeyCode::Char('f') => Self::SearchFiles,
            KeyCode::Char('/') => Self::SearchText,
            KeyCode::Char('c') => Self::CycleChat,
            KeyCode::Char('s') => Self::CycleTerminal,
            KeyCode::Char('i') => Self::FocusChat,
            KeyCode::Char('p') => Self::ProfilePicker,
            KeyCode::Char(c @ '1'..='9') => Self::Tab(c as usize - '1' as usize),
            _ => return None,
        })
    }

    /// The tab-group chord a key completes after `<leader> <leader>`
    /// ([`TAB_LEADER_TREE`], and `q` quit), by key code.
    pub fn of_tab_code(code: KeyCode) -> Option<Self> {
        let KeyCode::Char(c) = code else { return None };
        if c == 'q' {
            return Some(Self::Quit);
        }
        TAB_LEADER_TREE
            .iter()
            .find(|(k, _)| k.chars().eq(std::iter::once(c)))
            .map(|(_, name)| Self::GoTab(name))
    }

    /// The [`TabAction`] a tab posts for this chord.
    pub fn action(self) -> TabAction {
        match self {
            Self::Help => TabAction::OpenHelp,
            Self::SearchFiles => TabAction::OpenSearch {
                mode: SearchMode::Files,
                query: None,
                root: None,
            },
            Self::SearchText => TabAction::OpenSearch {
                mode: SearchMode::Text,
                query: None,
                root: None,
            },
            Self::CycleChat => TabAction::CycleChat,
            Self::CycleTerminal => TabAction::CycleTerminal,
            Self::FocusChat => TabAction::FocusChat,
            Self::ProfilePicker => TabAction::OpenProfilePicker,
            Self::Tab(n) => TabAction::SwitchTab(n),
            Self::GoTab(name) => TabAction::ActivateTab(name.to_string()),
            Self::SessionSwitch => TabAction::OpenSessionSwitcher,
            Self::Quit => TabAction::RequestQuit,
        }
    }
}

/// What a key means to the [`Leader`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LeaderOutcome {
    /// The leader took the key (armed, re-armed or cancelled); nothing
    /// else sees it.
    Consumed,
    /// A global chord completed.
    Global(GlobalChord),
    /// A typed leader followed by a key that is no chord: hand the tab
    /// the leader keystroke, then this key (the speculative rule).
    Replay(KeyEvent, KeyEvent),
    /// Not the leader's business: handle the key as usual.
    Pass,
}

/// The `<leader>` state machine: armed by the leader key, resolved by the
/// next one. Per session (the shell's `App` holds one).
#[derive(Clone, Debug)]
pub struct Leader {
    key: char,
    pending: bool,
    /// The leader was pressed twice: the tab group
    /// ([`TAB_LEADER_TREE`]) is pending.
    tabs: bool,
    /// Armed by the `keys` action rather than a keystroke: a non-chord
    /// key then drops it instead of replaying a leader never typed.
    synthetic: bool,
}

impl Leader {
    /// A leader on `key` (`[editor] leader`, `' '` by default).
    pub fn new(key: char) -> Self {
        Self {
            key,
            pending: false,
            tabs: false,
            synthetic: false,
        }
    }

    /// The leader key.
    pub fn key(&self) -> char {
        self.key
    }

    /// Change the leader key (a config reload); drops a pending chord.
    pub fn set_key(&mut self, key: char) {
        self.key = key;
        self.cancel();
    }

    /// A chord is pending.
    pub fn is_pending(&self) -> bool {
        self.pending
    }

    /// The pending chord was armed by the `keys` action, not typed.
    pub fn is_synthetic(&self) -> bool {
        self.pending && self.synthetic
    }

    /// Arm without a keystroke (the `keys` action pins the sheet).
    pub fn arm_synthetic(&mut self) {
        self.pending = true;
        self.synthetic = true;
    }

    /// The tab group (`<leader> <leader>`) is pending.
    pub fn tabs_pending(&self) -> bool {
        self.pending && self.tabs
    }

    /// Drop a pending chord.
    pub fn cancel(&mut self) {
        self.pending = false;
        self.tabs = false;
        self.synthetic = false;
    }

    /// Drop a pending chord and return the leader keystroke to replay
    /// when it was typed (a paste arrived mid-chord).
    pub fn take(&mut self) -> Option<KeyEvent> {
        let typed = self.pending && !self.synthetic;
        self.cancel();
        typed.then(|| self.event())
    }

    fn event(&self) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(self.key), KeyModifiers::NONE)
    }

    fn is_leader(&self, key: &KeyEvent) -> bool {
        key.code == KeyCode::Char(self.key) && key.modifiers.is_empty()
    }

    /// Feed one key press. `Esc` cancels a pending chord; the leader
    /// again opens the tab group, and a third press opens the session
    /// switcher.
    pub fn feed(&mut self, key: &KeyEvent) -> LeaderOutcome {
        if !self.pending {
            if self.is_leader(key) {
                self.pending = true;
                self.tabs = false;
                self.synthetic = false;
                return LeaderOutcome::Consumed;
            }
            return LeaderOutcome::Pass;
        }
        let (synthetic, tabs) = (self.synthetic, self.tabs);
        self.cancel();
        if key.code == KeyCode::Esc {
            return LeaderOutcome::Consumed;
        }
        // Back one level: the tab group goes back to the leader's level,
        // the leader's level is cancelled (as `Esc`).
        if key.code == crate::BACK_KEY && key.modifiers.is_empty() {
            if tabs {
                self.pending = true;
                self.synthetic = synthetic;
            }
            return LeaderOutcome::Consumed;
        }
        let chord = if tabs {
            let plain = (key.modifiers - KeyModifiers::SHIFT).is_empty();
            plain.then(|| GlobalChord::of_tab_code(key.code)).flatten()
        } else {
            GlobalChord::of(key)
        };
        if let Some(g) = chord {
            return LeaderOutcome::Global(g);
        }
        if self.is_leader(key) {
            if tabs {
                return LeaderOutcome::Global(GlobalChord::SessionSwitch);
            }
            self.pending = true;
            self.tabs = true;
            self.synthetic = synthetic;
            return LeaderOutcome::Consumed;
        }
        if synthetic {
            LeaderOutcome::Pass
        } else {
            LeaderOutcome::Replay(self.event(), *key)
        }
    }

    /// The which-key sheet of the pending chord: the global chords and
    /// the tab group's row, or the tab group's letters after a second
    /// leader.
    pub fn sheet(&self) -> Option<WhichKeySheet> {
        if !self.pending {
            return None;
        }
        // Typed or pinned (`keys`), a key that is no chord goes to the tab
        // (the shell hands it there, never to its own built-ins).
        let footer = "Esc  cancel | other key  goes to the tab";
        if self.tabs {
            let mut sheet = tab_sheet(self.key, footer);
            sheet.entries.push(session_switch_entry(self.key));
            sheet.entries.sort_by_cached_key(|e| sort_key(&e.key));
            return Some(sheet);
        }
        Some(WhichKeySheet {
            level: "leader".into(),
            title: leader_label(self.key),
            footer: footer.into(),
            entries: with_tab_group(which_key_rows(GLOBAL_LEADER_TREE, &[], &[]), self.key),
            pin: false,
        })
    }
}

/// How the leader key is spelled on a sheet: `Space` reads better than
/// a blank.
pub fn leader_label(leader: char) -> String {
    if leader == ' ' {
        "Space".into()
    } else {
        leader.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_for_arg_takes_a_letter_or_a_key() {
        for (letter, key) in TAB_LEADER_TREE {
            assert_eq!(tab_for_arg(letter), Some(*key), "{letter}");
            assert_eq!(tab_for_arg(key), Some(*key), "{key}");
            assert_eq!(tab_for_arg(&letter.to_ascii_uppercase()), Some(*key));
            assert_eq!(tab_for_arg(&key.to_ascii_uppercase()), Some(*key));
            assert_eq!(tab_for_arg(&format!(" {key} ")), Some(*key), "trimmed");
        }
        assert_eq!(tab_for_arg("HTTP"), Some("http"));
        for bad in ["x", "", " ", "ed", "edit", "explorer", "--list"] {
            assert_eq!(tab_for_arg(bad), None, "{bad:?}");
        }
    }

    fn k(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    fn armed() -> Leader {
        let mut l = Leader::new(' ');
        assert_eq!(l.feed(&k(' ')), LeaderOutcome::Consumed);
        assert!(l.is_pending());
        l
    }

    #[test]
    fn each_chord_yields_its_global() {
        let cases = [
            ('?', GlobalChord::Help),
            ('f', GlobalChord::SearchFiles),
            ('/', GlobalChord::SearchText),
            ('c', GlobalChord::CycleChat),
            ('s', GlobalChord::CycleTerminal),
            ('i', GlobalChord::FocusChat),
            ('p', GlobalChord::ProfilePicker),
        ];
        for (c, want) in cases {
            let mut l = armed();
            assert_eq!(l.feed(&k(c)), LeaderOutcome::Global(want), "<leader> {c}");
            assert!(!l.is_pending(), "<leader> {c} resolves");
        }
        // Shifted spellings (some terminals report `?` with SHIFT).
        let mut l = armed();
        let shifted = KeyEvent::new(KeyCode::Char('?'), KeyModifiers::SHIFT);
        assert_eq!(l.feed(&shifted), LeaderOutcome::Global(GlobalChord::Help));
    }

    #[test]
    fn p_opens_the_picker() {
        assert!(matches!(
            GlobalChord::of_code(KeyCode::Char('p')).map(GlobalChord::action),
            Some(TabAction::OpenProfilePicker)
        ));
    }

    /// kludge binds no capital letters: `<leader> P` was a second
    /// spelling of the picker and is gone, so a shifted `P` replays the
    /// leader like any other non-chord key.
    #[test]
    fn shifted_p_is_not_a_chord() {
        assert_eq!(GlobalChord::of_code(KeyCode::Char('P')), None);
        let shifted = KeyEvent::new(KeyCode::Char('P'), KeyModifiers::SHIFT);
        assert_eq!(GlobalChord::of(&shifted), None);
        let mut l = armed();
        assert_eq!(l.feed(&shifted), LeaderOutcome::Replay(k(' '), shifted));
        assert!(!GLOBAL_LEADER_TREE.iter().any(|(c, _)| *c == "P"));
    }

    #[test]
    fn digits_map_to_tabs() {
        for (i, c) in ('1'..='9').enumerate() {
            let mut l = armed();
            assert_eq!(l.feed(&k(c)), LeaderOutcome::Global(GlobalChord::Tab(i)));
        }
        let mut l = armed();
        assert!(
            matches!(l.feed(&k('0')), LeaderOutcome::Replay(..)),
            "0 is no tab"
        );
        assert!(matches!(
            GlobalChord::Tab(2).action(),
            TabAction::SwitchTab(2)
        ));
    }

    #[test]
    fn a_non_chord_key_replays_the_leader_then_the_key() {
        let mut l = armed();
        assert_eq!(l.feed(&k('j')), LeaderOutcome::Replay(k(' '), k('j')));
        assert!(!l.is_pending());
        // Not pending: everything passes, the chord keys included.
        assert_eq!(l.feed(&k('f')), LeaderOutcome::Pass);
        assert_eq!(l.feed(&k('j')), LeaderOutcome::Pass);
    }

    #[test]
    fn esc_cancels_and_the_leader_twice_opens_the_tab_group() {
        let mut l = armed();
        assert_eq!(
            l.feed(&KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            LeaderOutcome::Consumed
        );
        assert!(!l.is_pending());
        let mut l = armed();
        assert_eq!(l.feed(&k(' ')), LeaderOutcome::Consumed);
        assert!(l.tabs_pending());
        // `c` in the tab group is Cloud, not the chat cycle.
        assert_eq!(
            l.feed(&k('c')),
            LeaderOutcome::Global(GlobalChord::GoTab("cloud"))
        );
        assert!(!l.is_pending());
        // A third leader opens the session switcher; Esc cancels the group.
        let mut l = armed();
        l.feed(&k(' '));
        assert_eq!(
            l.feed(&k(' ')),
            LeaderOutcome::Global(GlobalChord::SessionSwitch)
        );
        assert!(!l.is_pending());
        assert!(matches!(
            GlobalChord::SessionSwitch.action(),
            TabAction::OpenSessionSwitcher
        ));
        let mut l = armed();
        l.feed(&k(' '));
        assert_eq!(
            l.feed(&KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            LeaderOutcome::Consumed
        );
        assert!(!l.is_pending());
    }

    #[test]
    fn the_tab_group_letters_go_to_their_tabs() {
        let cases = [
            ('e', "editor"),
            ('g', "git"),
            ('h', "http"),
            ('c', "cloud"),
            ('n', "notes"),
            ('s', "settings"),
            ('f', "files"),
        ];
        for (c, name) in cases {
            let mut l = armed();
            l.feed(&k(' '));
            assert_eq!(
                l.feed(&k(c)),
                LeaderOutcome::Global(GlobalChord::GoTab(name)),
                "{c}"
            );
            assert!(matches!(
                GlobalChord::GoTab(name).action(),
                TabAction::ActivateTab(n) if n == name
            ));
        }
        // Another key in the group is the speculative replay, as at the
        // first level; a digit is no tab-group chord.
        let mut l = armed();
        l.feed(&k(' '));
        assert_eq!(l.feed(&k('j')), LeaderOutcome::Replay(k(' '), k('j')));
        let mut l = armed();
        l.feed(&k(' '));
        assert!(matches!(l.feed(&k('1')), LeaderOutcome::Replay(..)));
        assert_eq!(GlobalChord::of_tab_code(KeyCode::Char('x')), None);
    }

    #[test]
    fn the_second_leader_shows_the_tab_sheet() {
        let mut l = armed();
        let top = l.sheet().unwrap();
        let group = top
            .entries
            .iter()
            .find(|e| e.key == "Space")
            .expect("group row");
        assert!(group.prefix && group.desc == "+tab", "{group:?}");
        l.feed(&k(' '));
        let sheet = l.sheet().unwrap();
        assert_eq!(sheet.level, "leader/leader");
        let keys: Vec<&str> = sheet.entries.iter().map(|e| e.key.as_str()).collect();
        for k in ["c", "e", "f", "g", "h", "n", "q", "s", "Space"] {
            assert!(keys.contains(&k), "{k}: {keys:?}");
        }
        assert_eq!(keys.len(), 9);
        let quit = sheet.entries.iter().find(|e| e.key == "q").unwrap();
        assert_eq!((quit.desc.as_str(), quit.prefix), ("quit", false));
        let third = sheet.entries.iter().find(|e| e.key == "Space").unwrap();
        assert_eq!(third.desc, "sessions");
        let desc: Vec<&str> = sheet.entries.iter().map(|e| e.desc.as_str()).collect();
        assert!(
            desc.contains(&"editor") && desc.contains(&"files"),
            "{desc:?}"
        );
    }

    /// `<leader> <leader> q` quits (the shell's `q`), from the state
    /// machine and by key code (the editor's delegation); `q` is no tab,
    /// a shifted `Q` no chord, and a single leader's `q` replays.
    #[test]
    fn leader_leader_q_is_quit() {
        let mut l = armed();
        assert_eq!(l.feed(&k(' ')), LeaderOutcome::Consumed);
        assert_eq!(l.feed(&k('q')), LeaderOutcome::Global(GlobalChord::Quit));
        assert!(!l.is_pending());
        assert_eq!(
            GlobalChord::of_tab_code(KeyCode::Char('q')),
            Some(GlobalChord::Quit)
        );
        assert!(matches!(GlobalChord::Quit.action(), TabAction::RequestQuit));
        assert_eq!(tab_for_arg("q"), None, "q names no tab");
        assert!(!TAB_LEADER_TREE.iter().any(|(c, _)| *c == "q"));
        // `<leader> q` is no global chord: the speculative replay.
        let mut l = armed();
        assert_eq!(l.feed(&k('q')), LeaderOutcome::Replay(k(' '), k('q')));
        // No capital: `Q` in the group replays too.
        let mut l = armed();
        l.feed(&k(' '));
        let shifted = KeyEvent::new(KeyCode::Char('Q'), KeyModifiers::SHIFT);
        assert_eq!(l.feed(&shifted), LeaderOutcome::Replay(k(' '), shifted));
        // The editor's own sheet (`tab_sheet`) lists it too.
        let sheet = tab_sheet(' ', "");
        assert!(
            sheet
                .entries
                .iter()
                .any(|e| e.key == "q" && e.desc == "quit")
        );
    }

    #[test]
    fn a_modified_key_is_neither_the_leader_nor_a_chord() {
        let mut l = Leader::new(' ');
        let ctrl_space = KeyEvent::new(KeyCode::Char(' '), KeyModifiers::CONTROL);
        assert_eq!(l.feed(&ctrl_space), LeaderOutcome::Pass);
        let mut l = armed();
        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(l.feed(&ctrl_c), LeaderOutcome::Replay(k(' '), ctrl_c));
    }

    #[test]
    fn a_synthetic_leader_drops_instead_of_replaying() {
        let mut l = Leader::new(' ');
        l.arm_synthetic();
        assert!(l.is_synthetic());
        assert_eq!(l.feed(&k('j')), LeaderOutcome::Pass);
        l.arm_synthetic();
        assert_eq!(
            l.feed(&k('c')),
            LeaderOutcome::Global(GlobalChord::CycleChat)
        );
        l.arm_synthetic();
        assert_eq!(l.feed(&k(' ')), LeaderOutcome::Consumed);
        assert_eq!(
            l.feed(&k('j')),
            LeaderOutcome::Pass,
            "still synthetic in the group"
        );
        l.arm_synthetic();
        assert_eq!(l.take(), None, "nothing typed, nothing to replay");
        let mut l = armed();
        assert_eq!(l.take(), Some(k(' ')));
        assert!(!l.is_pending());
    }

    #[test]
    fn another_leader_key_works_too() {
        let mut l = Leader::new(',');
        assert_eq!(l.feed(&k(' ')), LeaderOutcome::Pass);
        assert_eq!(l.feed(&k(',')), LeaderOutcome::Consumed);
        assert_eq!(
            l.feed(&k('f')),
            LeaderOutcome::Global(GlobalChord::SearchFiles)
        );
        assert_eq!(leader_label(','), ",");
        assert_eq!(leader_label(' '), "Space");
    }

    #[test]
    fn the_sheet_lists_every_chord() {
        assert!(Leader::new(' ').sheet().is_none());
        let sheet = armed().sheet().expect("pending");
        assert_eq!(sheet.level, "leader");
        assert_eq!(sheet.title, "Space");
        let keys: Vec<&str> = sheet.entries.iter().map(|e| e.key.as_str()).collect();
        for (chord, _) in GLOBAL_LEADER_TREE {
            assert!(keys.contains(chord), "{chord} missing from {keys:?}");
        }
        // Every row resolves to a chord, and every chord key has a row.
        for c in "?/cfisp123456789".chars() {
            assert!(GlobalChord::of_code(KeyCode::Char(c)).is_some(), "{c}");
        }
        // The one prefix row is the tab group.
        let prefixes: Vec<&str> = sheet
            .entries
            .iter()
            .filter(|e| e.prefix)
            .map(|e| e.key.as_str())
            .collect();
        assert_eq!(prefixes, ["Space"]);
    }

    /// Backspace goes back one level: the tab group to the leader's
    /// level, the leader's level out (as `Esc`). Nothing is replayed.
    #[test]
    fn backspace_goes_back_one_level() {
        let bs = KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE);
        let mut l = armed();
        assert_eq!(l.feed(&k(' ')), LeaderOutcome::Consumed);
        assert!(l.tabs_pending());
        assert_eq!(l.feed(&bs), LeaderOutcome::Consumed);
        assert!(l.is_pending() && !l.tabs_pending(), "back at the leader");
        assert_eq!(l.sheet().map(|s| s.level).as_deref(), Some("leader"));
        // ... and its chords still work from there.
        assert_eq!(
            l.feed(&k('f')),
            LeaderOutcome::Global(GlobalChord::SearchFiles)
        );
        let mut l = armed();
        assert_eq!(l.feed(&bs), LeaderOutcome::Consumed);
        assert!(!l.is_pending(), "the top level cancels");
        // A synthetic (pinned) tab group stays synthetic on the way back.
        let mut l = Leader::new(' ');
        l.arm_synthetic();
        l.feed(&k(' '));
        l.feed(&bs);
        assert!(l.is_synthetic());
        // Backspace is no chord at either level.
        assert!(
            !GLOBAL_LEADER_TREE
                .iter()
                .chain(TAB_LEADER_TREE)
                .chain(TAB_GROUP_EXTRA)
                .any(|(c, _)| *c == "Backspace" || *c == "Right" || *c == "Left")
        );
    }

    /// Both shell levels are one line at every width, nothing dropped,
    /// every child on a page, the tail present.
    #[test]
    fn both_shell_levels_are_one_line() {
        let mut l = armed();
        let top = l.sheet().unwrap();
        l.feed(&k(' '));
        let group = l.sheet().unwrap();
        for sheet in [&top, &group] {
            for w in [40, 60, 80, 120, 200] {
                crate::check_sheet_line(sheet, w).unwrap_or_else(|e| panic!("{e}"));
            }
        }
        let line = crate::sheet_line(&top, 200, 0);
        assert!(line.line.text.ends_with("? keys"), "{}", line.line.text);
        let line = crate::sheet_line(&group, 200, 0);
        assert!(line.line.text.ends_with("F1 keys"), "{}", line.line.text);
    }
}
