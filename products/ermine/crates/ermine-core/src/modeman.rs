//! Mode manager: which keyboard mode a window is in and which parser handles its keys.
//!
//! Port of qutebrowser's `modeman.py`. Pure state machine: the shell feeds key events in and
//! gets back whether to swallow the key plus a list of events (mode changes, commands to run).

use crate::keyparser::{ForwardUnboundKeys, InputConfig, KeyParser, ParserEvent, ParserKind};
use crate::keys::{Key, KeyEvent, KeySequence, Modifiers, SequenceMatch};
use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum KeyMode {
    Normal,
    Hint,
    Command,
    Yesno,
    Prompt,
    Insert,
    Passthrough,
    Caret,
    SetMark,
    JumpMark,
    RecordMacro,
    RunMacro,
}

impl KeyMode {
    pub const ALL: [KeyMode; 12] = [
        KeyMode::Normal,
        KeyMode::Hint,
        KeyMode::Command,
        KeyMode::Yesno,
        KeyMode::Prompt,
        KeyMode::Insert,
        KeyMode::Passthrough,
        KeyMode::Caret,
        KeyMode::SetMark,
        KeyMode::JumpMark,
        KeyMode::RecordMacro,
        KeyMode::RunMacro,
    ];

    /// Config name, as used in `bindings.commands` and `:mode-enter`.
    pub fn name(self) -> &'static str {
        match self {
            KeyMode::Normal => "normal",
            KeyMode::Hint => "hint",
            KeyMode::Command => "command",
            KeyMode::Yesno => "yesno",
            KeyMode::Prompt => "prompt",
            KeyMode::Insert => "insert",
            KeyMode::Passthrough => "passthrough",
            KeyMode::Caret => "caret",
            KeyMode::SetMark => "set_mark",
            KeyMode::JumpMark => "jump_mark",
            KeyMode::RecordMacro => "record_macro",
            KeyMode::RunMacro => "run_macro",
        }
    }

    pub fn from_name(name: &str) -> Option<KeyMode> {
        KeyMode::ALL.into_iter().find(|m| m.name() == name)
    }

    pub fn is_input_mode(self) -> bool {
        matches!(self, KeyMode::Insert | KeyMode::Passthrough)
    }

    pub fn is_prompt_mode(self) -> bool {
        matches!(self, KeyMode::Prompt | KeyMode::Yesno)
    }

    /// Modes that `:mode-enter` refuses.
    pub fn can_enter_manually(self) -> bool {
        !matches!(
            self,
            KeyMode::Hint | KeyMode::Command | KeyMode::Yesno | KeyMode::Prompt
        )
    }
}

impl fmt::Display for KeyMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModeEvent {
    Entered(KeyMode),
    Left {
        mode: KeyMode,
        new_mode: KeyMode,
    },
    KeystringUpdated {
        mode: KeyMode,
        keystring: String,
    },
    Execute {
        command: String,
        count: Option<usize>,
    },
    RegisterKey {
        mode: KeyMode,
        key: String,
    },
    /// Hint mode: filter the hints by element text (number mode).
    HintFilter(String),
    /// The keyhint sheet: `Some(prefix)` opens it (or updates it, once open) for the
    /// current mode's pending sequence; `None` closes it. It opens only after the sequence
    /// stayed pending for `keyhint.delay`, so a chord typed at speed never shows it.
    KeyHint(Option<KeySequence>),
    Error(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModeError {
    NotInMode { wanted: KeyMode, current: KeyMode },
    NoSuchMode(String),
    CannotEnterManually(KeyMode),
    CannotLeaveNormal,
}

impl fmt::Display for ModeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ModeError::NotInMode { wanted, current } => {
                write!(f, "Not in mode {wanted} (current: {current})!")
            }
            ModeError::NoSuchMode(m) => write!(f, "Mode {m} does not exist!"),
            ModeError::CannotEnterManually(m) => write!(f, "Mode {m} can't be entered manually!"),
            ModeError::CannotLeaveNormal => write!(f, "Can't leave normal mode!"),
        }
    }
}

impl std::error::Error for ModeError {}

/// The keys a focused text field selects with when Shift is held (`field_keeps`).
pub const FIELD_SELECTION_KEYS: [Key; 4] = [Key::LEFT, Key::RIGHT, Key::UP, Key::DOWN];

/// Passed presses whose releases are remembered at most (a keyboard has fewer keys).
const MAX_PENDING_RELEASES: usize = 256;

/// Per-window keyboard mode state.
pub struct ModeManager {
    pub mode: KeyMode,
    prev_mode: KeyMode,
    parsers: BTreeMap<KeyMode, KeyParser>,
    config: InputConfig,
    /// Key presses that were passed through, so the matching release passes too (at most
    /// `MAX_PENDING_RELEASES`).
    release_events_to_pass: HashSet<(u32, String)>,
    events: Vec<ModeEvent>,
    /// When the keyhint sheet opens if no further key arrives (armed by a partial match).
    keyhint_deadline: Option<Instant>,
    /// The sheet is open: further keys update it instead of re-arming the clock.
    keyhint_shown: bool,
    /// The key being handled came while a text field had the focus (Chromium's
    /// `focus_on_editable_field`; the shell sets it per page key): `field_keeps`.
    editable_focused: bool,
}

impl ModeManager {
    /// Build the manager with qutebrowser's standard parser set.
    pub fn new(config: InputConfig) -> Self {
        let mut parsers = BTreeMap::new();
        let mut add = |mode: KeyMode, kind: ParserKind, passthrough: bool, supports_count: bool| {
            let mut p = KeyParser::new(mode.name(), kind, passthrough, supports_count);
            p.read_config(&config);
            parsers.insert(mode, p);
        };
        add(KeyMode::Normal, ParserKind::Normal, false, true);
        add(KeyMode::Hint, ParserKind::Hint, false, false);
        add(KeyMode::Insert, ParserKind::Command, true, false);
        add(KeyMode::Passthrough, ParserKind::Command, true, false);
        add(KeyMode::Command, ParserKind::Command, true, false);
        add(KeyMode::Prompt, ParserKind::Command, true, false);
        add(KeyMode::Yesno, ParserKind::Command, false, false);
        add(KeyMode::Caret, ParserKind::Command, true, true);
        for m in [
            KeyMode::SetMark,
            KeyMode::JumpMark,
            KeyMode::RecordMacro,
            KeyMode::RunMacro,
        ] {
            add(
                m,
                ParserKind::Register {
                    register_mode: m.name().into(),
                },
                false,
                false,
            );
        }
        Self {
            mode: KeyMode::Normal,
            prev_mode: KeyMode::Normal,
            parsers,
            config,
            release_events_to_pass: HashSet::new(),
            events: Vec::new(),
            keyhint_deadline: None,
            keyhint_shown: false,
            editable_focused: false,
        }
    }

    /// Whether the keys that follow come while a text field has the focus (the shell sets
    /// it from each page key event and clears it after).
    pub fn set_editable_focused(&mut self, focused: bool) {
        self.editable_focused = focused;
    }

    pub fn config(&self) -> &InputConfig {
        &self.config
    }

    /// Replace the input config (bindings changed).
    pub fn set_config(&mut self, config: InputConfig) {
        self.config = config;
        for p in self.parsers.values_mut() {
            p.read_config(&self.config);
        }
    }

    pub fn parser(&self, mode: KeyMode) -> &KeyParser {
        &self.parsers[&mode]
    }

    pub fn parser_mut(&mut self, mode: KeyMode) -> &mut KeyParser {
        self.parsers.get_mut(&mode).expect("parser for every mode")
    }

    pub fn take_events(&mut self) -> Vec<ModeEvent> {
        std::mem::take(&mut self.events)
    }

    fn collect_parser_events(&mut self, mode: KeyMode) {
        let parser_events = self.parser_mut(mode).take_events();
        for ev in parser_events {
            match ev {
                ParserEvent::Execute { command, count } => {
                    self.events.push(ModeEvent::Execute { command, count })
                }
                ParserEvent::KeystringUpdated(keystring) => self
                    .events
                    .push(ModeEvent::KeystringUpdated { mode, keystring }),
                ParserEvent::RequestLeave {
                    mode,
                    reason,
                    maybe,
                } => {
                    if let Some(m) = KeyMode::from_name(&mode)
                        && let Err(e) = self.leave(m, &reason, maybe)
                    {
                        self.events.push(ModeEvent::Error(e.to_string()));
                    }
                }
                ParserEvent::RegisterKey { mode, key } => {
                    if let Some(m) = KeyMode::from_name(&mode) {
                        self.events.push(ModeEvent::RegisterKey { mode: m, key });
                    }
                }
                ParserEvent::HintFilter(f) => self.events.push(ModeEvent::HintFilter(f)),
                ParserEvent::Error(e) => self.events.push(ModeEvent::Error(e)),
            }
        }
    }

    /// Handle a key press. Returns `true` if the key must be swallowed (not sent to the page).
    pub fn handle_keypress(&mut self, ev: &KeyEvent, dry_run: bool, now: Instant) -> bool {
        let mode = self.mode;
        if Self::field_keeps(mode, ev, self.editable_focused) {
            // Not even to the parser: the binding must not run, a pending sequence stays.
            if !dry_run {
                self.pass_release(ev);
            }
            return false;
        }
        let (m, passthrough) = {
            let config = &self.config;
            let parser = self.parsers.get_mut(&mode).expect("parser for every mode");
            (parser.handle(ev, dry_run, now, config), parser.passthrough)
        };
        let is_non_alnum = KeyParser::is_non_alnum(ev);
        let filter_this = if Self::escape_reaches_page(mode, ev) {
            false
        } else if m != SequenceMatch::NoMatch {
            true
        } else {
            !(passthrough
                || self.config.forward_unbound_keys == ForwardUnboundKeys::All
                || (self.config.forward_unbound_keys == ForwardUnboundKeys::Auto && is_non_alnum))
        };
        if !filter_this && !dry_run {
            self.pass_release(ev);
        }
        if mode != KeyMode::Insert {
            tracing::debug!(
                "match: {m:?}, forward_unbound_keys: {:?}, passthrough: {passthrough}, is_non_alnum: {is_non_alnum}, dry_run: {dry_run} --> filter: {filter_this}",
                self.config.forward_unbound_keys
            );
        }
        if !dry_run {
            self.collect_parser_events(mode);
            if !ev.info().is_modifier_key() {
                self.keyhint_after_key(now);
            }
        }
        filter_this
    }

    /// Ermine: a bare `<Escape>` in normal and insert mode runs its binding (normal:
    /// `clear-keychain ;; search ;; fullscreen --leave ;; download-bar-toggle --hide`,
    /// insert: `mode-leave`) and also reaches the page, as the real key event, as it does
    /// in Chrome: dropdowns, popovers and menus close on Escape keydown, and a consumed
    /// Escape left them open. In insert
    /// mode that was the menu around a focused search field (since 1.14.1; before, the
    /// field never saw the Escape, as in qutebrowser, and the menu took a second one). The
    /// binding runs first, so the mode is left whatever the page does with the key.
    /// `<Ctrl-[>` (mapped to `<Escape>`) still leaves insert mode unseen. Every other mode
    /// keeps its Escape.
    pub fn escape_reaches_page(mode: KeyMode, ev: &KeyEvent) -> bool {
        matches!(mode, KeyMode::Normal | KeyMode::Insert)
            && ev.key == Key::ESCAPE
            && ev.modifiers == Modifiers::NONE
    }

    /// Ermine: Shift+arrow in normal mode goes to the page, whatever it is bound to, while
    /// a text field has the focus: it extends the selection there. Normal mode keeps its
    /// bindings in a field a page focused by itself (insert mode is entered from the
    /// page's focus signals, not from a key), so without this rule the default
    /// `<Shift-Down>` (`link-select next`) would take the selection keys from every
    /// auto-focused search box. Only Shift alone: Cmd/Ctrl/Alt+Shift+arrow are ordinary
    /// keys. Insert and passthrough mode forward unbound keys anyway. The keypad flag
    /// (which macOS sets on arrow keys) and the layout switch do not count, as for
    /// bindings (`KeySequence::strip_modifiers`).
    pub fn field_keeps(mode: KeyMode, ev: &KeyEvent, editable_focused: bool) -> bool {
        let modifiers = ev
            .modifiers
            .without(Modifiers::KEYPAD)
            .without(Modifiers::GROUP_SWITCH);
        editable_focused
            && mode == KeyMode::Normal
            && modifiers == Modifiers::SHIFT
            && FIELD_SELECTION_KEYS.contains(&ev.key)
    }

    // --- keyhint clock ------------------------------------------------------------------------

    /// The current mode's pending sequence, if the keyhint sheet may describe it (hint mode
    /// labels its own keys).
    fn keyhint_pending(&self) -> Option<KeySequence> {
        if self.mode == KeyMode::Hint {
            return None;
        }
        let seq = self.parser(self.mode).sequence();
        (!seq.is_empty()).then(|| seq.clone())
    }

    /// A key was handled: an open sheet follows the sequence (or closes once it resolved);
    /// a closed one restarts its clock while a sequence is pending.
    fn keyhint_after_key(&mut self, now: Instant) {
        match self.keyhint_pending() {
            None => self.keyhint_close(),
            Some(seq) if self.keyhint_shown => self.events.push(ModeEvent::KeyHint(Some(seq))),
            Some(seq) if self.config.keyhint_delay == 0 => {
                self.keyhint_deadline = None;
                self.keyhint_shown = true;
                self.events.push(ModeEvent::KeyHint(Some(seq)));
            }
            Some(_) => {
                self.keyhint_deadline =
                    Some(now + Duration::from_millis(self.config.keyhint_delay));
            }
        }
    }

    /// Disarm the clock and close the sheet if it is open.
    fn keyhint_close(&mut self) {
        self.keyhint_deadline = None;
        if std::mem::take(&mut self.keyhint_shown) {
            self.events.push(ModeEvent::KeyHint(None));
        }
    }

    /// The clock ran out (or the sequence was cleared by the partial timeout).
    fn keyhint_tick(&mut self, now: Instant) {
        match self.keyhint_pending() {
            None => self.keyhint_close(),
            Some(seq) => {
                if self.keyhint_deadline.is_some_and(|t| t <= now) {
                    self.keyhint_deadline = None;
                    self.keyhint_shown = true;
                    self.events.push(ModeEvent::KeyHint(Some(seq)));
                }
            }
        }
    }

    /// Handle a key release: passed through only if the matching press was.
    /// Remember that the release of `ev` passes too. A release that never comes (the
    /// window lost the focus, Shift let go first) would leave its press here for good:
    /// past `MAX_PENDING_RELEASES` the set starts over (at worst one release goes the
    /// other way).
    fn pass_release(&mut self, ev: &KeyEvent) {
        if self.release_events_to_pass.len() >= MAX_PENDING_RELEASES {
            self.release_events_to_pass.clear();
        }
        self.release_events_to_pass
            .insert((ev.key.0, ev.text.clone()));
    }

    /// Presses whose releases are still expected (`ermine://version`, tests).
    pub fn pending_releases(&self) -> usize {
        self.release_events_to_pass.len()
    }

    pub fn handle_keyrelease(&mut self, ev: &KeyEvent) -> bool {
        !self
            .release_events_to_pass
            .remove(&(ev.key.0, ev.text.clone()))
    }

    /// Earliest parser timer deadline (partial-match timeout, inhibition).
    pub fn next_deadline(&self) -> Option<Instant> {
        self.parsers
            .values()
            .filter_map(KeyParser::next_deadline)
            .chain(self.keyhint_deadline)
            .min()
    }

    /// Expire parser timers. Call when `next_deadline` is reached.
    pub fn tick(&mut self, now: Instant) {
        for mode in KeyMode::ALL {
            self.parser_mut(mode).tick(now);
            self.collect_parser_events(mode);
        }
        self.keyhint_tick(now);
    }

    pub fn enter(&mut self, mode: KeyMode, reason: &str, only_if_normal: bool) {
        if mode == KeyMode::Normal {
            // Entering normal mode means leaving the current one.
            let _ = self.leave(self.mode, &format!("enter normal: {reason}"), false);
            return;
        }
        tracing::debug!("entering mode {mode} (reason: {reason})");
        if self.mode == mode || (self.mode.is_prompt_mode() && mode.is_prompt_mode()) {
            tracing::debug!("ignoring request as we're in mode {} already", self.mode);
            return;
        }
        if self.mode != KeyMode::Normal {
            if only_if_normal {
                tracing::debug!(
                    "ignoring request as we're in mode {} and only_if_normal is set",
                    self.mode
                );
                return;
            }
            tracing::debug!("overriding mode {}", self.mode);
            self.events.push(ModeEvent::Left {
                mode: self.mode,
                new_mode: mode,
            });
        }
        self.prev_mode = if mode.is_prompt_mode() && self.mode.is_input_mode() {
            self.mode
        } else {
            KeyMode::Normal
        };
        self.keyhint_close();
        self.mode = mode;
        self.events.push(ModeEvent::Entered(mode));
    }

    /// `:mode-enter <mode>`.
    pub fn mode_enter(&mut self, name: &str) -> Result<(), ModeError> {
        let mode =
            KeyMode::from_name(name).ok_or_else(|| ModeError::NoSuchMode(name.to_string()))?;
        if !mode.can_enter_manually() {
            return Err(ModeError::CannotEnterManually(mode));
        }
        self.enter(mode, "command", false);
        Ok(())
    }

    pub fn leave(&mut self, mode: KeyMode, reason: &str, maybe: bool) -> Result<(), ModeError> {
        if self.mode != mode {
            if maybe {
                tracing::debug!(
                    "ignoring leave request for {mode} (reason {reason}) as we're in mode {}",
                    self.mode
                );
                return Ok(());
            }
            return Err(ModeError::NotInMode {
                wanted: mode,
                current: self.mode,
            });
        }
        tracing::debug!("leaving mode {mode} (reason: {reason})");
        // Leaving a mode implies clearing the keychain (qutebrowser #1805).
        self.clear_keychain();
        self.keyhint_close();
        self.mode = KeyMode::Normal;
        self.events.push(ModeEvent::Left {
            mode,
            new_mode: KeyMode::Normal,
        });
        if mode.is_prompt_mode() {
            let prev = self.prev_mode;
            self.enter(prev, &format!("restore mode before {mode}"), false);
        }
        Ok(())
    }

    /// `:mode-leave`.
    pub fn mode_leave(&mut self) -> Result<(), ModeError> {
        if self.mode == KeyMode::Normal {
            return Err(ModeError::CannotLeaveNormal);
        }
        self.leave(self.mode, "leave current", false)
    }

    /// `:clear-keychain`.
    pub fn clear_keychain(&mut self) {
        let mode = self.mode;
        self.parser_mut(mode).clear_keystring();
        self.collect_parser_events(mode);
        self.keyhint_close();
    }

    /// Hint mode: bind the current hint strings (`HintKeyParser.update_bindings`).
    pub fn set_hint_strings(
        &mut self,
        strings: &[String],
        preserve_filter: bool,
        number_mode: bool,
    ) {
        let config = self.config.clone();
        self.parser_mut(KeyMode::Hint).set_hint_strings(
            strings,
            preserve_filter,
            number_mode,
            &config,
        );
        self.collect_parser_events(KeyMode::Hint);
    }

    /// Inhibit normal mode for `timeout` (used after leaving insert mode, `input.insert_mode.auto_leave`).
    pub fn inhibit_normal(&mut self, timeout: Duration, now: Instant) {
        self.parser_mut(KeyMode::Normal)
            .set_inhibited_timeout(timeout, now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keyparser::key_event;
    use crate::keys::Platform;

    fn seq(s: &str) -> KeySequence {
        KeySequence::parse(s).unwrap()
    }

    fn config() -> InputConfig {
        let mut cfg = InputConfig {
            platform: Platform::Other,
            ..Default::default()
        };
        cfg.bindings.insert(
            "normal".into(),
            [
                ("a", "message-info a"),
                ("ba", "message-info ba"),
                ("<Escape>", "clear-keychain"),
            ]
            .into_iter()
            .map(|(k, v)| (seq(k), v.to_string()))
            .collect(),
        );
        cfg.bindings.insert(
            "insert".into(),
            [(seq("<Escape>"), "mode-leave".to_string())]
                .into_iter()
                .collect(),
        );
        cfg.bindings.insert(
            "prompt".into(),
            [(seq("<Escape>"), "mode-leave".to_string())]
                .into_iter()
                .collect(),
        );
        cfg
    }

    const A: Key = Key(0x41);
    const B: Key = Key(0x42);
    const X: Key = Key(0x58);
    const NONE: Modifiers = Modifiers::NONE;

    /// Events other than keystring updates (which mirror qutebrowser's chatty signal).
    fn significant(mm: &mut ModeManager) -> Vec<ModeEvent> {
        mm.take_events()
            .into_iter()
            .filter(|e| !matches!(e, ModeEvent::KeystringUpdated { .. }))
            .collect()
    }

    #[test]
    fn bound_key_is_filtered_and_executed() {
        let mut mm = ModeManager::new(config());
        assert!(mm.handle_keypress(&key_event(A, NONE), false, Instant::now()));
        assert_eq!(
            significant(&mut mm),
            vec![ModeEvent::Execute {
                command: "message-info a".into(),
                count: None
            }]
        );
    }

    #[test]
    fn unbound_keys_follow_forward_setting() {
        let mut mm = ModeManager::new(config());
        // auto: alphanumeric unbound keys are swallowed, others forwarded.
        assert!(mm.handle_keypress(&key_event(X, NONE), false, Instant::now()));
        assert!(!mm.handle_keypress(&key_event(X, Modifiers::CTRL), false, Instant::now()));
        assert!(!mm.handle_keypress(&key_event(Key::LEFT, NONE), false, Instant::now()));
        // The matching release is forwarded exactly once.
        assert!(!mm.handle_keyrelease(&key_event(Key::LEFT, NONE)));
        assert!(mm.handle_keyrelease(&key_event(Key::LEFT, NONE)));

        let mut cfg = config();
        cfg.forward_unbound_keys = ForwardUnboundKeys::All;
        let mut mm = ModeManager::new(cfg);
        assert!(!mm.handle_keypress(&key_event(X, NONE), false, Instant::now()));

        let mut cfg = config();
        cfg.forward_unbound_keys = ForwardUnboundKeys::None;
        let mut mm = ModeManager::new(cfg);
        assert!(mm.handle_keypress(&key_event(Key::LEFT, NONE), false, Instant::now()));
    }

    /// Passed presses whose releases never come do not pile up.
    #[test]
    fn lost_releases_are_bounded() {
        let mut mm = ModeManager::new(config());
        for i in 0..5000u32 {
            let mut ev = key_event(Key::LEFT, Modifiers::CTRL);
            ev.text = format!("t{i}");
            mm.handle_keypress(&ev, false, Instant::now());
        }
        assert!(mm.pending_releases() <= MAX_PENDING_RELEASES);
        assert!(mm.pending_releases() > 0);
    }

    #[test]
    fn normal_mode_escape_runs_its_binding_and_reaches_the_page() {
        let mut mm = ModeManager::new(config());
        assert!(!mm.handle_keypress(&key_event(Key::ESCAPE, NONE), false, Instant::now()));
        assert_eq!(
            significant(&mut mm),
            vec![ModeEvent::Execute {
                command: "clear-keychain".into(),
                count: None
            }]
        );
        // Its release goes to the page too, once.
        assert!(!mm.handle_keyrelease(&key_event(Key::ESCAPE, NONE)));
        assert!(mm.handle_keyrelease(&key_event(Key::ESCAPE, NONE)));
        // With a pending keychain it still clears it and still reaches the page.
        assert!(mm.handle_keypress(&key_event(B, NONE), false, Instant::now()));
        assert!(!mm.handle_keypress(&key_event(Key::ESCAPE, NONE), false, Instant::now()));
        assert_eq!(mm.parser(KeyMode::Normal).sequence().len(), 0);
        // A modified Escape is an ordinary key.
        let shift = key_event(Key::ESCAPE, Modifiers::SHIFT);
        assert!(!ModeManager::escape_reaches_page(KeyMode::Normal, &shift));
        // Prompt mode keeps it: it leaves the mode, the page never sees it.
        mm.enter(KeyMode::Prompt, "test", false);
        assert!(mm.handle_keypress(&key_event(Key::ESCAPE, NONE), false, Instant::now()));
        for mode in KeyMode::ALL {
            let esc = key_event(Key::ESCAPE, NONE);
            assert_eq!(
                ModeManager::escape_reaches_page(mode, &esc),
                matches!(mode, KeyMode::Normal | KeyMode::Insert),
                "{mode}"
            );
        }
    }

    /// 1.14.1: insert mode's Escape leaves the mode and reaches the page too, so the menu
    /// of a focused search field closes on the one Escape; `<Ctrl-[>`, mapped to
    /// `<Escape>`, leaves the mode without the page seeing a key.
    #[test]
    fn insert_mode_escape_leaves_the_mode_and_reaches_the_page() {
        let mut mm = ModeManager::new(config());
        mm.enter(KeyMode::Insert, "test", false);
        mm.take_events();
        assert!(!mm.handle_keypress(&key_event(Key::ESCAPE, NONE), false, Instant::now()));
        assert_eq!(
            significant(&mut mm),
            vec![ModeEvent::Execute {
                command: "mode-leave".into(),
                count: None
            }]
        );
        mm.mode_leave().unwrap();
        assert_eq!(mm.mode, KeyMode::Normal);
        // The release arrives in normal mode and goes to the page, once.
        assert!(!mm.handle_keyrelease(&key_event(Key::ESCAPE, NONE)));
        assert!(mm.handle_keyrelease(&key_event(Key::ESCAPE, NONE)));
        // Shift-Escape is insert mode's "send Escape" key, not this one.
        let shift = key_event(Key::ESCAPE, Modifiers::SHIFT);
        assert!(!ModeManager::escape_reaches_page(KeyMode::Insert, &shift));
        let mut cfg = config();
        cfg.key_mappings.insert(seq("<Ctrl-[>"), seq("<Escape>"));
        let mut mm = ModeManager::new(cfg);
        mm.enter(KeyMode::Insert, "test", false);
        mm.take_events();
        let ctrl_bracket = key_event(Key(b'[' as u32), Modifiers::CTRL);
        assert!(mm.handle_keypress(&ctrl_bracket, false, Instant::now()));
        assert_eq!(
            significant(&mut mm),
            vec![ModeEvent::Execute {
                command: "mode-leave".into(),
                count: None
            }]
        );
    }

    #[test]
    fn insert_mode_passes_unbound_keys() {
        let mut mm = ModeManager::new(config());
        mm.enter(KeyMode::Insert, "test", false);
        assert_eq!(mm.take_events(), vec![ModeEvent::Entered(KeyMode::Insert)]);
        assert!(!mm.handle_keypress(&key_event(A, NONE), false, Instant::now()));
        assert!(!mm.handle_keypress(&key_event(Key::ESCAPE, NONE), false, Instant::now()));
        assert_eq!(
            significant(&mut mm),
            vec![ModeEvent::Execute {
                command: "mode-leave".into(),
                count: None
            }]
        );
        mm.mode_leave().unwrap();
        assert_eq!(mm.mode, KeyMode::Normal);
        assert_eq!(
            mm.take_events(),
            vec![ModeEvent::Left {
                mode: KeyMode::Insert,
                new_mode: KeyMode::Normal
            }]
        );
    }

    #[test]
    fn enter_and_leave_rules() {
        let mut mm = ModeManager::new(config());
        assert_eq!(
            mm.mode_enter("hint"),
            Err(ModeError::CannotEnterManually(KeyMode::Hint))
        );
        assert_eq!(
            mm.mode_enter("nope"),
            Err(ModeError::NoSuchMode("nope".into()))
        );
        assert_eq!(mm.mode_leave(), Err(ModeError::CannotLeaveNormal));
        assert_eq!(
            mm.leave(KeyMode::Insert, "x", false),
            Err(ModeError::NotInMode {
                wanted: KeyMode::Insert,
                current: KeyMode::Normal
            })
        );
        assert_eq!(mm.leave(KeyMode::Insert, "x", true), Ok(()));

        mm.mode_enter("insert").unwrap();
        mm.enter(KeyMode::Caret, "test", true); // only_if_normal: ignored
        assert_eq!(mm.mode, KeyMode::Insert);
        mm.enter(KeyMode::Caret, "test", false); // override
        assert_eq!(mm.mode, KeyMode::Caret);
        let events = mm.take_events();
        assert_eq!(
            events,
            vec![
                ModeEvent::Entered(KeyMode::Insert),
                ModeEvent::Left {
                    mode: KeyMode::Insert,
                    new_mode: KeyMode::Caret
                },
                ModeEvent::Entered(KeyMode::Caret),
            ]
        );
        mm.enter(KeyMode::Normal, "back", false);
        assert_eq!(mm.mode, KeyMode::Normal);
    }

    #[test]
    fn prompt_restores_input_mode() {
        let mut mm = ModeManager::new(config());
        mm.enter(KeyMode::Insert, "test", false);
        mm.enter(KeyMode::Prompt, "test", false);
        mm.enter(KeyMode::Yesno, "test", false); // ignored: already in a prompt mode
        assert_eq!(mm.mode, KeyMode::Prompt);
        mm.leave(KeyMode::Prompt, "done", false).unwrap();
        assert_eq!(mm.mode, KeyMode::Insert);
        mm.leave(KeyMode::Insert, "done", false).unwrap();
        mm.enter(KeyMode::Prompt, "test", false);
        mm.leave(KeyMode::Prompt, "done", false).unwrap();
        assert_eq!(mm.mode, KeyMode::Normal);
    }

    #[test]
    fn leaving_clears_keychain() {
        let mut mm = ModeManager::new(config());
        mm.handle_keypress(&key_event(B, NONE), false, Instant::now());
        assert_eq!(mm.parser(KeyMode::Normal).sequence(), &seq("b"));
        mm.enter(KeyMode::Insert, "x", false);
        mm.leave(KeyMode::Insert, "x", false).unwrap();
        // Insert's chain was empty; normal's partial 'b' is still pending until we leave normal.
        mm.clear_keychain();
        assert!(mm.parser(KeyMode::Normal).sequence().is_empty());
        let events = mm.take_events();
        assert!(events.contains(&ModeEvent::KeystringUpdated {
            mode: KeyMode::Normal,
            keystring: "b".into()
        }));
        assert!(events.contains(&ModeEvent::KeystringUpdated {
            mode: KeyMode::Normal,
            keystring: String::new()
        }));
    }

    #[test]
    fn register_mode_roundtrip() {
        let mut cfg = config();
        cfg.bindings.insert(
            "register".into(),
            [(seq("<Escape>"), "mode-leave".to_string())]
                .into_iter()
                .collect(),
        );
        let mut mm = ModeManager::new(cfg);
        mm.enter(KeyMode::SetMark, "test", false);
        assert!(mm.handle_keypress(&key_event(A, NONE), false, Instant::now()));
        assert_eq!(mm.mode, KeyMode::Normal);
        let events = mm.take_events();
        assert!(events.contains(&ModeEvent::RegisterKey {
            mode: KeyMode::SetMark,
            key: "a".into()
        }));
        assert!(events.contains(&ModeEvent::Left {
            mode: KeyMode::SetMark,
            new_mode: KeyMode::Normal
        }));
    }

    #[test]
    fn partial_timeout_via_tick() {
        let mut cfg = config();
        cfg.partial_timeout = 50;
        let mut mm = ModeManager::new(cfg);
        let t0 = Instant::now();
        mm.handle_keypress(&key_event(B, NONE), false, t0);
        let deadline = mm.next_deadline().unwrap();
        assert!(deadline > t0);
        mm.tick(deadline);
        assert!(mm.parser(KeyMode::Normal).sequence().is_empty());
        assert!(mm.next_deadline().is_none());
    }

    fn keyhints(mm: &mut ModeManager) -> Vec<Option<KeySequence>> {
        mm.take_events()
            .into_iter()
            .filter_map(|e| match e {
                ModeEvent::KeyHint(p) => Some(p),
                _ => None,
            })
            .collect()
    }

    fn ms(t: Instant, n: u64) -> Instant {
        t + Duration::from_millis(n)
    }

    #[test]
    fn keyhint_opens_after_the_delay() {
        let mut mm = ModeManager::new(config());
        let t0 = Instant::now();
        mm.handle_keypress(&key_event(B, NONE), false, t0);
        assert!(keyhints(&mut mm).is_empty());
        assert_eq!(mm.next_deadline(), Some(ms(t0, 500)));
        mm.tick(ms(t0, 499));
        assert!(keyhints(&mut mm).is_empty());
        mm.tick(ms(t0, 500));
        assert_eq!(keyhints(&mut mm), vec![Some(seq("b"))]);
        assert!(mm.next_deadline().is_none());
        // The next key resolves the chord: the sheet closes.
        mm.handle_keypress(&key_event(A, NONE), false, ms(t0, 900));
        assert_eq!(keyhints(&mut mm), vec![None]);
    }

    #[test]
    fn keyhint_not_shown_for_a_fast_chord() {
        let mut mm = ModeManager::new(config());
        let t0 = Instant::now();
        mm.handle_keypress(&key_event(B, NONE), false, t0);
        mm.handle_keypress(&key_event(A, NONE), false, ms(t0, 80));
        assert!(mm.next_deadline().is_none());
        mm.tick(ms(t0, 600));
        assert!(keyhints(&mut mm).is_empty());
    }

    #[test]
    fn keyhint_clock_restarts_on_every_key() {
        let mut cfg = config();
        cfg.bindings
            .get_mut("normal")
            .unwrap()
            .insert(seq("bcd"), "message-info bcd".into());
        let mut mm = ModeManager::new(cfg);
        let t0 = Instant::now();
        mm.handle_keypress(&key_event(B, NONE), false, t0);
        mm.handle_keypress(&key_event(Key(0x43), NONE), false, ms(t0, 400));
        mm.tick(ms(t0, 500));
        assert!(keyhints(&mut mm).is_empty());
        assert_eq!(mm.next_deadline(), Some(ms(t0, 900)));
        mm.tick(ms(t0, 900));
        assert_eq!(keyhints(&mut mm), vec![Some(seq("bc"))]);
    }

    #[test]
    fn keyhint_closes_on_escape_and_mode_change() {
        let mut mm = ModeManager::new(config());
        let t0 = Instant::now();
        mm.handle_keypress(&key_event(B, NONE), false, t0);
        mm.tick(ms(t0, 500));
        assert_eq!(keyhints(&mut mm), vec![Some(seq("b"))]);
        mm.handle_keypress(&key_event(Key::ESCAPE, NONE), false, ms(t0, 600));
        assert_eq!(keyhints(&mut mm), vec![None]);

        mm.handle_keypress(&key_event(B, NONE), false, ms(t0, 700));
        mm.tick(ms(t0, 1200));
        assert_eq!(keyhints(&mut mm), vec![Some(seq("b"))]);
        mm.enter(KeyMode::Insert, "test", false);
        assert_eq!(keyhints(&mut mm), vec![None]);
        // Back in normal mode the old sequence does not bring the sheet back by itself.
        mm.leave(KeyMode::Insert, "test", false).unwrap();
        mm.tick(ms(t0, 3000));
        assert!(keyhints(&mut mm).is_empty());
    }

    #[test]
    fn keyhint_ignores_modifier_presses_and_honours_zero_delay() {
        let mut cfg = config();
        cfg.keyhint_delay = 0;
        let mut mm = ModeManager::new(cfg);
        let t0 = Instant::now();
        mm.handle_keypress(&key_event(B, NONE), false, t0);
        assert_eq!(keyhints(&mut mm), vec![Some(seq("b"))]);
        mm.handle_keypress(&key_event(Key::SHIFT, Modifiers::SHIFT), false, t0);
        assert!(keyhints(&mut mm).is_empty());
    }

    #[test]
    fn keyhint_closes_when_the_partial_timeout_clears() {
        let mut cfg = config();
        cfg.partial_timeout = 800;
        let mut mm = ModeManager::new(cfg);
        let t0 = Instant::now();
        mm.handle_keypress(&key_event(B, NONE), false, t0);
        mm.tick(ms(t0, 500));
        assert_eq!(keyhints(&mut mm), vec![Some(seq("b"))]);
        mm.tick(ms(t0, 800));
        assert_eq!(keyhints(&mut mm), vec![None]);
    }

    /// The commands a key runs in normal mode with the default bindings, and whether the
    /// page sees it.
    fn with_defaults(ev: &KeyEvent, editable: bool) -> (bool, Vec<String>) {
        let mut cfg = InputConfig::with_defaults();
        cfg.platform = Platform::Other;
        let mut mm = ModeManager::new(cfg);
        mm.set_editable_focused(editable);
        let filtered = mm.handle_keypress(ev, false, Instant::now());
        let commands = significant(&mut mm)
            .into_iter()
            .filter_map(|e| match e {
                ModeEvent::Execute { command, .. } => Some(command),
                _ => None,
            })
            .collect();
        (!filtered, commands)
    }

    /// Lynx's keys: Shift+Down/Up/Right/Left run the link commands and `back`; the plain
    /// arrows and Cmd/Ctrl/Alt+Shift+arrows do what they did before (the page's, or a
    /// pane chord).
    #[test]
    fn shift_arrows_are_the_link_keys() {
        let shift = Modifiers::SHIFT;
        for (key, command) in [
            (Key::DOWN, "link-select next"),
            (Key::UP, "link-select prev"),
            (Key::RIGHT, "link-follow"),
            (Key::LEFT, "back"),
        ] {
            let (to_page, run) = with_defaults(&key_event(key, shift), false);
            assert!(!to_page, "{key:?}");
            assert_eq!(run, vec![command.to_string()], "{key:?}");
            // macOS marks arrow keys as keypad keys: the same binding.
            let (_, run) = with_defaults(&key_event(key, shift | Modifiers::KEYPAD), false);
            assert_eq!(run, vec![command.to_string()], "{key:?} keypad");
            // The plain arrow goes to the page (it scrolls there), as before.
            assert_eq!(
                with_defaults(&key_event(key, Modifiers::NONE), false),
                (true, vec![])
            );
            // Ctrl+Shift and Alt+Shift (when no pane chord has them): to the page.
            for m in [Modifiers::CTRL, Modifiers::ALT] {
                let (to_page, run) = with_defaults(&key_event(key, shift | m), false);
                if cfg!(target_os = "macos") && m == Modifiers::ALT {
                    // macOS's second form of the ⌘⇧ pane chords.
                    assert!(run[0].starts_with("pane-focus"), "{key:?} {run:?}");
                } else {
                    assert_eq!((to_page, run), (true, vec![]), "{key:?} {m:?}");
                }
            }
            // ⌘⇧arrow is still the pane chord.
            let (to_page, run) = with_defaults(&key_event(key, shift | Modifiers::META), false);
            assert!(!to_page);
            assert!(run[0].starts_with("pane-focus "), "{run:?}");
        }
    }

    /// In a focused text field Shift+arrows select text: the page gets them, no binding
    /// runs, the release passes too; other keys keep their bindings there.
    #[test]
    fn a_text_field_keeps_shift_arrows() {
        for key in FIELD_SELECTION_KEYS {
            let ev = key_event(key, Modifiers::SHIFT);
            assert_eq!(with_defaults(&ev, true), (true, vec![]), "{key:?}");
            let ev = key_event(key, Modifiers::SHIFT | Modifiers::KEYPAD);
            assert_eq!(with_defaults(&ev, true), (true, vec![]), "{key:?} keypad");
            // ⌘⇧arrow is not a field's (pane chords keep working in normal mode).
            let ev = key_event(key, Modifiers::SHIFT | Modifiers::META);
            assert!(!with_defaults(&ev, true).1.is_empty(), "{key:?}");
        }
        let mut cfg = InputConfig::with_defaults();
        cfg.platform = Platform::Other;
        let mut mm = ModeManager::new(cfg);
        mm.set_editable_focused(true);
        let down = key_event(Key::DOWN, Modifiers::SHIFT);
        // A pending sequence (`g`) is not touched by it.
        assert!(mm.handle_keypress(
            &key_event(Key(b'G' as u32), Modifiers::NONE),
            false,
            Instant::now()
        ));
        assert!(!mm.handle_keypress(&down, false, Instant::now()));
        assert_eq!(mm.parser(KeyMode::Normal).sequence().len(), 1);
        assert!(
            !mm.handle_keyrelease(&down),
            "the release reaches the field too"
        );
        assert!(mm.handle_keyrelease(&down), "once");
        // `j` still scrolls: only the selection keys are the field's.
        mm.handle_keypress(
            &key_event(Key::ESCAPE, Modifiers::NONE),
            false,
            Instant::now(),
        );
        mm.take_events();
        assert!(mm.handle_keypress(
            &key_event(Key(b'J' as u32), Modifiers::NONE),
            false,
            Instant::now()
        ));
        // Without a field the binding runs.
        mm.set_editable_focused(false);
        mm.take_events();
        assert!(mm.handle_keypress(&down, false, Instant::now()));
        assert_eq!(
            significant(&mut mm),
            vec![ModeEvent::Execute {
                command: "link-select next".into(),
                count: None
            }]
        );
        // Only normal mode: caret mode's Shift+arrows extend its selection as before.
        for mode in KeyMode::ALL {
            assert_eq!(
                ModeManager::field_keeps(mode, &down, true),
                mode == KeyMode::Normal,
                "{mode}"
            );
        }
        assert!(!ModeManager::field_keeps(KeyMode::Normal, &down, false));
        let plain = key_event(Key::DOWN, Modifiers::NONE);
        assert!(!ModeManager::field_keeps(KeyMode::Normal, &plain, true));
    }
}
