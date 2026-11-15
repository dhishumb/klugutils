//! Vim-like key sequence parser: binding trie, counts, key mappings, partial matches.
//!
//! Port of qutebrowser's `basekeyparser.py` and the parser flavours in `modeparsers.py`.
//! The parser never executes anything itself; `handle` returns the match type and the
//! events (command to run, keystring changes, mode-leave requests) for the caller.

use crate::keys::{Key, KeyEvent, KeyInfo, KeySequence, Modifiers, Platform, SequenceMatch};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::time::{Duration, Instant};

/// Result of matching a sequence against the binding trie.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MatchResult {
    pub match_type: SequenceMatch,
    /// Set only for `ExactMatch`.
    pub command: Option<String>,
    pub sequence: KeySequence,
}

/// A set of bindings as a trie keyed by `KeyInfo`.
#[derive(Clone, Debug, Default)]
pub struct BindingTrie {
    children: BTreeMap<KeyInfo, BindingTrie>,
    command: Option<String>,
}

impl BindingTrie {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, sequence: &KeySequence, command: impl Into<String>) {
        let mut node = self;
        for key in sequence.iter() {
            node = node.children.entry(*key).or_default();
        }
        node.command = Some(command.into());
    }

    pub fn contains(&self, sequence: &KeySequence) -> bool {
        self.matches(sequence).match_type == SequenceMatch::ExactMatch
    }

    pub fn update<'a>(&mut self, bindings: impl IntoIterator<Item = (&'a KeySequence, &'a str)>) {
        for (k, v) in bindings {
            self.insert(k, v);
        }
    }

    pub fn matches(&self, sequence: &KeySequence) -> MatchResult {
        let mut node = self;
        for key in sequence.iter() {
            match node.children.get(key) {
                Some(child) => node = child,
                None => {
                    return MatchResult {
                        match_type: SequenceMatch::NoMatch,
                        command: None,
                        sequence: sequence.clone(),
                    };
                }
            }
        }
        if let Some(cmd) = &node.command {
            MatchResult {
                match_type: SequenceMatch::ExactMatch,
                command: Some(cmd.clone()),
                sequence: sequence.clone(),
            }
        } else if !node.children.is_empty() {
            MatchResult {
                match_type: SequenceMatch::PartialMatch,
                command: None,
                sequence: sequence.clone(),
            }
        } else {
            // Only possible when there are no bindings at all.
            MatchResult {
                match_type: SequenceMatch::NoMatch,
                command: None,
                sequence: sequence.clone(),
            }
        }
    }

    /// Pretty-printed trie (same layout as qutebrowser's `str(trie)`).
    pub fn string_lines(&self, indent: usize, blank: bool) -> Vec<String> {
        let mut lines = Vec::new();
        if let Some(cmd) = &self.command {
            lines.push(format!("{}=> {}", "  ".repeat(indent), cmd));
        }
        for (key, child) in &self.children {
            lines.push(format!("{}{}:", "  ".repeat(indent), key));
            lines.extend(child.string_lines(indent + 1, false));
            if blank {
                lines.push(String::new());
            }
        }
        lines
    }
}

impl std::fmt::Display for BindingTrie {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.string_lines(0, true).join("\n"))
    }
}

/// How unbound keys are forwarded to the page (`input.forward_unbound_keys`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ForwardUnboundKeys {
    All,
    #[default]
    Auto,
    None,
}

/// Input settings the parsers need (subset of qutebrowser's `input.*` / `bindings.*`).
#[derive(Clone, Debug)]
pub struct InputConfig {
    pub match_counts: bool,
    /// `input.partial_timeout` in milliseconds (0 = never clear).
    pub partial_timeout: u64,
    /// `keyhint.delay` in milliseconds: how long a partial sequence must stay pending
    /// before the keyhint sheet opens (0 = at once).
    pub keyhint_delay: u64,
    pub forward_unbound_keys: ForwardUnboundKeys,
    /// `bindings.key_mappings`.
    pub key_mappings: BTreeMap<KeySequence, KeySequence>,
    /// Bindings per mode name (`normal`, `insert`, `hint`, `command`, `prompt`, ...).
    pub bindings: BTreeMap<String, BTreeMap<KeySequence, String>>,
    pub platform: Platform,
}

impl Default for InputConfig {
    fn default() -> Self {
        Self {
            match_counts: true,
            partial_timeout: 0,
            keyhint_delay: 500,
            forward_unbound_keys: ForwardUnboundKeys::Auto,
            key_mappings: BTreeMap::new(),
            bindings: BTreeMap::new(),
            platform: Platform::current(),
        }
    }
}

impl InputConfig {
    /// qutebrowser's default bindings for every mode, plus Ermine's pane chords
    /// (`defaults::default_bindings` for this platform).
    pub fn with_defaults() -> Self {
        let mut cfg = Self::default();
        for (mode, keys, command) in crate::defaults::default_bindings(cfg!(target_os = "macos")) {
            let entry = cfg.bindings.entry(mode.to_string()).or_default();
            match KeySequence::parse(&keys) {
                Ok(seq) => {
                    entry.insert(seq, command.to_string());
                }
                Err(e) => tracing::warn!("default binding {keys:?}: {e}"),
            }
        }
        cfg
    }

    /// Bind `keys` to `command` in `mode` (empty command unbinds).
    pub fn bind(&mut self, mode: &str, keys: KeySequence, command: &str) {
        let entry = self.bindings.entry(mode.to_string()).or_default();
        if command.is_empty() {
            entry.remove(&keys);
        } else {
            entry.insert(keys, command.to_string());
        }
    }

    pub fn bindings_for(&self, mode: &str) -> impl Iterator<Item = (&KeySequence, &str)> {
        self.bindings
            .get(mode)
            .into_iter()
            .flatten()
            .map(|(k, v)| (k, v.as_str()))
    }
}

/// Events a parser produces while handling keys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParserEvent {
    /// Run a command with an optional count.
    Execute {
        command: String,
        count: Option<usize>,
    },
    /// The displayed keystring changed (count + partial sequence).
    KeystringUpdated(String),
    /// Leave `mode` (only if we are in it when `maybe` is set).
    RequestLeave {
        mode: String,
        reason: String,
        maybe: bool,
    },
    /// A register-type mode captured a key (marks, macros).
    RegisterKey { mode: String, key: String },
    /// Hint mode: the element-text filter changed (number mode letters, Backspace).
    HintFilter(String),
    /// Something to show the user as an error.
    Error(String),
}

/// What a parser does with keys that have no binding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParserKind {
    /// Plain command bindings (insert, passthrough, command, prompt, yesno, caret, ...).
    Command,
    /// Normal mode: partial-match timeout and inhibition after leaving insert mode.
    Normal,
    /// Marks/macros: the first unbound non-special key is the register name.
    Register { register_mode: String },
    /// Hint mode: hint strings are bindings, config bindings win, other printable keys
    /// filter by element text in number mode (qutebrowser's `HintKeyParser`).
    Hint,
}

/// What the last key press in hint mode did (`modeparsers.LastPress`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LastPress {
    None,
    Filtertext,
    Keystring,
}

/// Extra state of the hint parser.
#[derive(Clone, Debug)]
pub struct HintState {
    /// The `hint` mode bindings from the config, checked before the hint strings.
    command_parser: KeyParser,
    filtertext: String,
    last_press: LastPress,
    /// `hints.mode = number`: letters filter instead of being ignored.
    number_mode: bool,
}

/// The key parser for one mode.
#[derive(Clone, Debug)]
pub struct KeyParser {
    pub mode: String,
    pub kind: ParserKind,
    pub passthrough: bool,
    pub supports_count: bool,
    pub bindings: BindingTrie,
    sequence: KeySequence,
    count: String,
    partial_deadline: Option<Instant>,
    inhibited_until: Option<Instant>,
    hint: Option<Box<HintState>>,
    events: Vec<ParserEvent>,
}

impl KeyParser {
    pub fn new(
        mode: impl Into<String>,
        kind: ParserKind,
        passthrough: bool,
        supports_count: bool,
    ) -> Self {
        let mode = mode.into();
        let hint = (kind == ParserKind::Hint).then(|| {
            Box::new(HintState {
                command_parser: KeyParser::new(mode.clone(), ParserKind::Command, false, false),
                filtertext: String::new(),
                last_press: LastPress::None,
                number_mode: false,
            })
        });
        Self {
            mode,
            kind,
            passthrough,
            supports_count,
            bindings: BindingTrie::new(),
            sequence: KeySequence::new(),
            count: String::new(),
            partial_deadline: None,
            inhibited_until: None,
            hint,
            events: Vec::new(),
        }
    }

    /// The mode whose bindings this parser reads from the config.
    pub fn config_mode(&self) -> &str {
        match &self.kind {
            ParserKind::Register { .. } => "register",
            _ => &self.mode,
        }
    }

    pub fn read_config(&mut self, config: &InputConfig) {
        self.bindings = BindingTrie::new();
        let mode = self.config_mode().to_string();
        for (seq, cmd) in config.bindings_for(&mode) {
            if !cmd.is_empty() {
                self.bindings.insert(seq, cmd);
            }
        }
        if let Some(h) = &mut self.hint {
            h.command_parser.read_config(config);
        }
    }

    /// Hint mode: bind the hint strings (`HintKeyParser.update_bindings`). The config
    /// bindings are re-read first; `preserve_filter` keeps the element-text filter.
    pub fn set_hint_strings(
        &mut self,
        strings: &[String],
        preserve_filter: bool,
        number_mode: bool,
        config: &InputConfig,
    ) {
        self.read_config(config);
        for s in strings {
            match KeySequence::parse(s) {
                Ok(seq) => self.bindings.insert(&seq, format!("hint-follow -s {s}")),
                Err(e) => self
                    .events
                    .push(ParserEvent::Error(format!("hint string {s}: {e}"))),
            }
        }
        if let Some(h) = &mut self.hint {
            h.number_mode = number_mode;
            if !preserve_filter {
                h.filtertext.clear();
            }
        }
    }

    /// Hint mode: the current element-text filter.
    pub fn hint_filtertext(&self) -> &str {
        self.hint.as_ref().map_or("", |h| h.filtertext.as_str())
    }

    pub fn sequence(&self) -> &KeySequence {
        &self.sequence
    }

    /// Whether keys in this mode type text into a field (insert, passthrough, a prompt):
    /// its log lines leave typed characters out, so a password typed into a page or a
    /// prompt never reaches a log at any level.
    fn types_text(&self) -> bool {
        matches!(
            self.mode.as_str(),
            "insert" | "passthrough" | "prompt" | "command"
        )
    }

    /// `seq` for a log line: as it is, or `<text>` when it holds typed characters in a
    /// mode that types text (bindings with Ctrl, Alt or Meta, and named keys, stay).
    fn shown(&self, seq: &KeySequence) -> String {
        if self.types_text() && seq.iter().any(|k| !k.is_special()) {
            "<text>".into()
        } else {
            seq.to_string()
        }
    }

    /// `info` for a log line, as [`shown`](Self::shown) does it.
    fn shown_key(&self, info: KeyInfo) -> String {
        if self.types_text() && !info.is_special() {
            "<text>".into()
        } else {
            info.to_string()
        }
    }

    pub fn count(&self) -> &str {
        &self.count
    }

    /// Drain the events produced since the last call.
    pub fn take_events(&mut self) -> Vec<ParserEvent> {
        std::mem::take(&mut self.events)
    }

    /// Earliest time at which `tick` has something to do.
    pub fn next_deadline(&self) -> Option<Instant> {
        match (self.partial_deadline, self.inhibited_until) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Expire timers: clear a partial keystring, release inhibition.
    pub fn tick(&mut self, now: Instant) {
        if self.partial_deadline.is_some_and(|t| t <= now) {
            self.partial_deadline = None;
            tracing::debug!(mode = %self.mode, "clearing partial keystring {}", self.shown(&self.sequence));
            self.sequence = KeySequence::new();
            self.events
                .push(ParserEvent::KeystringUpdated(self.count.clone()));
        }
        if self.inhibited_until.is_some_and(|t| t <= now) {
            self.inhibited_until = None;
            tracing::debug!(mode = %self.mode, "releasing inhibition");
        }
    }

    /// Ignore keypresses for the given duration (normal mode after leaving insert mode).
    pub fn set_inhibited_timeout(&mut self, timeout: Duration, now: Instant) {
        if !timeout.is_zero() {
            self.inhibited_until = Some(now + timeout);
        }
    }

    fn match_key(&self, sequence: &KeySequence) -> MatchResult {
        debug_assert!(!sequence.is_empty());
        self.bindings.matches(sequence)
    }

    fn match_without_modifiers(&self, sequence: &KeySequence) -> MatchResult {
        self.match_key(&sequence.strip_modifiers())
    }

    fn match_key_mapping(&self, sequence: &KeySequence, config: &InputConfig) -> MatchResult {
        let mapped = sequence.with_mappings(|k| config.key_mappings.get(k));
        if &mapped != sequence {
            tracing::debug!("mapped {} -> {}", self.shown(sequence), self.shown(&mapped));
            return self.match_key(&mapped);
        }
        MatchResult {
            match_type: SequenceMatch::NoMatch,
            command: None,
            sequence: sequence.clone(),
        }
    }

    fn match_count(&mut self, sequence: &KeySequence, dry_run: bool, config: &InputConfig) -> bool {
        if !config.match_counts {
            return false;
        }
        let Some(last) = sequence.last() else {
            return false;
        };
        let txt = last.to_string();
        let is_digit = txt.len() == 1 && txt.bytes().all(|b| b.is_ascii_digit());
        if is_digit && self.supports_count && !(self.count.is_empty() && txt == "0") {
            if !dry_run {
                self.count.push_str(&txt);
                let mut s = self.count.clone();
                let _ = write!(s, "{}", self.sequence);
                self.events.push(ParserEvent::KeystringUpdated(s));
            }
            return true;
        }
        false
    }

    /// Handle a keypress. With `dry_run`, only report what would happen.
    pub fn handle(
        &mut self,
        ev: &KeyEvent,
        dry_run: bool,
        now: Instant,
        config: &InputConfig,
    ) -> SequenceMatch {
        if self.kind == ParserKind::Normal && self.inhibited_until.is_some_and(|t| t > now) {
            // Right after insert mode: the key may be the end of a typed password.
            tracing::debug!("ignoring a key, normal mode inhibited");
            return SequenceMatch::NoMatch;
        }
        if self.kind == ParserKind::Hint {
            return self.handle_hint(ev, dry_run, now, config);
        }
        let m = self.handle_base(ev, dry_run, config);
        match &self.kind {
            ParserKind::Normal => {
                if m == SequenceMatch::PartialMatch && !dry_run && config.partial_timeout != 0 {
                    self.partial_deadline =
                        Some(now + Duration::from_millis(config.partial_timeout));
                }
                m
            }
            ParserKind::Register { register_mode } => {
                if m != SequenceMatch::NoMatch || dry_run {
                    return m;
                }
                let info = ev.info();
                if info.is_special() {
                    // Not a proper register key; let it pass.
                    return SequenceMatch::NoMatch;
                }
                let register_mode = register_mode.clone();
                self.events.push(ParserEvent::RegisterKey {
                    mode: register_mode.clone(),
                    key: ev.text.clone(),
                });
                self.events.push(ParserEvent::RequestLeave {
                    mode: register_mode,
                    reason: "valid register key".into(),
                    maybe: true,
                });
                SequenceMatch::ExactMatch
            }
            ParserKind::Command | ParserKind::Hint => m,
        }
    }

    /// `HintKeyParser.handle`: config bindings first, then hint strings, then filter keys.
    fn handle_hint(
        &mut self,
        ev: &KeyEvent,
        dry_run: bool,
        now: Instant,
        config: &InputConfig,
    ) -> SequenceMatch {
        if dry_run {
            return self.handle_base(ev, true, config);
        }
        let mut state = self.hint.take().expect("hint parser state");
        let m = self.handle_hint_inner(&mut state, ev, now, config);
        self.hint = Some(state);
        m
    }

    fn handle_hint_inner(
        &mut self,
        state: &mut HintState,
        ev: &KeyEvent,
        now: Instant,
        config: &InputConfig,
    ) -> SequenceMatch {
        if state.command_parser.handle(ev, true, now, config) != SequenceMatch::NoMatch {
            tracing::debug!("handling key via command parser");
            self.clear_keystring();
            let m = state.command_parser.handle(ev, false, now, config);
            self.events.extend(state.command_parser.take_events());
            return m;
        }
        let m = self.handle_base(ev, false, config);
        match m {
            SequenceMatch::PartialMatch => state.last_press = LastPress::Keystring,
            SequenceMatch::ExactMatch => state.last_press = LastPress::None,
            SequenceMatch::NoMatch => return self.handle_filter_key(state, ev),
        }
        m
    }

    /// `HintKeyParser._handle_filter_key`: Backspace edits the filter or the keystring;
    /// in number mode other printable keys extend the element-text filter.
    fn handle_filter_key(&mut self, state: &mut HintState, ev: &KeyEvent) -> SequenceMatch {
        if ev.key == Key::BACKSPACE {
            tracing::debug!(
                "got backspace, mode {:?}, filtertext '{}', sequence '{}'",
                state.last_press,
                state.filtertext,
                self.sequence
            );
            if state.last_press != LastPress::Keystring && !state.filtertext.is_empty() {
                state.filtertext.pop();
                self.events
                    .push(ParserEvent::HintFilter(state.filtertext.clone()));
                SequenceMatch::ExactMatch
            } else if state.last_press == LastPress::Keystring && !self.sequence.is_empty() {
                self.sequence = self.sequence.without_last();
                self.events
                    .push(ParserEvent::KeystringUpdated(self.sequence.to_string()));
                if self.sequence.is_empty() && !state.filtertext.is_empty() {
                    // Back to filtering (number mode after the number was deleted).
                    self.events
                        .push(ParserEvent::HintFilter(state.filtertext.clone()));
                    state.last_press = LastPress::Filtertext;
                }
                SequenceMatch::ExactMatch
            } else {
                SequenceMatch::NoMatch
            }
        } else if !state.number_mode || ev.text.is_empty() {
            SequenceMatch::NoMatch
        } else {
            state.filtertext.push_str(&ev.text);
            self.events
                .push(ParserEvent::HintFilter(state.filtertext.clone()));
            state.last_press = LastPress::Filtertext;
            SequenceMatch::ExactMatch
        }
    }

    fn handle_base(&mut self, ev: &KeyEvent, dry_run: bool, config: &InputConfig) -> SequenceMatch {
        let info = ev.info();
        tracing::trace!(mode = %self.mode, "got key {} (dry_run {dry_run})", self.shown_key(info));
        if info.is_modifier_key() {
            return SequenceMatch::NoMatch;
        }
        let sequence = match self.sequence.append_event(ev, config.platform) {
            Ok(s) => s,
            Err(e) => {
                tracing::debug!("{e}; aborting keychain");
                self.clear_keystring();
                return SequenceMatch::NoMatch;
            }
        };

        let mut result = self.match_key(&sequence);
        if result.match_type == SequenceMatch::NoMatch {
            result = self.match_without_modifiers(&result.sequence);
        }
        if result.match_type == SequenceMatch::NoMatch {
            result = self.match_key_mapping(&result.sequence, config);
        }
        if result.match_type == SequenceMatch::NoMatch
            && self.match_count(&result.sequence, dry_run, config)
        {
            return SequenceMatch::ExactMatch;
        }
        if dry_run {
            return result.match_type;
        }
        self.sequence = result.sequence.clone();
        self.handle_result(&info, result)
    }

    fn handle_result(&mut self, info: &KeyInfo, result: MatchResult) -> SequenceMatch {
        match result.match_type {
            SequenceMatch::ExactMatch => {
                let command = result.command.expect("exact match carries a command");
                tracing::debug!(mode = %self.mode, "definitive match for '{}'", self.shown(&result.sequence));
                let count = if self.count.is_empty() {
                    None
                } else {
                    match self.count.parse::<usize>() {
                        Ok(c) => Some(c),
                        Err(e) => {
                            self.events
                                .push(ParserEvent::Error(format!("Failed to parse count: {e}")));
                            self.clear_keystring();
                            return SequenceMatch::ExactMatch;
                        }
                    }
                };
                self.clear_keystring();
                self.events.push(ParserEvent::Execute { command, count });
            }
            SequenceMatch::PartialMatch => {
                tracing::debug!(mode = %self.mode, "no match for '{}' (added {})", self.shown(&result.sequence), self.shown_key(*info));
                self.events.push(ParserEvent::KeystringUpdated(format!(
                    "{}{}",
                    self.count, result.sequence
                )));
            }
            SequenceMatch::NoMatch => {
                tracing::debug!(mode = %self.mode, "giving up with '{}', no matches", self.shown(&result.sequence));
                self.clear_keystring();
            }
        }
        result.match_type
    }

    /// Clear the entered key sequence and count.
    pub fn clear_keystring(&mut self) {
        self.partial_deadline = None;
        if !self.sequence.is_empty() || !self.count.is_empty() {
            tracing::debug!(mode = %self.mode, "clearing keystring (was: {}{})", self.count, self.shown(&self.sequence));
            self.sequence = KeySequence::new();
            self.count.clear();
            self.events
                .push(ParserEvent::KeystringUpdated(String::new()));
        }
    }

    /// Test helper / hint-mode helper: replace the sequence directly.
    pub fn set_sequence(&mut self, sequence: KeySequence) {
        self.sequence = sequence;
    }

    /// Whether the key `ev` with these modifiers counts as "non-alphanumeric" for
    /// `input.forward_unbound_keys = auto`.
    pub fn is_non_alnum(ev: &KeyEvent) -> bool {
        let has_modifier = ev.modifiers != Modifiers::NONE && ev.modifiers != Modifiers::SHIFT;
        has_modifier || ev.text.trim().is_empty()
    }
}

/// Convenience for tests and simple callers: a `KeyEvent` for a plain key.
pub fn key_event(key: Key, modifiers: Modifiers) -> KeyEvent {
    KeyEvent::from_info(KeyInfo::new(key, modifiers))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_text_stays_out_of_logs() {
        let seq = |s: &str| KeySequence::parse(s).unwrap();
        for mode in ["insert", "passthrough", "prompt"] {
            let p = KeyParser::new(mode, ParserKind::Normal, true, false);
            assert_eq!(p.shown(&seq("hunter2")), "<text>", "{mode}");
            assert_eq!(p.shown(&seq("jk")), "<text>", "{mode}");
            assert_eq!(p.shown_key(seq("A").keys()[0]), "<text>", "{mode}");
            // Chords and named keys are bindings, not text.
            assert_eq!(p.shown(&seq("<Ctrl-e>")), seq("<Ctrl-e>").to_string());
            assert_eq!(p.shown(&seq("<Escape>")), "<Escape>");
        }
        let normal = KeyParser::new("normal", ParserKind::Normal, false, true);
        assert_eq!(normal.shown(&seq("gg")), "gg");
        assert_eq!(normal.shown_key(seq("x").keys()[0]), "x");
    }

    fn seq(s: &str) -> KeySequence {
        KeySequence::parse(s).unwrap()
    }

    fn test_config() -> InputConfig {
        let mut cfg = InputConfig {
            platform: Platform::Other,
            ..Default::default()
        };
        let mut prompt = BTreeMap::new();
        for (k, v) in [
            ("<Ctrl-a>", "message-info ctrla"),
            ("a", "message-info a"),
            ("ba", "message-info ba"),
            ("ax", "message-info ax"),
            ("ccc", "message-info ccc"),
            ("yY", "yank -s"),
            ("0", "message-info 0"),
            ("1", "message-info 1"),
        ] {
            prompt.insert(seq(k), v.to_string());
        }
        cfg.bindings.insert("prompt".into(), prompt);
        cfg.bindings.insert(
            "command".into(),
            [
                ("foo", "message-info bar"),
                ("<Ctrl+X>", "message-info ctrlx"),
            ]
            .into_iter()
            .map(|(k, v)| (seq(k), v.to_string()))
            .collect(),
        );
        cfg.bindings.insert(
            "normal".into(),
            [("a", "message-info a"), ("ba", "message-info ba")]
                .into_iter()
                .map(|(k, v)| (seq(k), v.to_string()))
                .collect(),
        );
        cfg.key_mappings.insert(seq("x"), seq("a"));
        cfg.key_mappings.insert(seq("b"), seq("a"));
        cfg
    }

    fn parser(mode: &str, cfg: &InputConfig) -> KeyParser {
        let mut p = KeyParser::new(mode, ParserKind::Command, false, true);
        p.read_config(cfg);
        p
    }

    fn now() -> Instant {
        Instant::now()
    }

    fn press(p: &mut KeyParser, cfg: &InputConfig, keys: &[(Key, Modifiers)]) {
        for (k, m) in keys {
            p.handle(&key_event(*k, *m), false, now(), cfg);
        }
    }

    fn executed(p: &mut KeyParser) -> Vec<(String, Option<usize>)> {
        p.take_events()
            .into_iter()
            .filter_map(|e| match e {
                ParserEvent::Execute { command, count } => Some((command, count)),
                _ => None,
            })
            .collect()
    }

    const A: Key = Key(0x41);
    const B: Key = Key(0x42);
    const C: Key = Key(0x43);
    const X: Key = Key(0x58);
    const Y: Key = Key(0x59);
    const K0: Key = Key(0x30);
    const K1: Key = Key(0x31);
    const K2: Key = Key(0x32);
    const K3: Key = Key(0x33);
    const K4: Key = Key(0x34);
    const K5: Key = Key(0x35);
    const K9: Key = Key(0x39);
    const NONE: Modifiers = Modifiers::NONE;

    #[test]
    fn trie_matches_single() {
        for (entered, configured, match_type) in crate::keys::tests::MATCH_TESTS {
            let mut trie = BindingTrie::new();
            trie.insert(&seq(configured), "eeloo");
            let command = (*match_type == SequenceMatch::ExactMatch).then(|| "eeloo".to_string());
            assert_eq!(
                trie.matches(&seq(entered)),
                MatchResult {
                    match_type: *match_type,
                    command,
                    sequence: seq(entered)
                },
                "{entered} vs {configured}"
            );
        }
    }

    #[test]
    fn trie_str() {
        let mut trie = BindingTrie::new();
        for (k, v) in [
            ("a", "cmd-a"),
            ("ba", "cmd-ba"),
            ("bb", "cmd-bb"),
            ("cax", "cmd-cax"),
            ("cby", "cmd-cby"),
        ] {
            trie.insert(&seq(k), v);
        }
        let expected = "a:\n  => cmd-a\n\nb:\n  a:\n    => cmd-ba\n  b:\n    => cmd-bb\n\nc:\n  a:\n    x:\n      => cmd-cax\n  b:\n    y:\n      => cmd-cby\n";
        assert_eq!(trie.to_string(), expected);
    }

    #[test]
    fn trie_matches_tree() {
        let letters: Vec<String> = ('a'..='z')
            .chain('A'..='Z')
            .map(|c| c.to_string())
            .collect();
        type Cases<'a> = &'a [(&'a [&'a str], &'a [(&'a str, SequenceMatch)])];
        let cases: Cases = &[
            (
                &[],
                &[("a", SequenceMatch::NoMatch), ("", SequenceMatch::NoMatch)],
            ),
            (
                &["abcd"],
                &[
                    ("abcd", SequenceMatch::ExactMatch),
                    ("abc", SequenceMatch::PartialMatch),
                ],
            ),
            (
                &["aa", "ab", "ac", "ad"],
                &[
                    ("ac", SequenceMatch::ExactMatch),
                    ("a", SequenceMatch::PartialMatch),
                    ("f", SequenceMatch::NoMatch),
                    ("acd", SequenceMatch::NoMatch),
                ],
            ),
            (
                &["aaaaaaab", "aaaaaaac", "aaaaaaad"],
                &[
                    ("aaaaaaab", SequenceMatch::ExactMatch),
                    ("z", SequenceMatch::NoMatch),
                ],
            ),
        ];
        for (configured, expected) in cases {
            let mut trie = BindingTrie::new();
            for k in *configured {
                trie.insert(&seq(k), "eeloo");
            }
            for (entered, mt) in *expected {
                assert_eq!(
                    trie.matches(&seq(entered)).match_type,
                    *mt,
                    "{configured:?} / {entered}"
                );
            }
        }
        let mut trie = BindingTrie::new();
        for l in &letters {
            trie.insert(&seq(l), "eeloo");
        }
        assert_eq!(
            trie.matches(&seq("a")).match_type,
            SequenceMatch::ExactMatch
        );
        assert_eq!(trie.matches(&seq("!")).match_type, SequenceMatch::NoMatch);
    }

    #[test]
    fn split_count() {
        for (input, supports_count, count, command) in [
            ("10", true, "10", ""),
            ("10g", true, "10", "g"),
            ("10e4g", true, "4", "g"),
            ("g", true, "", "g"),
            ("0", true, "", ""),
            ("10g", false, "", "g"),
        ] {
            let mut cfg = test_config();
            cfg.bindings
                .get_mut("normal")
                .unwrap()
                .insert(seq("gg"), "scroll-to-perc 0".into());
            let mut p = KeyParser::new("normal", ParserKind::Command, false, supports_count);
            p.read_config(&cfg);
            for info in seq(input).iter() {
                p.handle(&KeyEvent::from_info(*info), false, now(), &cfg);
            }
            assert_eq!(p.count(), count, "{input}");
            assert_eq!(p.sequence(), &seq(command), "{input}");
        }
    }

    #[test]
    fn empty_binding_is_skipped() {
        let mut cfg = test_config();
        cfg.bindings
            .get_mut("normal")
            .unwrap()
            .insert(seq("co"), String::new());
        let p = parser("normal", &cfg);
        assert!(!p.bindings.contains(&seq("co")));
    }

    #[test]
    fn read_config_follows_mode() {
        let mut cfg = test_config();
        let mut p = parser("normal", &cfg);
        assert!(p.bindings.contains(&seq("a")));
        assert!(!p.bindings.contains(&seq("new")));
        cfg.bindings
            .get_mut("command")
            .unwrap()
            .insert(seq("new"), "message-info new".into());
        p.read_config(&cfg);
        assert!(!p.bindings.contains(&seq("new")));
        cfg.bindings
            .get_mut("normal")
            .unwrap()
            .insert(seq("new"), "message-info new".into());
        p.read_config(&cfg);
        assert!(p.bindings.contains(&seq("new")));
    }

    #[test]
    fn valid_key() {
        let cfg = test_config();
        let mut p = parser("prompt", &cfg);
        press(&mut p, &cfg, &[(A, Modifiers::CTRL), (X, Modifiers::CTRL)]);
        assert_eq!(
            executed(&mut p),
            vec![("message-info ctrla".to_string(), None)]
        );
        assert!(p.sequence().is_empty());
    }

    #[test]
    fn valid_key_on_mac_swaps_modifiers() {
        let mut cfg = test_config();
        cfg.platform = Platform::Mac;
        let mut p = parser("prompt", &cfg);
        press(&mut p, &cfg, &[(A, Modifiers::META)]);
        assert_eq!(
            executed(&mut p),
            vec![("message-info ctrla".to_string(), None)]
        );
    }

    #[test]
    fn valid_key_count() {
        let cfg = test_config();
        let mut p = parser("prompt", &cfg);
        press(&mut p, &cfg, &[(K5, NONE), (A, Modifiers::CTRL)]);
        assert_eq!(
            executed(&mut p),
            vec![("message-info ctrla".to_string(), Some(5))]
        );
    }

    #[test]
    fn invalid_keys() {
        let cfg = test_config();
        let cases: &[&[(Key, Modifiers)]] = &[
            &[(B, NONE), (C, NONE)],
            &[(A, Modifiers::CTRL | Modifiers::ALT)],
            &[(Key::SHIFT, Modifiers::SHIFT)],
        ];
        for keys in cases {
            let mut p = parser("prompt", &cfg);
            press(&mut p, &cfg, keys);
            assert!(executed(&mut p).is_empty(), "{keys:?}");
            assert!(p.sequence().is_empty());
        }
    }

    #[test]
    fn dry_run() {
        let cfg = test_config();
        let mut p = parser("prompt", &cfg);
        p.handle(&key_event(B, NONE), false, now(), &cfg);
        p.handle(&key_event(A, NONE), true, now(), &cfg);
        assert!(executed(&mut p).is_empty());
        assert!(!p.sequence().is_empty());
        let mut p = parser("prompt", &cfg);
        p.handle(&key_event(K9, NONE), true, now(), &cfg);
        assert!(p.count().is_empty());
    }

    #[test]
    fn invalid_key_aborts_chain() {
        let cfg = test_config();
        let mut p = parser("prompt", &cfg);
        press(&mut p, &cfg, &[(B, NONE), (Key::NIL, NONE)]);
        assert!(p.sequence().is_empty());
    }

    #[test]
    fn valid_keychain() {
        let cfg = test_config();
        let mut p = parser("prompt", &cfg);
        // 'x' maps to 'a' and executes; then the real chain.
        press(&mut p, &cfg, &[(X, NONE), (B, NONE), (A, NONE)]);
        let ex = executed(&mut p);
        assert_eq!(ex.last().unwrap(), &("message-info ba".to_string(), None));
        assert!(p.sequence().is_empty());
    }

    #[test]
    fn number_press() {
        let cfg = test_config();
        for (key, m, number) in [(K0, NONE, 0), (K1, NONE, 1), (K1, Modifiers::KEYPAD, 1)] {
            let mut p = parser("prompt", &cfg);
            press(&mut p, &cfg, &[(key, m)]);
            assert_eq!(
                executed(&mut p),
                vec![(format!("message-info {number}"), None)]
            );
            assert!(p.sequence().is_empty());
        }
    }

    #[test]
    fn number_press_keypad_binding_wins() {
        let mut cfg = test_config();
        cfg.bindings.insert(
            "normal".into(),
            [("2", "message-info 2"), ("<Num+2>", "message-info num-2")]
                .into_iter()
                .map(|(k, v)| (seq(k), v.to_string()))
                .collect(),
        );
        for (m, text) in [(NONE, "2"), (Modifiers::KEYPAD, "num-2")] {
            let mut p = parser("normal", &cfg);
            press(&mut p, &cfg, &[(K2, m)]);
            assert_eq!(
                executed(&mut p),
                vec![(format!("message-info {text}"), None)]
            );
        }
    }

    #[test]
    fn umlauts() {
        let mut cfg = test_config();
        cfg.bindings.insert(
            "normal".into(),
            [(seq("ü"), "message-info ü".to_string())]
                .into_iter()
                .collect(),
        );
        let mut p = parser("normal", &cfg);
        press(&mut p, &cfg, &[(Key(0xdc), NONE)]);
        assert_eq!(executed(&mut p), vec![("message-info ü".to_string(), None)]);
    }

    #[test]
    fn mapping() {
        let cfg = test_config();
        let mut p = parser("prompt", &cfg);
        press(&mut p, &cfg, &[(X, NONE)]);
        assert_eq!(executed(&mut p), vec![("message-info a".to_string(), None)]);
    }

    #[test]
    fn mapping_keypad() {
        let mut cfg = test_config();
        cfg.bindings.insert(
            "normal".into(),
            [(seq("a"), "nop".to_string())].into_iter().collect(),
        );
        cfg.key_mappings = [(seq("1"), seq("a"))].into_iter().collect();
        let mut p = parser("normal", &cfg);
        press(&mut p, &cfg, &[(K1, Modifiers::KEYPAD)]);
        assert_eq!(executed(&mut p), vec![("nop".to_string(), None)]);
    }

    #[test]
    fn binding_beats_mapping() {
        let cfg = test_config();
        let mut p = parser("prompt", &cfg);
        press(&mut p, &cfg, &[(B, NONE)]);
        assert!(executed(&mut p).is_empty());
    }

    #[test]
    fn mapping_in_key_chain() {
        let mut cfg = test_config();
        cfg.bindings.insert(
            "normal".into(),
            [(seq("aa"), "message-info aa".to_string())]
                .into_iter()
                .collect(),
        );
        let mut p = parser("normal", &cfg);
        press(&mut p, &cfg, &[(A, NONE), (X, NONE)]);
        assert_eq!(
            executed(&mut p),
            vec![("message-info aa".to_string(), None)]
        );
    }

    #[test]
    fn binding_with_shift() {
        let cfg = test_config();
        let mut p = parser("prompt", &cfg);
        press(
            &mut p,
            &cfg,
            &[
                (Y, NONE),
                (Key::SHIFT, Modifiers::SHIFT),
                (Y, Modifiers::SHIFT),
            ],
        );
        assert_eq!(executed(&mut p), vec![("yank -s".to_string(), None)]);
    }

    #[test]
    fn partial_before_full_match() {
        let mut cfg = test_config();
        cfg.bindings.insert(
            "normal".into(),
            [("ab", "message-info bar"), ("a", "message-info foo")]
                .into_iter()
                .map(|(k, v)| (seq(k), v.to_string()))
                .collect(),
        );
        let mut p = parser("normal", &cfg);
        press(&mut p, &cfg, &[(A, NONE)]);
        assert_eq!(
            executed(&mut p),
            vec![("message-info foo".to_string(), None)]
        );
    }

    #[test]
    fn counts() {
        let cfg = test_config();
        let mut p = parser("prompt", &cfg);
        press(&mut p, &cfg, &[(B, NONE), (A, NONE)]);
        assert_eq!(
            executed(&mut p),
            vec![("message-info ba".to_string(), None)]
        );

        let mut p = parser("prompt", &cfg);
        press(&mut p, &cfg, &[(K0, NONE), (B, NONE), (A, NONE)]);
        assert_eq!(
            executed(&mut p),
            vec![
                ("message-info 0".to_string(), None),
                ("message-info ba".to_string(), None)
            ]
        );

        let mut p = parser("prompt", &cfg);
        press(
            &mut p,
            &cfg,
            &[(K4, NONE), (K2, NONE), (B, NONE), (A, NONE)],
        );
        assert_eq!(
            executed(&mut p),
            vec![("message-info ba".to_string(), Some(42))]
        );
        assert!(p.sequence().is_empty());

        // Invalid chain "ccx" is ignored; then "ccc" with count 23 runs.
        let mut p = parser("prompt", &cfg);
        press(
            &mut p,
            &cfg,
            &[(K4, NONE), (K2, NONE), (C, NONE), (C, NONE), (X, NONE)],
        );
        assert!(executed(&mut p).is_empty());
        assert!(p.sequence().is_empty());
        press(
            &mut p,
            &cfg,
            &[(K2, NONE), (K3, NONE), (C, NONE), (C, NONE), (C, NONE)],
        );
        assert_eq!(
            executed(&mut p),
            vec![("message-info ccc".to_string(), Some(23))]
        );

        // Superscript two must not be treated as a digit (#3743).
        let mut p = parser("prompt", &cfg);
        press(&mut p, &cfg, &[(Key(0xb2), NONE), (B, NONE), (A, NONE)]);
        assert_eq!(
            executed(&mut p),
            vec![("message-info ba".to_string(), None)]
        );

        // Keystring updates while entering a count.
        let mut p = parser("prompt", &cfg);
        press(&mut p, &cfg, &[(K4, NONE), (K2, NONE)]);
        let updates: Vec<_> = p
            .take_events()
            .into_iter()
            .filter_map(|e| match e {
                ParserEvent::KeystringUpdated(s) => Some(s),
                _ => None,
            })
            .collect();
        assert_eq!(updates, vec!["4".to_string(), "42".to_string()]);

        // Numpad count.
        let mut p = parser("prompt", &cfg);
        press(
            &mut p,
            &cfg,
            &[
                (K4, Modifiers::KEYPAD),
                (K2, Modifiers::KEYPAD),
                (B, NONE),
                (A, NONE),
            ],
        );
        assert_eq!(
            executed(&mut p),
            vec![("message-info ba".to_string(), Some(42))]
        );
    }

    #[test]
    fn clear_keystring() {
        let cfg = test_config();
        let mut p = parser("normal", &cfg);
        p.set_sequence(seq("test"));
        p.count = "23".into();
        p.clear_keystring();
        assert_eq!(
            p.take_events(),
            vec![ParserEvent::KeystringUpdated(String::new())]
        );
        assert!(p.sequence().is_empty());
        assert!(p.count().is_empty());
        p.clear_keystring();
        assert!(p.take_events().is_empty());
    }

    #[test]
    fn respect_match_counts_config() {
        let mut cfg = test_config();
        cfg.match_counts = false;
        let mut p = parser("normal", &cfg);
        press(&mut p, &cfg, &[(K1, NONE)]);
        assert!(p.sequence().is_empty());
        assert!(p.count().is_empty());
    }

    #[test]
    fn count_limit_exceeded() {
        let cfg = test_config();
        let mut p = parser("normal", &cfg);
        let mut keys = vec![(K1, NONE); 25];
        keys.push((B, NONE));
        keys.push((A, NONE));
        press(&mut p, &cfg, &keys);
        let errors: Vec<_> = p
            .take_events()
            .into_iter()
            .filter(|e| matches!(e, ParserEvent::Error(_)))
            .collect();
        assert_eq!(errors.len(), 1);
        assert!(p.sequence().is_empty());
        assert!(p.count().is_empty());
    }

    #[test]
    fn normal_partial_timeout() {
        let mut cfg = test_config();
        cfg.partial_timeout = 100;
        let mut p = KeyParser::new("normal", ParserKind::Normal, false, true);
        p.read_config(&cfg);
        let t0 = now();
        p.handle(&key_event(B, NONE), false, t0, &cfg);
        assert_eq!(p.sequence(), &seq("b"));
        assert!(p.next_deadline().is_some());
        p.tick(t0 + Duration::from_millis(50));
        assert_eq!(p.sequence(), &seq("b"));
        p.tick(t0 + Duration::from_millis(100));
        assert!(p.sequence().is_empty());
        assert_eq!(
            p.take_events().last(),
            Some(&ParserEvent::KeystringUpdated(String::new()))
        );
    }

    #[test]
    fn normal_inhibited() {
        let cfg = test_config();
        let mut p = KeyParser::new("normal", ParserKind::Normal, false, true);
        p.read_config(&cfg);
        let t0 = now();
        p.set_inhibited_timeout(Duration::from_millis(100), t0);
        assert_eq!(
            p.handle(
                &key_event(A, NONE),
                false,
                t0 + Duration::from_millis(10),
                &cfg
            ),
            SequenceMatch::NoMatch
        );
        assert!(executed(&mut p).is_empty());
        p.tick(t0 + Duration::from_millis(100));
        assert_eq!(
            p.handle(
                &key_event(A, NONE),
                false,
                t0 + Duration::from_millis(110),
                &cfg
            ),
            SequenceMatch::ExactMatch
        );
        assert_eq!(executed(&mut p), vec![("message-info a".to_string(), None)]);
    }

    #[test]
    fn defaults_load() {
        let cfg = InputConfig::with_defaults();
        assert!(cfg.bindings["normal"].len() > 150);
        assert_eq!(cfg.bindings["normal"][&seq("gg")], "scroll-to-perc 0");
        assert_eq!(cfg.bindings["insert"][&seq("<Escape>")], "mode-leave");
        assert_eq!(cfg.bindings["command"][&seq("<Return>")], "command-accept");
        let mut p = KeyParser::new("normal", ParserKind::Normal, false, true);
        p.read_config(&cfg);
        press(&mut p, &cfg, &[(Key(0x47), Modifiers::SHIFT)]);
        assert_eq!(executed(&mut p), vec![("scroll-to-perc".to_string(), None)]);
    }

    #[test]
    fn register_parser() {
        let mut cfg = test_config();
        cfg.bindings.insert(
            "register".into(),
            [(seq("<Escape>"), "mode-leave".to_string())]
                .into_iter()
                .collect(),
        );
        let mut p = KeyParser::new(
            "set_mark",
            ParserKind::Register {
                register_mode: "set_mark".into(),
            },
            false,
            false,
        );
        p.read_config(&cfg);
        assert_eq!(
            p.handle(&key_event(Key::ESCAPE, NONE), false, now(), &cfg),
            SequenceMatch::ExactMatch
        );
        assert_eq!(executed(&mut p), vec![("mode-leave".to_string(), None)]);
        // A special key that is not bound passes through.
        assert_eq!(
            p.handle(&key_event(Key::LEFT, NONE), false, now(), &cfg),
            SequenceMatch::NoMatch
        );
        assert!(
            p.take_events()
                .iter()
                .all(|e| matches!(e, ParserEvent::KeystringUpdated(_)))
        );
        // A plain key is the register name.
        assert_eq!(
            p.handle(&key_event(A, NONE), false, now(), &cfg),
            SequenceMatch::ExactMatch
        );
        let events: Vec<_> = p
            .take_events()
            .into_iter()
            .filter(|e| !matches!(e, ParserEvent::KeystringUpdated(_)))
            .collect();
        assert_eq!(
            events,
            vec![
                ParserEvent::RegisterKey {
                    mode: "set_mark".into(),
                    key: "a".into()
                },
                ParserEvent::RequestLeave {
                    mode: "set_mark".into(),
                    reason: "valid register key".into(),
                    maybe: true
                },
            ]
        );
    }
}
