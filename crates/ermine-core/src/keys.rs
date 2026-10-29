//! Keys, modifiers, key sequences and the `<Ctrl-x>` binding syntax.
//!
//! Port of qutebrowser's `keyinput/keyutils.py` without Qt. Key codes deliberately mirror
//! `Qt::Key` values so bindings in existing qutebrowser configs parse and print identically
//! (`a`, `A`, `<Ctrl+a>`, `<Shift+Tab>`, `<Escape>`, `<Num+2>`, `<AltGr+Œ>` ...).

use std::fmt;

/// A key code. Printable Latin-1 keys use their (uppercased) codepoint, other Unicode keys
/// their codepoint, and named keys live in the `0x0100_0000` range like `Qt::Key`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Key(pub u32);

/// Keyboard modifier bit set (`Qt::KeyboardModifier` values).
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct Modifiers(pub u32);

impl Modifiers {
    pub const NONE: Modifiers = Modifiers(0);
    pub const SHIFT: Modifiers = Modifiers(0x0200_0000);
    pub const CTRL: Modifiers = Modifiers(0x0400_0000);
    pub const ALT: Modifiers = Modifiers(0x0800_0000);
    pub const META: Modifiers = Modifiers(0x1000_0000);
    pub const KEYPAD: Modifiers = Modifiers(0x2000_0000);
    pub const GROUP_SWITCH: Modifiers = Modifiers(0x4000_0000);
    pub const MASK: Modifiers = Modifiers(0xfe00_0000);

    pub const fn contains(self, other: Modifiers) -> bool {
        self.0 & other.0 == other.0
    }
    pub const fn intersects(self, other: Modifiers) -> bool {
        self.0 & other.0 != 0
    }
    pub const fn without(self, other: Modifiers) -> Modifiers {
        Modifiers(self.0 & !other.0)
    }
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl std::ops::BitOr for Modifiers {
    type Output = Modifiers;
    fn bitor(self, rhs: Modifiers) -> Modifiers {
        Modifiers(self.0 | rhs.0)
    }
}
impl std::ops::BitOrAssign for Modifiers {
    fn bitor_assign(&mut self, rhs: Modifiers) {
        self.0 |= rhs.0;
    }
}

impl fmt::Debug for Modifiers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_empty() {
            return write!(f, "NoModifier");
        }
        let mut parts = Vec::new();
        for (m, name) in MODIFIER_NAMES {
            if self.contains(*m) {
                parts.push(*name);
            }
        }
        write!(f, "{}", parts.join("|"))
    }
}

/// Modifier print order used by Qt's portable key sequence text.
const MODIFIER_NAMES: &[(Modifiers, &str)] = &[
    (Modifiers::META, "Meta"),
    (Modifiers::CTRL, "Ctrl"),
    (Modifiers::ALT, "Alt"),
    (Modifiers::SHIFT, "Shift"),
    (Modifiers::KEYPAD, "Num"),
];

macro_rules! named_keys {
    ($( $name:ident = $code:expr, $text:expr ;)*) => {
        impl Key {
            $( pub const $name: Key = Key($code); )*
        }
        /// (key, canonical name) for keys that print as `<Name>`.
        const NAMED_KEYS: &[(Key, &str)] = &[ $( (Key::$name, $text), )* ];
    };
}

named_keys! {
    NIL = 0, "nil";
    SPACE = 0x20, "Space";
    ESCAPE = 0x0100_0000, "Escape";
    TAB = 0x0100_0001, "Tab";
    BACKTAB = 0x0100_0002, "Backtab";
    BACKSPACE = 0x0100_0003, "Backspace";
    RETURN = 0x0100_0004, "Return";
    ENTER = 0x0100_0005, "Enter";
    INSERT = 0x0100_0006, "Ins";
    DELETE = 0x0100_0007, "Del";
    PAUSE = 0x0100_0008, "Pause";
    PRINT = 0x0100_0009, "Print";
    SYSREQ = 0x0100_000a, "SysReq";
    CLEAR = 0x0100_000b, "Clear";
    HOME = 0x0100_0010, "Home";
    END = 0x0100_0011, "End";
    LEFT = 0x0100_0012, "Left";
    UP = 0x0100_0013, "Up";
    RIGHT = 0x0100_0014, "Right";
    DOWN = 0x0100_0015, "Down";
    PAGE_UP = 0x0100_0016, "PgUp";
    PAGE_DOWN = 0x0100_0017, "PgDown";
    SHIFT = 0x0100_0020, "Shift";
    CONTROL = 0x0100_0021, "Control";
    META = 0x0100_0022, "Meta";
    ALT = 0x0100_0023, "Alt";
    CAPS_LOCK = 0x0100_0024, "CapsLock";
    NUM_LOCK = 0x0100_0025, "NumLock";
    SCROLL_LOCK = 0x0100_0026, "ScrollLock";
    F1 = 0x0100_0030, "F1";
    F2 = 0x0100_0031, "F2";
    F3 = 0x0100_0032, "F3";
    F4 = 0x0100_0033, "F4";
    F5 = 0x0100_0034, "F5";
    F6 = 0x0100_0035, "F6";
    F7 = 0x0100_0036, "F7";
    F8 = 0x0100_0037, "F8";
    F9 = 0x0100_0038, "F9";
    F10 = 0x0100_0039, "F10";
    F11 = 0x0100_003a, "F11";
    F12 = 0x0100_003b, "F12";
    F13 = 0x0100_003c, "F13";
    F14 = 0x0100_003d, "F14";
    F15 = 0x0100_003e, "F15";
    F16 = 0x0100_003f, "F16";
    F17 = 0x0100_0040, "F17";
    F18 = 0x0100_0041, "F18";
    F19 = 0x0100_0042, "F19";
    F20 = 0x0100_0043, "F20";
    F21 = 0x0100_0044, "F21";
    F22 = 0x0100_0045, "F22";
    F23 = 0x0100_0046, "F23";
    F24 = 0x0100_0047, "F24";
    SUPER_L = 0x0100_0053, "Super L";
    SUPER_R = 0x0100_0054, "Super R";
    MENU = 0x0100_0055, "Menu";
    HYPER_L = 0x0100_0056, "Hyper L";
    HYPER_R = 0x0100_0057, "Hyper R";
    HELP = 0x0100_0058, "Help";
    DIRECTION_L = 0x0100_0059, "Direction L";
    DIRECTION_R = 0x0100_0060, "Direction R";
    BACK = 0x0100_0061, "Back";
    FORWARD = 0x0100_0062, "Forward";
    STOP = 0x0100_0063, "Stop";
    REFRESH = 0x0100_0064, "Refresh";
    VOLUME_DOWN = 0x0100_0070, "Volume Down";
    VOLUME_MUTE = 0x0100_0071, "Volume Mute";
    VOLUME_UP = 0x0100_0072, "Volume Up";
    MEDIA_PLAY = 0x0100_0080, "Media Play";
    MEDIA_STOP = 0x0100_0081, "Media Stop";
    MEDIA_PREVIOUS = 0x0100_0082, "Media Previous";
    MEDIA_NEXT = 0x0100_0083, "Media Next";
    MEDIA_RECORD = 0x0100_0084, "Media Record";
    MEDIA_PAUSE = 0x0100_0085, "Media Pause";
    MEDIA_TOGGLE_PLAY_PAUSE = 0x0100_0086, "Toggle Media Play/Pause";
    HOME_PAGE = 0x0100_0090, "Home Page";
    FAVORITES = 0x0100_0091, "Favorites";
    SEARCH = 0x0100_0092, "Search";
    STANDBY = 0x0100_0093, "Standby";
    OPEN_URL = 0x0100_0094, "Open URL";
    LAUNCH_MAIL = 0x0100_00a0, "Launch Mail";
    LAUNCH_MEDIA = 0x0100_00a1, "Launch Media";
    ALT_GR = 0x0100_1103, "AltGr";
    MULTI_KEY = 0x0100_1120, "Multi key";
    MODE_SWITCH = 0x0100_117e, "Mode switch";
    MEDIA_LAST = 0x0100_ffff, "Media Last";
    UNKNOWN = 0x01ff_ffff, "Unknown";
}

/// Alternative spellings accepted when parsing (Qt accepts these too).
const KEY_ALIASES: &[(&str, Key)] = &[
    ("esc", Key::ESCAPE),
    ("insert", Key::INSERT),
    ("delete", Key::DELETE),
    ("pageup", Key::PAGE_UP),
    ("pagedown", Key::PAGE_DOWN),
    ("ctrl", Key::CONTROL),
    ("super_l", Key::SUPER_L),
    ("super_r", Key::SUPER_R),
    ("hyper_l", Key::HYPER_L),
    ("hyper_r", Key::HYPER_R),
    ("direction_l", Key::DIRECTION_L),
    ("direction_r", Key::DIRECTION_R),
    ("mode_switch", Key::MODE_SWITCH),
];

/// Modifier *keys* and the modifier bit they correspond to.
const MODIFIER_KEYS: &[(Key, Modifiers)] = &[
    (Key::SHIFT, Modifiers::SHIFT),
    (Key::CONTROL, Modifiers::CTRL),
    (Key::ALT, Modifiers::ALT),
    (Key::META, Modifiers::META),
    (Key::ALT_GR, Modifiers::GROUP_SWITCH),
    (Key::MODE_SWITCH, Modifiers::GROUP_SWITCH),
];

impl Key {
    /// Key for a character as it appears on the keyboard (`'a'` and `'A'` are both `Key(0x41)`).
    pub fn from_char(c: char) -> Key {
        Key(uppercase_single(c) as u32)
    }

    /// Printable in the `Qt::Key` sense: Latin-1 and not space/nil. Higher Unicode keys count
    /// as "special" and print as `<Œ>`; this mirrors qutebrowser so configs stay compatible.
    pub fn is_printable(self) -> bool {
        self.0 <= 0xff && self != Key::SPACE && self != Key::NIL
    }

    pub fn is_named(self) -> bool {
        NAMED_KEYS.iter().any(|(k, _)| *k == self)
    }

    /// Modifier bit for modifier keys (Shift, Control, Alt, Meta, AltGr, Mode_switch).
    pub fn modifier_bit(self) -> Option<Modifiers> {
        MODIFIER_KEYS
            .iter()
            .find(|(k, _)| *k == self)
            .map(|(_, m)| *m)
    }

    pub fn is_modifier_key(self) -> bool {
        self.modifier_bit().is_some()
    }

    fn name(self) -> String {
        if let Some((_, name)) = NAMED_KEYS.iter().find(|(k, _)| *k == self) {
            return (*name).to_string();
        }
        match char::from_u32(self.0) {
            Some(c) if self.0 <= 0xff => uppercase_single(c).to_string(),
            Some(c) => c.to_string(),
            None => format!("0x{:x}", self.0),
        }
    }

    fn from_name(name: &str) -> Option<Key> {
        let lower = name.to_lowercase();
        let mut chars = name.chars();
        if let (Some(c), None) = (chars.next(), chars.next()) {
            return Some(Key::from_char(c));
        }
        NAMED_KEYS
            .iter()
            .find(|(_, n)| n.to_lowercase() == lower)
            .map(|(k, _)| *k)
            .or_else(|| {
                KEY_ALIASES
                    .iter()
                    .find(|(n, _)| *n == lower)
                    .map(|(_, k)| *k)
            })
    }
}

/// Uppercase a char if that is a single char, else keep it (`ß` stays `ß`, like `QChar::toUpper`).
fn uppercase_single(c: char) -> char {
    let mut up = c.to_uppercase();
    match (up.next(), up.next()) {
        (Some(u), None) => u,
        _ => c,
    }
}

impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Key({})", self.name())
    }
}

/// Error for strings that cannot be parsed as a key sequence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyParseError {
    pub keystr: Option<String>,
    pub error: String,
}

impl KeyParseError {
    fn new(keystr: Option<&str>, error: impl Into<String>) -> Self {
        Self {
            keystr: keystr.map(str::to_string),
            error: error.into(),
        }
    }
}

impl fmt::Display for KeyParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.keystr {
            Some(k) => write!(f, "Could not parse {k:?}: {}", self.error),
            None => write!(f, "Could not parse keystring: {}", self.error),
        }
    }
}

impl std::error::Error for KeyParseError {}

/// A key with modifiers: one element of a key sequence.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyInfo {
    pub key: Key,
    pub modifiers: Modifiers,
}

impl PartialOrd for KeyInfo {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for KeyInfo {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.combined().cmp(&other.combined())
    }
}

impl KeyInfo {
    pub const fn new(key: Key, modifiers: Modifiers) -> Self {
        Self { key, modifiers }
    }

    pub const fn plain(key: Key) -> Self {
        Self {
            key,
            modifiers: Modifiers::NONE,
        }
    }

    /// Qt-style `key | modifiers` integer; used for ordering.
    fn combined(self) -> u32 {
        self.key.0 | self.modifiers.0
    }

    /// Whether this needs `<...>` syntax.
    pub fn is_special(self) -> bool {
        !(self.key.is_printable()
            && (self.modifiers == Modifiers::SHIFT || self.modifiers == Modifiers::NONE))
    }

    pub fn is_modifier_key(self) -> bool {
        self.key.is_modifier_key()
    }

    pub fn with_stripped_modifiers(self, modifiers: Modifiers) -> KeyInfo {
        KeyInfo {
            key: self.key,
            modifiers: self.modifiers.without(modifiers),
        }
    }

    /// The text this key would type, e.g. for filtering hints.
    pub fn text(self) -> String {
        match self.key {
            Key::SPACE => return " ".into(),
            Key::TAB => return "\t".into(),
            Key::BACKSPACE => return "\u{8}".into(),
            Key::RETURN | Key::ENTER => return "\r".into(),
            Key::ESCAPE => return "\u{1b}".into(),
            _ => {}
        }
        if !self.key.is_printable() {
            return String::new();
        }
        let text = self.key.name();
        if self.modifiers.contains(Modifiers::SHIFT) {
            text
        } else {
            text.to_lowercase()
        }
    }
}

fn modifiers_to_string(modifiers: Modifiers) -> String {
    let mut out = String::new();
    let mut modifiers = modifiers;
    if modifiers.contains(Modifiers::GROUP_SWITCH) {
        modifiers = modifiers.without(Modifiers::GROUP_SWITCH);
        out.push_str("AltGr+");
    }
    for (m, name) in MODIFIER_NAMES {
        if modifiers.contains(*m) {
            out.push_str(name);
            out.push('+');
        }
    }
    out
}

impl fmt::Display for KeyInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut key_string = self.key.name();
        let mut modifiers = self.modifiers;
        if let Some(bit) = self.key.modifier_bit() {
            // Don't print e.g. <Shift+Shift>.
            modifiers = modifiers.without(bit);
        } else if self.key.is_printable() {
            if self.modifiers == Modifiers::SHIFT {
                return f.write_str(&key_string.to_uppercase());
            } else if self.modifiers == Modifiers::NONE {
                return f.write_str(&key_string.to_lowercase());
            }
            // Special syntax, but <Ctrl+a> instead of <Ctrl+A>.
            key_string = key_string.to_lowercase();
        }
        write!(f, "<{}{}>", modifiers_to_string(modifiers), key_string)
    }
}

impl fmt::Debug for KeyInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "KeyInfo({self})")
    }
}

/// A key press as delivered by the engine or window system, before sequence normalization.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    pub key: Key,
    pub modifiers: Modifiers,
    /// Text the key produces (empty for non-printable keys).
    pub text: String,
}

impl KeyEvent {
    pub fn new(key: Key, modifiers: Modifiers, text: impl Into<String>) -> Self {
        Self {
            key,
            modifiers,
            text: text.into(),
        }
    }

    /// Event for a `KeyInfo`, with the text it would type (the inverse of `KeyInfo::text`).
    pub fn from_info(info: KeyInfo) -> Self {
        Self {
            key: info.key,
            modifiers: info.modifiers,
            text: info.text(),
        }
    }

    pub fn info(&self) -> KeyInfo {
        KeyInfo::new(self.key, self.modifiers)
    }
}

/// Which platform's modifier conventions to apply when appending events.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Mac,
    Other,
}

impl Platform {
    pub const fn current() -> Platform {
        if cfg!(target_os = "macos") {
            Platform::Mac
        } else {
            Platform::Other
        }
    }
}

/// A sequence of key presses, e.g. `gg` or `<Ctrl-x>o`.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct KeySequence {
    keys: Vec<KeyInfo>,
}

/// Result of matching an entered sequence against a configured one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SequenceMatch {
    NoMatch,
    PartialMatch,
    ExactMatch,
}

impl KeySequence {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_keys(keys: impl IntoIterator<Item = KeyInfo>) -> Result<Self, KeyParseError> {
        let seq = Self {
            keys: keys.into_iter().collect(),
        };
        seq.validate(None)?;
        Ok(seq)
    }

    pub fn len(&self) -> usize {
        self.keys.len()
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &KeyInfo> {
        self.keys.iter()
    }

    pub fn keys(&self) -> &[KeyInfo] {
        &self.keys
    }

    pub fn last(&self) -> Option<&KeyInfo> {
        self.keys.last()
    }

    pub fn slice(&self, range: std::ops::Range<usize>) -> KeySequence {
        KeySequence {
            keys: self.keys[range].to_vec(),
        }
    }

    /// All but the last key.
    pub fn without_last(&self) -> KeySequence {
        let n = self.keys.len().saturating_sub(1);
        self.slice(0..n)
    }

    fn validate(&self, keystr: Option<&str>) -> Result<(), KeyParseError> {
        for info in &self.keys {
            if info.key < Key::SPACE || info.key >= Key::UNKNOWN {
                return Err(KeyParseError::new(keystr, "Got invalid key!"));
            }
        }
        Ok(())
    }

    /// Match `self` (entered) against `other` (configured).
    pub fn matches(&self, other: &KeySequence) -> SequenceMatch {
        if self.keys.len() > other.keys.len() {
            return SequenceMatch::NoMatch;
        }
        if self.keys.iter().zip(&other.keys).any(|(a, b)| a != b) {
            return SequenceMatch::NoMatch;
        }
        if self.keys.len() == other.keys.len() {
            SequenceMatch::ExactMatch
        } else {
            SequenceMatch::PartialMatch
        }
    }

    /// New sequence with the event appended, applying qutebrowser's normalization rules:
    /// drop AltGr, Shift+Backtab -> Shift+Tab, drop Shift for symbols, swap Ctrl/Meta on macOS.
    pub fn append_event(
        &self,
        ev: &KeyEvent,
        platform: Platform,
    ) -> Result<KeySequence, KeyParseError> {
        let mut key = ev.key;
        if key == Key::NIL {
            return Err(KeyParseError::new(None, "Got nil key!"));
        }
        let mut modifiers = ev.modifiers.without(Modifiers::GROUP_SWITCH);

        if modifiers.contains(Modifiers::SHIFT) && key == Key::BACKTAB {
            key = Key::TAB;
        }

        // Shift-: should match a ":" binding, but Shift-A must not match "a".
        if modifiers == Modifiers::SHIFT && key.is_printable() && !is_upper(&ev.text) {
            modifiers = Modifiers::NONE;
        }
        modifiers = drop_symbol_shift(key, modifiers);

        if platform == Platform::Mac {
            let ctrl = modifiers.contains(Modifiers::CTRL);
            let meta = modifiers.contains(Modifiers::META);
            if ctrl && !meta {
                modifiers = modifiers.without(Modifiers::CTRL) | Modifiers::META;
            } else if meta && !ctrl {
                modifiers = modifiers.without(Modifiers::META) | Modifiers::CTRL;
            }
        }

        let mut keys = self.keys.clone();
        keys.push(KeyInfo::new(key, modifiers));
        let seq = KeySequence { keys };
        seq.validate(None)?;
        Ok(seq)
    }

    /// Strip optional modifiers (keypad) from all keys.
    pub fn strip_modifiers(&self) -> KeySequence {
        KeySequence {
            keys: self
                .keys
                .iter()
                .map(|k| k.with_stripped_modifiers(Modifiers::KEYPAD))
                .collect(),
        }
    }

    /// Apply `bindings.key_mappings`: each single key that is a mapping key is replaced.
    pub fn with_mappings<'a>(
        &self,
        mappings: impl Fn(&KeySequence) -> Option<&'a KeySequence>,
    ) -> KeySequence {
        let mut keys = Vec::with_capacity(self.keys.len());
        for info in &self.keys {
            let single = KeySequence { keys: vec![*info] };
            match mappings(&single) {
                Some(mapped) => keys.extend(mapped.keys.iter().copied()),
                None => keys.push(*info),
            }
        }
        KeySequence { keys }
    }

    /// Parse a keystring like `<Ctrl-x>` or `xyz`.
    pub fn parse(keystr: &str) -> Result<KeySequence, KeyParseError> {
        let mut keys = Vec::new();
        for part in split_keystring(keystr) {
            keys.push(parse_part(&part).map_err(|e| KeyParseError::new(Some(keystr), e))?);
        }
        let seq = KeySequence { keys };
        seq.validate(Some(keystr))?;
        Ok(seq)
    }
}

/// Python's `str.isupper()`: at least one cased char and no lowercase ones.
fn is_upper(s: &str) -> bool {
    let mut cased = false;
    for c in s.chars() {
        if c.is_lowercase() {
            return false;
        }
        if c.is_uppercase() {
            cased = true;
        }
    }
    cased
}

/// Split `a<Ctrl+a>b` into normalized parts: `["a", "ctrl+a", "b"]`.
/// Mirrors `_parse_keystring` including its handling of stray `<` and `>`.
pub(crate) fn split_keystring(keystr: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut key = String::new();
    let mut special = false;
    for c in keystr.chars() {
        if c == '>' {
            if special {
                parts.push(normalize_special(&key));
                key.clear();
                special = false;
            } else {
                parts.push(">".into());
            }
        } else if c == '<' {
            special = true;
        } else if special {
            key.push(c);
        } else {
            parts.push(single_key_part(c));
        }
    }
    if special {
        parts.push("<".into());
        for c in key.chars() {
            parts.push(single_key_part(c));
        }
    }
    parts
}

fn single_key_part(c: char) -> String {
    if c.is_uppercase() {
        format!("Shift+{c}")
    } else {
        c.to_string()
    }
}

/// Normalize `Ctrl-Q` / `Control+q` / `Cmd-q` to `ctrl+q` / `meta+q`.
fn normalize_special(keystr: &str) -> String {
    let mut s = keystr.to_lowercase();
    for (orig, repl) in [
        ("control", "ctrl"),
        ("windows", "meta"),
        ("mod4", "meta"),
        ("command", "meta"),
        ("cmd", "meta"),
        ("super", "meta"),
        ("mod1", "alt"),
        ("less", "<"),
        ("greater", ">"),
    ] {
        s = s.replace(orig, repl);
    }
    for m in ["ctrl", "meta", "alt", "shift", "num"] {
        s = s.replace(&format!("{m}-"), &format!("{m}+"));
    }
    s
}

/// Parse one normalized part (`a`, `Shift+A`, `ctrl+x`, `meta++`, `escape`).
fn parse_part(part: &str) -> Result<KeyInfo, String> {
    let mut chars = part.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        return single_char_key(c, Modifiers::NONE);
    }
    // "meta++" is Meta plus the '+' key; a lone trailing '+' ("ctrl+") is invalid.
    let (mods_str, key_str) = if let Some(stripped) = part.strip_suffix("++") {
        (stripped, "+")
    } else if part.ends_with('+') {
        return Err(format!("Invalid key part {part:?}"));
    } else {
        match part.rfind('+') {
            Some(i) => (&part[..i], &part[i + 1..]),
            None => ("", part),
        }
    };
    let mut modifiers = Modifiers::NONE;
    if !mods_str.is_empty() {
        for m in mods_str.split('+') {
            modifiers |= match m.to_lowercase().as_str() {
                "ctrl" => Modifiers::CTRL,
                "shift" => Modifiers::SHIFT,
                "alt" => Modifiers::ALT,
                "meta" => Modifiers::META,
                "num" => Modifiers::KEYPAD,
                "" => return Err(format!("Invalid key part {part:?}")),
                other => return Err(format!("Unknown modifier {other:?}")),
            };
        }
    }
    if key_str.is_empty() {
        return Err(format!("Invalid key part {part:?}"));
    }
    let mut kc = key_str.chars();
    if let (Some(c), None) = (kc.next(), kc.next()) {
        return single_char_key(c, modifiers);
    }
    match Key::from_name(key_str) {
        Some(key) => Ok(KeyInfo::new(key, modifiers)),
        None => Err(format!("Unknown key {key_str:?}")),
    }
}

fn single_char_key(c: char, modifiers: Modifiers) -> Result<KeyInfo, String> {
    if (c as u32) > 0xffff {
        // Qt cannot represent non-BMP keys in a QKeySequence; keep parity.
        return Err(format!("Key {c:?} is outside the BMP"));
    }
    let key = Key::from_char(c);
    // `<Meta-Shift-?>` is `<Meta-?>` (see `drop_symbol_shift`), and `<Shift-?>` is `?`, as a
    // keypress becomes in `append_event`. Only symbols that Shift types on a US layout:
    // `<Meta-Shift-1>` must not become `<Meta-1>`, nor `<Shift-1>` become `1`.
    let modifiers = if !"~!@#$%^&*()_+{}|:\"<>?".contains(c) {
        modifiers
    } else if modifiers == Modifiers::SHIFT {
        Modifiers::NONE
    } else {
        drop_symbol_shift(key, modifiers)
    };
    Ok(KeyInfo::new(key, modifiers))
}

/// Ermine: with another modifier held, Shift on a symbol is already in the key: Cmd+Shift+/
/// arrives as Meta+Shift+`?`, and must match `<Meta-?>` (qutebrowser drops Shift only when it
/// is the sole modifier, so its `<Ctrl-?>`-style bindings never fire from a keyboard). Key
/// events go through this for every uncased key, since the key is already the shifted
/// character; letters keep Shift: `<Meta-Shift-a>` is not `<Meta-a>`.
fn drop_symbol_shift(key: Key, modifiers: Modifiers) -> Modifiers {
    let uncased = char::from_u32(key.0).is_some_and(|c| {
        c.to_lowercase().eq(std::iter::once(c)) && c.to_uppercase().eq(std::iter::once(c))
    });
    if modifiers.contains(Modifiers::SHIFT)
        && modifiers != Modifiers::SHIFT
        && key.is_printable()
        && uncased
    {
        modifiers.without(Modifiers::SHIFT)
    } else {
        modifiers
    }
}

impl fmt::Display for KeySequence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for k in &self.keys {
            write!(f, "{k}")?;
        }
        Ok(())
    }
}

impl fmt::Debug for KeySequence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "KeySequence({self})")
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn seq(s: &str) -> KeySequence {
        KeySequence::parse(s).unwrap_or_else(|e| panic!("{e}"))
    }
    fn info(key: Key, m: Modifiers) -> KeyInfo {
        KeyInfo::new(key, m)
    }
    const A: Key = Key(0x41);
    const B: Key = Key(0x42);
    const X: Key = Key(0x58);
    const Y: Key = Key(0x59);
    const Z: Key = Key(0x5a);
    const COLON: Key = Key(0x3a);

    #[test]
    fn key_info_str() {
        let cases: &[(Key, Modifiers, &str)] = &[
            (A, Modifiers::NONE, "a"),
            (A, Modifiers::SHIFT, "A"),
            (Key::SPACE, Modifiers::NONE, "<Space>"),
            (Key::SPACE, Modifiers::SHIFT, "<Shift+Space>"),
            (Key::TAB, Modifiers::SHIFT, "<Shift+Tab>"),
            (A, Modifiers::CTRL, "<Ctrl+a>"),
            (A, Modifiers::CTRL | Modifiers::SHIFT, "<Ctrl+Shift+a>"),
            (
                A,
                Modifiers::CTRL | Modifiers::ALT | Modifiers::META | Modifiers::SHIFT,
                "<Meta+Ctrl+Alt+Shift+a>",
            ),
            (Key(0x152), Modifiers::NONE, "<Œ>"),
            (Key(0x152), Modifiers::SHIFT, "<Shift+Œ>"),
            (Key(0x152), Modifiers::GROUP_SWITCH, "<AltGr+Œ>"),
            (
                Key(0x152),
                Modifiers::GROUP_SWITCH | Modifiers::SHIFT,
                "<AltGr+Shift+Œ>",
            ),
            (Key::SHIFT, Modifiers::SHIFT, "<Shift>"),
            (
                Key::SHIFT,
                Modifiers::SHIFT | Modifiers::CTRL,
                "<Ctrl+Shift>",
            ),
            (Key::ALT, Modifiers::ALT, "<Alt>"),
            (
                Key::SHIFT,
                Modifiers::GROUP_SWITCH | Modifiers::SHIFT,
                "<AltGr+Shift>",
            ),
            (Key::ALT_GR, Modifiers::GROUP_SWITCH, "<AltGr>"),
            (Key::ESCAPE, Modifiers::NONE, "<Escape>"),
            (Key::PAGE_UP, Modifiers::CTRL, "<Ctrl+PgUp>"),
            (Key(0xff), Modifiers::NONE, "ÿ"),
            (Key(0xdf), Modifiers::NONE, "ß"),
            (Key(0x1f3fb), Modifiers::NONE, "<🏻>"),
        ];
        for (key, m, expected) in cases {
            assert_eq!(info(*key, *m).to_string(), *expected, "{key:?} {m:?}");
        }
    }

    #[test]
    fn key_info_text() {
        assert_eq!(info(A, Modifiers::NONE).text(), "a");
        assert_eq!(info(A, Modifiers::SHIFT).text(), "A");
        assert_eq!(info(Key(0xdc), Modifiers::NONE).text(), "ü");
        assert_eq!(info(Key(0xdc), Modifiers::SHIFT).text(), "Ü");
        assert_eq!(info(Key(0xff), Modifiers::NONE).text(), "ÿ");
        assert_eq!(info(Key::SPACE, Modifiers::NONE).text(), " ");
        assert_eq!(info(Key::RETURN, Modifiers::NONE).text(), "\r");
        assert_eq!(info(Key::ESCAPE, Modifiers::NONE).text(), "\u{1b}");
        assert_eq!(info(Key::LEFT, Modifiers::NONE).text(), "");
        assert_eq!(info(COLON, Modifiers::SHIFT).text(), ":");
    }

    #[test]
    fn surrogate_sequences() {
        let s = KeySequence::from_keys([
            info(Key::SHIFT, Modifiers::NONE),
            info(Key(0x29df6), Modifiers::NONE),
        ])
        .unwrap();
        assert_eq!(s.to_string(), "<Shift><𩷶>");
        let s = KeySequence::from_keys(
            [0x1f468, 0x200d, 0x1f468, 0x200d, 0x1f466].map(|c| info(Key(c), Modifiers::NONE)),
        )
        .unwrap();
        assert_eq!(s.to_string(), "<👨><‍><👨><‍><👦>");
    }

    #[test]
    fn parse_error_display() {
        assert_eq!(
            KeyParseError::new(Some("foo"), "error").to_string(),
            "Could not parse \"foo\": error"
        );
        assert_eq!(
            KeyParseError::new(None, "error").to_string(),
            "Could not parse keystring: error"
        );
    }

    #[test]
    fn split_keystr() {
        let cases: &[(&str, &[&str])] = &[
            ("a", &["a"]),
            ("ab", &["a", "b"]),
            ("a<", &["a", "<"]),
            ("a>", &["a", ">"]),
            ("<a", &["<", "a"]),
            (">a", &[">", "a"]),
            ("aA", &["a", "Shift+A"]),
            ("a<Ctrl+a>b", &["a", "ctrl+a", "b"]),
            ("<Ctrl+a>a", &["ctrl+a", "a"]),
            ("a<Ctrl+a>", &["a", "ctrl+a"]),
            ("<Ctrl-a>", &["ctrl+a"]),
            ("<Num-a>", &["num+a"]),
        ];
        for (input, expected) in cases {
            assert_eq!(split_keystring(input), *expected, "{input}");
        }
    }

    #[test]
    fn init_unknown() {
        assert!(KeySequence::from_keys([info(Key::UNKNOWN, Modifiers::NONE)]).is_err());
        assert!(KeySequence::from_keys([info(Key::NIL, Modifiers::NONE)]).is_err());
        assert!(KeySequence::parse("\u{1f}").is_err());
    }

    #[test]
    fn str_normalization() {
        let cases = [
            ("<Control+x>", "<Ctrl+x>"),
            ("<Windows+x>", "<Meta+x>"),
            ("<Super+x>", "<Meta+x>"),
            ("<Mod4+x>", "<Meta+x>"),
            ("<Command+x>", "<Meta+x>"),
            ("<Cmd+x>", "<Meta+x>"),
            ("<Mod1+x>", "<Alt+x>"),
            ("<Control-->", "<Ctrl+->"),
            ("<Windows++>", "<Meta++>"),
            ("<ctrl-x>", "<Ctrl+x>"),
            ("<control+x>", "<Ctrl+x>"),
            ("<a>b", "ab"),
            ("<Escape>", "<Escape>"),
            ("<Esc>", "<Escape>"),
            ("<Ctrl-PgDown>", "<Ctrl+PgDown>"),
            ("<Shift-Ins>", "<Shift+Ins>"),
            ("<Shift-Insert>", "<Shift+Ins>"),
            ("<Ctrl-Return>", "<Ctrl+Return>"),
            ("<Back>", "<Back>"),
            ("<F12>", "<F12>"),
            ("gg", "gg"),
            ("yY", "yY"),
            ("ü", "ü"),
            ("<Ctrl-Shift-Tab>", "<Ctrl+Shift+Tab>"),
            ("<Ctrl-+>", "<Ctrl++>"),
            ("<Ctrl-->", "<Ctrl+->"),
        ];
        for (orig, normalized) in cases {
            assert_eq!(seq(orig).to_string(), normalized, "{orig}");
        }
    }

    #[test]
    fn iter_and_len() {
        let infos = [
            info(A, Modifiers::CTRL),
            info(B, Modifiers::SHIFT),
            info(Key(0x43), Modifiers::NONE),
            info(Key(0x44), Modifiers::NONE),
            info(Key(0x45), Modifiers::NONE),
        ];
        let s = KeySequence::from_keys(infos).unwrap();
        assert_eq!(s.keys(), &infos);
        assert_eq!(s.to_string(), "<Ctrl+a>BCDE".replace("BCDE", "Bcde"));
        for (text, len) in [("", 0), ("a", 1), ("A", 1), ("<Ctrl-a>", 1), ("abcde", 5)] {
            assert_eq!(seq(text).len(), len);
        }
    }

    #[test]
    fn sorting_and_operators() {
        let mut v: Vec<_> = ["abcdf", "abcd", "abcde"].iter().map(|s| seq(s)).collect();
        v.sort();
        assert_eq!(
            v,
            ["abcd", "abcde", "abcdf"]
                .iter()
                .map(|s| seq(s))
                .collect::<Vec<_>>()
        );
        let mut v = vec![seq("a"), seq("")];
        v.sort();
        assert_eq!(v, vec![seq(""), seq("a")]);
        assert_eq!(seq("a"), seq("<a>"));
        assert_ne!(seq("a"), seq("<Shift-a>"));
        assert!(seq("a") < seq("b"));
        assert_ne!(seq("a"), seq("A"));
        assert_ne!(seq("abcd"), seq("abcde"));
    }

    #[test]
    fn getitem_slice() {
        assert_eq!(seq("ab").keys()[1], info(B, Modifiers::NONE));
        assert_eq!(seq("abcdef").slice(3..5), seq("de"));
    }

    pub const MATCH_TESTS: &[(&str, &str, SequenceMatch)] = &[
        ("abc", "abcd", SequenceMatch::PartialMatch),
        ("abcd", "abcd", SequenceMatch::ExactMatch),
        ("ax", "abcd", SequenceMatch::NoMatch),
        ("abcdef", "abcd", SequenceMatch::NoMatch),
        ("abc", "abcdef", SequenceMatch::PartialMatch),
        ("abcde", "abcdef", SequenceMatch::PartialMatch),
        ("abcd", "abcdef", SequenceMatch::PartialMatch),
        ("abcdx", "abcdef", SequenceMatch::NoMatch),
        ("ax", "abcdef", SequenceMatch::NoMatch),
        ("abcdefg", "abcdef", SequenceMatch::NoMatch),
        ("abcdef", "abcdef", SequenceMatch::ExactMatch),
        ("ab", "a", SequenceMatch::NoMatch),
        ("", "", SequenceMatch::ExactMatch),
        ("", "a", SequenceMatch::PartialMatch),
        ("a", "", SequenceMatch::NoMatch),
    ];

    #[test]
    fn matches() {
        for (entered, configured, expected) in MATCH_TESTS {
            assert_eq!(
                seq(entered).matches(&seq(configured)),
                *expected,
                "{entered} vs {configured}"
            );
        }
    }

    #[test]
    fn append_event() {
        let cases: &[(&str, Key, Modifiers, &str, &str)] = &[
            ("a", B, Modifiers::NONE, "b", "ab"),
            ("a", B, Modifiers::SHIFT, "B", "aB"),
            (
                "a",
                B,
                Modifiers::ALT | Modifiers::SHIFT,
                "B",
                "a<Alt+Shift+b>",
            ),
            ("", COLON, Modifiers::NONE, ":", ":"),
            ("", COLON, Modifiers::SHIFT, ":", ":"),
            (
                "",
                COLON,
                Modifiers::ALT | Modifiers::SHIFT,
                ":",
                "<Alt+Shift+:>",
            ),
            ("", Key::BACKTAB, Modifiers::NONE, "", "<Backtab>"),
            ("", Key::BACKTAB, Modifiers::SHIFT, "", "<Shift+Tab>"),
            (
                "",
                Key::BACKTAB,
                Modifiers::ALT | Modifiers::SHIFT,
                "",
                "<Alt+Shift+Tab>",
            ),
            ("", A, Modifiers::GROUP_SWITCH, "a", "a"),
        ];
        for (old, key, m, text, expected) in cases {
            let new = seq(old)
                .append_event(&KeyEvent::new(*key, *m, *text), Platform::Other)
                .unwrap();
            assert_eq!(new, seq(expected), "{old} + {key:?}");
        }
        // Control/Meta swap on macOS.
        let ev = |m| KeyEvent::from_info(KeyInfo::new(A, m));
        assert_eq!(
            seq("")
                .append_event(&ev(Modifiers::CTRL), Platform::Mac)
                .unwrap(),
            seq("<Meta+A>")
        );
        assert_eq!(
            seq("")
                .append_event(&ev(Modifiers::CTRL), Platform::Other)
                .unwrap(),
            seq("<Ctrl+A>")
        );
        assert_eq!(
            seq("")
                .append_event(&ev(Modifiers::META), Platform::Mac)
                .unwrap(),
            seq("<Ctrl+A>")
        );
        assert_eq!(
            seq("")
                .append_event(&ev(Modifiers::CTRL | Modifiers::SHIFT), Platform::Mac)
                .unwrap(),
            seq("<Meta+Shift+A>")
        );
        let both = Modifiers::CTRL | Modifiers::META;
        assert_eq!(
            seq("")
                .append_event(&ev(both), Platform::Mac)
                .unwrap()
                .keys()[0]
                .modifiers,
            both
        );
        assert_eq!(
            seq("")
                .append_event(&ev(Modifiers::SHIFT), Platform::Mac)
                .unwrap()
                .keys()[0]
                .modifiers,
            Modifiers::SHIFT
        );
        // Ermine: Cmd+Shift+/ from a keyboard is Meta+Shift+'?' and matches `<Meta-?>`;
        // `<Meta-Shift-?>` in a config means the same. Letters keep their Shift.
        let question = KeyEvent::new(Key('?' as u32), Modifiers::META | Modifiers::SHIFT, "?");
        let got = seq("").append_event(&question, Platform::Other).unwrap();
        assert_eq!(got, seq("<Meta-?>"));
        assert_eq!(got.keys()[0].modifiers, Modifiers::META);
        assert_eq!(seq("<Meta-Shift-?>"), seq("<Meta-?>"));
        assert_ne!(seq("<Meta-Shift-a>"), seq("<Meta-a>"));
        assert_ne!(seq("<Meta-Shift-1>"), seq("<Meta-1>"));
        // `<Shift-?>` is `?`: Shift+/ arrives as Shift+'?' and `append_event` drops the lone
        // Shift, so a binding that kept it could never fire (and printed as `?`). Found by
        // the `keys` fuzz target. Letters and digits keep it.
        assert_eq!(seq("<Shift-?>"), seq("?"));
        assert_eq!(seq("<Shift-:>").to_string(), ":");
        let typed = KeyEvent::new(Key('?' as u32), Modifiers::SHIFT, "?");
        let got = seq("").append_event(&typed, Platform::Other).unwrap();
        assert_eq!(got, seq("<Shift-?>"));
        assert_ne!(seq("<Shift-a>"), seq("a"));
        assert_ne!(seq("<Shift-1>"), seq("1"));
        // Invalid keys.
        assert!(
            seq("")
                .append_event(
                    &KeyEvent::new(Key::UNKNOWN, Modifiers::NONE, ""),
                    Platform::Other
                )
                .is_err()
        );
        assert!(
            seq("")
                .append_event(
                    &KeyEvent::new(Key::NIL, Modifiers::NONE, ""),
                    Platform::Other
                )
                .is_err()
        );
    }

    #[test]
    fn strip_modifiers() {
        let s = KeySequence::from_keys([
            info(Key(0x30), Modifiers::NONE),
            info(Key(0x31), Modifiers::KEYPAD),
            info(A, Modifiers::CTRL),
        ])
        .unwrap();
        let expected = KeySequence::from_keys([
            info(Key(0x30), Modifiers::NONE),
            info(Key(0x31), Modifiers::NONE),
            info(A, Modifiers::CTRL),
        ])
        .unwrap();
        assert_eq!(s.strip_modifiers(), expected);
    }

    #[test]
    fn with_mappings() {
        type Cases<'a> = &'a [(&'a str, &'a [(&'a str, &'a str)], &'a str)];
        let cases: Cases = &[
            ("foobar", &[("b", "t")], "footar"),
            (
                "foo<Ctrl+x>bar",
                &[("<Ctrl+x>", "<Ctrl+y>")],
                "foo<Ctrl+y>bar",
            ),
            ("foobar", &[("b", "sa")], "foosaar"),
        ];
        for (inp, mappings, expected) in cases {
            let map: std::collections::HashMap<KeySequence, KeySequence> =
                mappings.iter().map(|(k, v)| (seq(k), seq(v))).collect();
            assert_eq!(seq(inp).with_mappings(|k| map.get(k)), seq(expected));
        }
    }

    #[test]
    fn parse() {
        let ok: &[(&str, &[KeyInfo])] = &[
            ("<Ctrl-Alt-y>", &[info(Y, Modifiers::CTRL | Modifiers::ALT)]),
            ("x", &[info(X, Modifiers::NONE)]),
            ("X", &[info(X, Modifiers::SHIFT)]),
            ("<Escape>", &[info(Key::ESCAPE, Modifiers::NONE)]),
            (
                "xyz",
                &[
                    info(X, Modifiers::NONE),
                    info(Y, Modifiers::NONE),
                    info(Z, Modifiers::NONE),
                ],
            ),
            (
                "<Control-x><Meta-y>",
                &[info(X, Modifiers::CTRL), info(Y, Modifiers::META)],
            ),
            ("<Shift-x>", &[info(X, Modifiers::SHIFT)]),
            ("<Alt-x>", &[info(X, Modifiers::ALT)]),
            ("<Control-x>", &[info(X, Modifiers::CTRL)]),
            ("<Meta-x>", &[info(X, Modifiers::META)]),
            ("<Num-x>", &[info(X, Modifiers::KEYPAD)]),
            (">", &[info(Key(0x3e), Modifiers::NONE)]),
            ("<", &[info(Key(0x3c), Modifiers::NONE)]),
            (
                "a>",
                &[info(A, Modifiers::NONE), info(Key(0x3e), Modifiers::NONE)],
            ),
            (
                "a<",
                &[info(A, Modifiers::NONE), info(Key(0x3c), Modifiers::NONE)],
            ),
            (
                ">a",
                &[info(Key(0x3e), Modifiers::NONE), info(A, Modifiers::NONE)],
            ),
            (
                "<a",
                &[info(Key(0x3c), Modifiers::NONE), info(A, Modifiers::NONE)],
            ),
            ("<alt+greater>", &[info(Key(0x3e), Modifiers::ALT)]),
            ("<alt+less>", &[info(Key(0x3c), Modifiers::ALT)]),
            ("ü", &[info(Key(0xdc), Modifiers::NONE)]),
            ("Ü", &[info(Key(0xdc), Modifiers::SHIFT)]),
        ];
        for (keystr, expected) in ok {
            assert_eq!(seq(keystr).keys(), *expected, "{keystr}");
        }
        for bad in [
            "<alt+<>",
            "<alt+>>",
            "<blub>",
            "<>",
            "\u{10000}",
            "<ctrl+>",
            "<foo+x>",
        ] {
            assert!(KeySequence::parse(bad).is_err(), "{bad:?} should fail");
        }
    }

    #[test]
    fn parse_roundtrip_fuzz() {
        // Anything that parses must print without panicking and re-parse successfully.
        // (Exact round trips do not hold for bare `<`/`>`: "<less><less>" prints as "<<", which
        // reads as a single `<`, as in qutebrowser.)
        for s in [
            "",
            "a",
            "<",
            ">",
            "<<",
            ">>",
            "<a><b>",
            "<Ctrl+>",
            "<+>",
            "++",
            "<Shift++>",
            "ÄÖ",
            "<num+1>",
        ] {
            if let Ok(sq) = KeySequence::parse(s) {
                let printed = sq.to_string();
                let again = KeySequence::parse(&printed)
                    .unwrap_or_else(|e| panic!("{s:?} -> {printed:?}: {e}"));
                assert_eq!(again.to_string(), printed);
            }
        }
        for s in [
            "gg",
            "<Ctrl-x>o",
            "<Meta+Shift+a>",
            "yY",
            "<Escape>",
            ":",
            "<Alt+Shift+:>",
            "<Ctrl+PgUp>",
        ] {
            let sq = KeySequence::parse(s).unwrap();
            assert_eq!(KeySequence::parse(&sq.to_string()).unwrap(), sq, "{s}");
        }
    }

    #[test]
    fn printable_and_special() {
        for (key, printable) in [
            (Key::CONTROL, false),
            (Key::ESCAPE, false),
            (Key::TAB, false),
            (Key::BACKTAB, false),
            (Key::BACKSPACE, false),
            (Key::RETURN, false),
            (Key::ENTER, false),
            (Key::SPACE, false),
            (Key::NIL, false),
            (Key(0xff), true),
            (X, true),
        ] {
            assert_eq!(key.is_printable(), printable, "{key:?}");
            assert_eq!(info(key, Modifiers::NONE).is_special(), !printable);
        }
        for (key, m, special) in [
            (Key::ESCAPE, Modifiers::NONE, true),
            (Key::ESCAPE, Modifiers::SHIFT, true),
            (Key::ESCAPE, Modifiers::CTRL, true),
            (X, Modifiers::CTRL, true),
            (X, Modifiers::NONE, false),
            (Key(0x32), Modifiers::KEYPAD, true),
            (Key(0x32), Modifiers::NONE, false),
            (Key::SHIFT, Modifiers::SHIFT, true),
            (Key::CONTROL, Modifiers::CTRL, true),
            (Key::ALT, Modifiers::ALT, true),
            (Key::META, Modifiers::META, true),
            (Key::MODE_SWITCH, Modifiers::GROUP_SWITCH, true),
        ] {
            assert_eq!(info(key, m).is_special(), special, "{key:?} {m:?}");
        }
        assert!(Key::CONTROL.is_modifier_key());
        assert!(!X.is_modifier_key());
        assert!(!Key::SUPER_L.is_modifier_key());
    }
}
